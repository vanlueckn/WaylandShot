//! E-mail: send the file as an attachment over SMTP.

use super::{CATS, expand_pattern};
use crate::upload::{
    Category, Field, FileRequest, Service, SettingsExt, UploadContext, UploadResult,
};
use anyhow::{Context, Result, anyhow, bail};
use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{Message, SmtpTransport, Transport};
use serde_json::Value;
use std::time::Duration;

pub struct Email;

fn mailboxes(list: &str) -> Result<Vec<Mailbox>> {
    list.split([',', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.parse::<Mailbox>()
                .map_err(|e| anyhow!("invalid address '{s}': {e}"))
        })
        .collect()
}

/// Replace `$filename$` and date placeholders.
fn fill(template: &str, file_name: &str) -> String {
    expand_pattern(&template.replace("$filename$", file_name))
}

impl Service for Email {
    fn id(&self) -> &str {
        "email-smtp"
    }
    fn name(&self) -> &str {
        "Email (SMTP)"
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("server", "SMTP server", "")
                .help("e.g. smtp.gmail.com, smtp.office365.com, mail.example.com"),
            Field::number("port", "Port", 587)
                .help("587 for STARTTLS, 465 for TLS, 25 without encryption"),
            Field::choice(
                "security",
                "Security",
                vec![
                    ("starttls", "STARTTLS"),
                    ("tls", "TLS (implicit)"),
                    ("none", "None (insecure)"),
                ],
                "starttls",
            ),
            Field::text("user", "Username", ""),
            Field::password("password", "Password").help("For Gmail/Outlook use an app password"),
            Field::text("from", "From", "")
                .help("e.g. WaylandShot <me@example.com>; defaults to the username"),
            Field::text("to", "Default recipient(s)", "").help("Comma separated"),
            Field::bool("ask_recipient", "Ask for recipient before sending", false),
            Field::text("subject", "Subject", "Screenshot: $filename$")
                .help("$filename$ and date placeholders like %y-%mo-%d"),
            Field::multiline("body", "Body", "Sent with WaylandShot."),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("server").is_empty() && !(cfg.str("from").is_empty() && cfg.str("user").is_empty())
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let server = cfg.str("server").trim().to_string();
        if server.is_empty() {
            bail!("Email: SMTP server is not set");
        }
        let mut to = cfg.str("to");
        if cfg.bool("ask_recipient")
            && let Some(prompt) = &ctx.prompt
        {
            match prompt("Send to (comma separated e-mail addresses)", &to) {
                Some(v) => to = v,
                None => bail!("upload cancelled"),
            }
        }
        let recipients = mailboxes(&to)?;
        if recipients.is_empty() {
            bail!("Email: no recipient set");
        }
        let from_s = if cfg.str("from").trim().is_empty() {
            cfg.str("user")
        } else {
            cfg.str("from")
        };
        let from: Mailbox = from_s
            .trim()
            .parse()
            .map_err(|e| anyhow!("invalid From address '{from_s}': {e}"))?;

        let mut builder = Message::builder()
            .from(from)
            .subject(fill(&cfg.str("subject"), req.file_name));
        for r in &recipients {
            builder = builder.to(r.clone());
        }
        let content_type = ContentType::parse(&req.mime)
            .unwrap_or(ContentType::parse("application/octet-stream")?);
        let message = builder
            .multipart(
                MultiPart::mixed()
                    .singlepart(SinglePart::plain(fill(&cfg.str("body"), req.file_name)))
                    .singlepart(
                        Attachment::new(req.file_name.to_string())
                            .body(req.data.to_vec(), content_type),
                    ),
            )
            .context("building e-mail")?;

        let mut transport = match cfg.str("security").as_str() {
            "tls" => SmtpTransport::relay(&server)?,
            "none" => SmtpTransport::builder_dangerous(&server),
            _ => SmtpTransport::starttls_relay(&server)?,
        };
        let port = cfg.int("port");
        if port > 0 && port < 65536 {
            transport = transport.port(port as u16);
        }
        let user = cfg.str("user");
        if !user.is_empty() {
            transport = transport.credentials(Credentials::new(user, cfg.str("password")));
        }
        let mailer = transport.timeout(Some(Duration::from_secs(120))).build();
        ctx.report(0, req.data.len() as u64);
        let resp = mailer.send(&message).context("sending e-mail failed")?;
        ctx.report(req.data.len() as u64, req.data.len() as u64);
        let to_list = recipients
            .iter()
            .map(|m| m.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        Ok(UploadResult {
            response: format!(
                "Sent to {to_list}: {} {}",
                resp.code(),
                resp.message().collect::<Vec<_>>().join(" ")
            ),
            is_url_expected: false,
            ..Default::default()
        })
    }
}

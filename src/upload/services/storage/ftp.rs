//! FTP, FTPS (explicit TLS, rustls) and SFTP (libssh2).

use super::{CATS, PATTERN_HELP, clean_dir, expand_pattern, file_name, home_url, join};
use crate::upload::http::ProgressReader;
use crate::upload::{
    Category, Field, FileRequest, Service, SettingsExt, UploadContext, UploadResult,
};
use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use serde_json::Value;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use suppaftp::types::FileType;
use suppaftp::{ImplFtpStream, Mode, RustlsConnector, RustlsFtpStream, TlsStream};

pub struct Ftp;

const TIMEOUT: Duration = Duration::from_secs(30);
/// Idle timeout for reads/writes on FTP control and data connections.
const IO_TIMEOUT: Duration = Duration::from_secs(120);

fn resolve(host: &str, port: u16) -> Result<SocketAddr> {
    (host, port)
        .to_socket_addrs()
        .with_context(|| format!("cannot resolve {host}"))?
        .next()
        .ok_or_else(|| anyhow!("cannot resolve {host}"))
}

fn expand_home(path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => dirs::home_dir()
            .map(|h| h.join(rest))
            .unwrap_or_else(|| PathBuf::from(path)),
        None => PathBuf::from(path),
    }
}

/// Remote directory from the pattern: (absolute?, cleaned relative dir).
fn remote_dir(cfg: &Value) -> (bool, String) {
    let raw = expand_pattern(&cfg.str("upload_path"));
    (raw.trim_start().starts_with('/'), clean_dir(&raw))
}

fn tls_connector() -> Result<RustlsConnector> {
    use suppaftp::rustls::ClientConfig;
    use suppaftp::rustls::crypto::aws_lc_rs;
    let provider = Arc::new(aws_lc_rs::default_provider());
    let verifier = rustls_platform_verifier::Verifier::new(provider.clone())
        .context("loading system certificates")?;
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    Ok(RustlsConnector::from(Arc::new(config)))
}

fn ftp_transfer<T: TlsStream>(
    mut ftp: ImplFtpStream<T>,
    cfg: &Value,
    absolute: bool,
    dir: &str,
    name: &str,
    req: &FileRequest,
    ctx: &UploadContext,
) -> Result<()> {
    set_timeouts(&ftp.get_ref()).context("FTP: configuring control connection")?;
    if !cfg.bool("passive") {
        ftp = ftp.active_mode(TIMEOUT);
    } else {
        ftp.set_mode(Mode::Passive);
        // Servers behind NAT often announce a private address in PASV replies.
        ftp.set_passive_nat_workaround(true);
    }
    let user = cfg.str("user");
    let user = if user.is_empty() {
        "anonymous".to_string()
    } else {
        user
    };
    ftp.login(user.as_str(), cfg.str("password").as_str())
        .context("FTP login failed")?;
    ftp.transfer_type(FileType::Binary)?;
    if absolute {
        ftp.cwd("/").context("FTP: cannot change to /")?;
    }
    if !dir.is_empty() {
        if cfg.bool("create_dirs") {
            for seg in dir.split('/') {
                if ftp.cwd(seg).is_err() {
                    ftp.mkdir(seg)
                        .with_context(|| format!("FTP: cannot create directory '{seg}'"))?;
                    ftp.cwd(seg)
                        .with_context(|| format!("FTP: cannot change to '{seg}'"))?;
                }
            }
        } else {
            ftp.cwd(dir)
                .with_context(|| format!("FTP: cannot change to '{dir}'"))?;
        }
    }
    let mut reader = ProgressReader::new(req.data.to_vec(), ctx);
    let mut stream = ftp.put_with_stream(name).context("FTP upload failed")?;
    set_timeouts(stream.get_ref().get_ref()).context("FTP: configuring data connection")?;
    std::io::copy(&mut reader, &mut stream).context("FTP upload failed")?;
    stream.finish().context("FTP upload failed")?;
    let _ = ftp.quit();
    Ok(())
}

/// Read/write timeouts so a stalled server cannot block the worker forever.
fn set_timeouts(s: &TcpStream) -> std::io::Result<()> {
    s.set_read_timeout(Some(IO_TIMEOUT))?;
    s.set_write_timeout(Some(IO_TIMEOUT))
}

fn host_key_fingerprint(sess: &ssh2::Session) -> Option<String> {
    sess.host_key_hash(ssh2::HashType::Sha256).map(|h| {
        format!(
            "SHA256:{}",
            base64::engine::general_purpose::STANDARD_NO_PAD.encode(h)
        )
    })
}

fn sftp_transfer(
    cfg: &mut Value,
    addr: SocketAddr,
    absolute: bool,
    dir: &str,
    name: &str,
    req: &FileRequest,
    ctx: &UploadContext,
) -> Result<()> {
    let tcp = TcpStream::connect_timeout(&addr, TIMEOUT).context("SFTP connection failed")?;
    let mut sess = ssh2::Session::new()?;
    sess.set_tcp_stream(tcp);
    sess.set_timeout(120_000);
    sess.handshake().context("SSH handshake failed")?;

    // Trust on first use: remember the host key fingerprint, refuse when it changes.
    let fp = host_key_fingerprint(&sess).ok_or_else(|| anyhow!("SFTP: server sent no host key"))?;
    let known = cfg.str("host_key");
    if known.trim().is_empty() {
        cfg.set("host_key", fp.clone());
    } else if known.trim() != fp {
        bail!(
            "SFTP: host key changed (expected {known}, got {fp}). If this is expected, clear the host key \
             fingerprint in the destination settings"
        );
    }

    let user = cfg.str("user");
    let key_path = cfg.str("key_path");
    if !key_path.trim().is_empty() {
        let passphrase = cfg.str("passphrase");
        sess.userauth_pubkey_file(
            &user,
            None,
            &expand_home(key_path.trim()),
            (!passphrase.is_empty()).then_some(passphrase.as_str()),
        )
        .context("SFTP public key authentication failed")?;
    } else if !cfg.str("password").is_empty() {
        sess.userauth_password(&user, &cfg.str("password"))
            .context("SFTP password authentication failed")?;
    } else {
        sess.userauth_agent(&user)
            .context("SFTP authentication via ssh-agent failed")?;
    }
    if !sess.authenticated() {
        bail!("SFTP authentication failed");
    }

    let sftp = sess.sftp().context("starting SFTP subsystem")?;
    let mut path = if absolute {
        String::from("/")
    } else {
        String::new()
    };
    if !dir.is_empty() {
        for seg in dir.split('/') {
            path = if path.is_empty() || path == "/" {
                format!("{path}{seg}")
            } else {
                format!("{path}/{seg}")
            };
            if cfg.bool("create_dirs") && sftp.stat(Path::new(&path)).is_err() {
                sftp.mkdir(Path::new(&path), 0o755)
                    .with_context(|| format!("SFTP: cannot create directory '{path}'"))?;
            }
        }
    }
    let file_path = if path.is_empty() {
        name.to_string()
    } else if path == "/" {
        format!("/{name}")
    } else {
        format!("{path}/{name}")
    };
    let mut remote = sftp
        .create(Path::new(&file_path))
        .with_context(|| format!("SFTP: cannot create '{file_path}'"))?;
    let mut reader = ProgressReader::new(req.data.to_vec(), ctx);
    std::io::copy(&mut reader, &mut remote).context("SFTP upload failed")?;
    remote.close().ok();
    Ok(())
}

impl Service for Ftp {
    fn id(&self) -> &str {
        "ftp"
    }
    fn name(&self) -> &str {
        "FTP / FTPS / SFTP"
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::choice(
                "protocol",
                "Protocol",
                vec![("ftp", "FTP"), ("ftps", "FTPS (explicit TLS)"), ("sftp", "SFTP (SSH)")],
                "ftp",
            ),
            Field::text("host", "Host", ""),
            Field::number("port", "Port", 0).help("0 = default (21 for FTP/FTPS, 22 for SFTP)"),
            Field::text("user", "Username", ""),
            Field::password("password", "Password"),
            Field::text("key_path", "SFTP private key file", "")
                .help("Optional, e.g. ~/.ssh/id_ed25519. Without key and password ssh-agent is used"),
            Field::password("passphrase", "SFTP key passphrase"),
            Field::text("host_key", "SFTP host key fingerprint", "")
                .help("Stored automatically on the first connection; uploads fail if the server key changes"),
            Field::bool("passive", "Passive mode (FTP)", true),
            Field::text("upload_path", "Remote directory", "screenshots/%y/%mo")
                .help("Relative to the login directory, or absolute when starting with /. Supports date placeholders (see name pattern)"),
            Field::bool("create_dirs", "Create missing directories", true),
            Field::bool("random_name", "Use random file name", false),
            Field::text("http_home", "HTTP home path", "").help(
                "Public URL of the FTP root, e.g. https://example.com/screens/ (or a template with {path}/{dir}/{filename})",
            ),
            Field::bool("append_dir", "Append remote directory to URL", true),
            Field::info(PATTERN_HELP),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("host").is_empty()
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let host = cfg.str("host").trim().to_string();
        if host.is_empty() {
            bail!("FTP: host is not set");
        }
        let protocol = cfg.str("protocol");
        let port = match cfg.int("port") {
            p if p > 0 && p < 65536 => p as u16,
            _ if protocol == "sftp" => 22,
            _ => 21,
        };
        let addr = resolve(&host, port)?;
        let (absolute, dir) = remote_dir(cfg);
        let name = file_name(cfg, req);
        match protocol.as_str() {
            "sftp" => sftp_transfer(cfg, addr, absolute, &dir, &name, req, ctx)?,
            "ftps" => {
                let ftp = RustlsFtpStream::connect_timeout(addr, TIMEOUT)
                    .context("FTP connection failed")?;
                let ftp = ftp
                    .into_secure(tls_connector()?, &host)
                    .context("FTPS: TLS negotiation failed")?;
                ftp_transfer(ftp, cfg, absolute, &dir, &name, req, ctx)?
            }
            _ => {
                let ftp = suppaftp::FtpStream::connect_timeout(addr, TIMEOUT)
                    .context("FTP connection failed")?;
                ftp_transfer(ftp, cfg, absolute, &dir, &name, req, ctx)?
            }
        }
        let remote = join(&dir, &name);
        match home_url(&cfg.str("http_home"), &dir, cfg.bool("append_dir"), &name) {
            Some(url) => Ok(UploadResult {
                response: format!("Uploaded to {remote}"),
                ..UploadResult::url(url)
            }),
            None => Ok(UploadResult {
                response: format!("Uploaded to {remote}"),
                is_url_expected: false,
                ..Default::default()
            }),
        }
    }
}

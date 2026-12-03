//! Storage destinations: Amazon S3 (and S3-compatible), Google Cloud Storage, Azure Blob
//! Storage, Backblaze B2, FTP/FTPS/SFTP, shared/local folder, e-mail (SMTP), WebDAV and Seafile.
//!
//! All of them share the "upload path" handling (ShareX-like date pattern + optional random
//! file name) and the custom result URL option implemented here.

mod azure;
mod b2;
mod email;
mod ftp;
mod gcs;
mod local;
mod s3;
mod seafile;
mod webdav;

use crate::upload::{Category, Field, FileRequest, SettingsExt};
use rand::Rng;
use serde_json::Value;

use crate::upload::Service;

pub(crate) const CATS: &[Category] = &[Category::Image, Category::Text, Category::File];

pub fn services() -> Vec<Box<dyn Service>> {
    vec![
        Box::new(s3::S3),
        Box::new(gcs::Gcs),
        Box::new(azure::Azure),
        Box::new(b2::B2),
        Box::new(ftp::Ftp),
        Box::new(local::SharedFolder),
        Box::new(email::Email),
        Box::new(webdav::WebDav),
        Box::new(seafile::Seafile),
    ]
}

pub(crate) const PATTERN_HELP: &str = "Placeholders: %y year, %yy 2-digit year, %mo month, %mon month name, %d day, %h hour, %mi minute, \
     %s second, %ms millisecond, %unix timestamp, %ra{n} random letters+digits, %rn{n} random digits, %guid";

/// Fields shared by all storage services: upload path, random name, custom URL.
pub(crate) fn path_fields(path_label: &'static str, default_path: &str) -> Vec<Field> {
    vec![
        Field::text("upload_path", path_label, default_path).help(PATTERN_HELP),
        Field::bool("random_name", "Use random file name", false)
            .help("Replace the file name with a random 16 character name (extension is kept)"),
    ]
}

pub(crate) fn custom_url_field(label: &'static str) -> Field {
    Field::text("custom_url", label, "").help(
        "Optional. Base URL the uploaded path is appended to (e.g. https://cdn.example.com/), or a \
         template using {path} (URL-encoded full path), {dir} or {filename}. Date placeholders work too.",
    )
}

/// Expand ShareX-like name pattern placeholders using the given time.
pub(crate) fn expand_pattern_at(pattern: &str, now: &jiff::ZonedDateTime) -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let mut out = String::with_capacity(pattern.len() + 16);
    let mut rest = pattern;
    // Longest token first so %mon wins over %mo, %ms over %mi etc.
    while let Some(pos) = rest.find('%') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos + 1..];
        let take_count = |t: &str| -> (usize, usize) {
            // "{n}" after a token
            if let Some(stripped) = t.strip_prefix('{')
                && let Some(end) = stripped.find('}')
                && let Ok(n) = stripped[..end].parse::<usize>()
            {
                return (n.min(256), end + 2);
            }
            (8, 0)
        };
        let (rep, used): (String, usize) = if tail.starts_with("unix") {
            (now.timestamp().as_second().to_string(), 4)
        } else if tail.starts_with("guid") {
            (uuid::Uuid::new_v4().to_string(), 4)
        } else if let Some(t) = tail.strip_prefix("ra") {
            let (n, extra) = take_count(t);
            (random_alnum(n), 2 + extra)
        } else if let Some(t) = tail.strip_prefix("rn") {
            let (n, extra) = take_count(t);
            let mut rng = rand::thread_rng();
            (
                (0..n)
                    .map(|_| char::from(b'0' + rng.gen_range(0..10)))
                    .collect(),
                2 + extra,
            )
        } else if tail.starts_with("mon") {
            (MONTHS[(now.month() - 1) as usize].to_string(), 3)
        } else if tail.starts_with("mo") {
            (format!("{:02}", now.month()), 2)
        } else if tail.starts_with("ms") {
            (format!("{:03}", now.subsec_nanosecond() / 1_000_000), 2)
        } else if tail.starts_with("mi") {
            (format!("{:02}", now.minute()), 2)
        } else if tail.starts_with("yy") {
            (format!("{:02}", now.year().rem_euclid(100)), 2)
        } else if tail.starts_with('y') {
            (format!("{:04}", now.year()), 1)
        } else if tail.starts_with('d') {
            (format!("{:02}", now.day()), 1)
        } else if tail.starts_with('h') {
            (format!("{:02}", now.hour()), 1)
        } else if tail.starts_with('s') {
            (format!("{:02}", now.second()), 1)
        } else {
            ("%".to_string(), 0)
        };
        out.push_str(&rep);
        rest = &tail[used..];
    }
    out.push_str(rest);
    out
}

pub(crate) fn expand_pattern(pattern: &str) -> String {
    expand_pattern_at(pattern, &jiff::ZonedDateTime::now())
}

pub(crate) fn random_alnum(n: usize) -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut rng = rand::thread_rng();
    (0..n)
        .map(|_| CHARS[rng.gen_range(0..CHARS.len())] as char)
        .collect()
}

/// Normalise a directory: expanded pattern, forward slashes, no leading/trailing or duplicate
/// slashes. Returns "" for the root.
pub(crate) fn clean_dir(dir: &str) -> String {
    dir.replace('\\', "/")
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect::<Vec<_>>()
        .join("/")
}

/// File name for the upload: the original name (without any directory part) or a random one.
pub(crate) fn file_name(cfg: &Value, req: &FileRequest) -> String {
    let base = req
        .file_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .trim();
    let base = if base.is_empty() { "file" } else { base };
    if cfg.bool("random_name") {
        match base.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => {
                format!("{}.{ext}", random_alnum(16))
            }
            _ => random_alnum(16),
        }
    } else {
        base.to_string()
    }
}

/// Resolved upload location: `dir` (cleaned, may be empty) and `name`.
pub(crate) struct Target {
    pub dir: String,
    pub name: String,
}

impl Target {
    pub fn new(cfg: &Value, req: &FileRequest) -> Self {
        Self {
            dir: clean_dir(&expand_pattern(&cfg.str("upload_path"))),
            name: file_name(cfg, req),
        }
    }
    /// "dir/name" (or "name").
    pub fn key(&self) -> String {
        join(&self.dir, &self.name)
    }
}

pub(crate) fn join(dir: &str, name: &str) -> String {
    let dir = dir.trim_end_matches('/');
    if dir.is_empty() {
        name.trim_start_matches('/').to_string()
    } else {
        format!("{dir}/{}", name.trim_start_matches('/'))
    }
}

/// Percent-encode everything except RFC 3986 unreserved characters.
pub(crate) fn uri_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Percent-encode every path segment, keeping '/'.
pub(crate) fn encode_path(path: &str) -> String {
    path.split('/')
        .map(uri_encode)
        .collect::<Vec<_>>()
        .join("/")
}

/// Build the public URL for `key` from a custom URL setting. Returns `None` when unset.
/// The setting is either a base URL (key appended) or a template with {path}/{dir}/{filename}.
pub(crate) fn custom_url(setting: &str, key: &str) -> Option<String> {
    let setting = setting.trim();
    if setting.is_empty() {
        return None;
    }
    let setting = expand_pattern(setting);
    let (dir, name) = key.rsplit_once('/').unwrap_or(("", key));
    if setting.contains("{path}") || setting.contains("{filename}") || setting.contains("{dir}") {
        return Some(
            setting
                .replace("{path}", &encode_path(key))
                .replace("{dir}", &encode_path(dir))
                .replace("{filename}", &uri_encode(name)),
        );
    }
    let base = if setting.contains("://") {
        setting
    } else {
        format!("https://{setting}")
    };
    Some(format!(
        "{}/{}",
        base.trim_end_matches('/'),
        encode_path(key)
    ))
}

/// URL from an "HTTP home path" plus optional remote directory (FTP, shared folder).
pub(crate) fn home_url(home: &str, dir: &str, append_dir: bool, name: &str) -> Option<String> {
    let key = if append_dir {
        join(dir, name)
    } else {
        name.to_string()
    };
    custom_url(home, &key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pattern_expansion() {
        let t = jiff::civil::date(2024, 3, 7)
            .at(9, 5, 2, 0)
            .to_zoned_datetime(jiff::tz::TimeZone::UTC)
            .unwrap();
        assert_eq!(
            expand_pattern_at("screens/%y/%mo/%d", &t),
            "screens/2024/03/07"
        );
        assert_eq!(expand_pattern_at("%yy-%mon_%h%mi%s", &t), "24-March_090502");
        assert_eq!(expand_pattern_at("%unix", &t), "1709802302");
        assert_eq!(expand_pattern_at("100%", &t), "100%");
        assert_eq!(expand_pattern_at("%ra{5}", &t).len(), 5);
        let rn = expand_pattern_at("x%rn{4}", &t);
        assert!(rn.len() == 5 && rn[1..].chars().all(|c| c.is_ascii_digit()));
    }

    #[test]
    fn dirs_and_urls() {
        assert_eq!(clean_dir("/a//b/./c/"), "a/b/c");
        assert_eq!(clean_dir(""), "");
        assert_eq!(join("", "x.png"), "x.png");
        assert_eq!(join("a/b", "x.png"), "a/b/x.png");
        assert_eq!(encode_path("a b/c+d.png"), "a%20b/c%2Bd.png");
        assert_eq!(custom_url("", "a.png"), None);
        assert_eq!(
            custom_url("cdn.example.com/", "2024/a b.png").unwrap(),
            "https://cdn.example.com/2024/a%20b.png"
        );
        assert_eq!(
            custom_url("https://x.io/view?f={filename}&d={dir}", "2024/03/a.png").unwrap(),
            "https://x.io/view?f=a.png&d=2024/03"
        );
        assert_eq!(
            home_url("https://example.com/screens/", "2024/03", true, "a.png").unwrap(),
            "https://example.com/screens/2024/03/a.png"
        );
        assert_eq!(
            home_url("https://example.com/screens", "2024/03", false, "a.png").unwrap(),
            "https://example.com/screens/a.png"
        );
    }

    #[test]
    fn random_names_keep_extension() {
        let cfg = serde_json::json!({ "random_name": true });
        let req = FileRequest::new(b"", "shot.png");
        let n = file_name(&cfg, &req);
        assert!(n.ends_with(".png") && n.len() == 20);
        let cfg = serde_json::json!({});
        assert_eq!(
            file_name(&cfg, &FileRequest::new(b"", "dir/shot.png")),
            "shot.png"
        );
    }
}

//! ShareX name pattern parser (`%y-%mo-%d_%h-%mi-%s`, `%ra{10}`, `%pn`, `%t`, ...).

use rand::Rng;
use std::sync::atomic::{AtomicU64, Ordering};

static AUTO_INCREMENT: AtomicU64 = AtomicU64::new(0);

#[derive(Default, Clone)]
pub struct NameContext {
    /// Window title (%t).
    pub window_title: String,
    /// Process / app class name (%pn).
    pub process_name: String,
    pub width: u32,
    pub height: u32,
    /// Original file name without extension (%fn) for file uploads.
    pub file_name: String,
}

/// Help table shown in the settings UI: (code, description).
pub const CODES: &[(&str, &str)] = &[
    ("%y", "Year (2026)"),
    ("%yy", "Year (26)"),
    ("%mo", "Month (01-12)"),
    ("%mon", "Month name (January)"),
    ("%mon2", "Month name (Jan)"),
    ("%d", "Day (01-31)"),
    ("%h", "Hour (00-23)"),
    ("%mi", "Minute"),
    ("%s", "Second"),
    ("%ms", "Millisecond"),
    ("%pm", "AM/PM"),
    ("%w", "Weekday (Monday)"),
    ("%w2", "Weekday (Mon)"),
    ("%wy", "Week of year"),
    ("%unix", "Unix timestamp"),
    ("%i", "Auto increment number"),
    ("%ra{n}", "Random alphanumeric, n chars"),
    ("%rn{n}", "Random number, n digits"),
    ("%rx{n}", "Random hexadecimal, n chars"),
    ("%guid", "Random GUID"),
    ("%t", "Window title"),
    ("%pn", "Process / application name"),
    ("%fn", "Original file name"),
    ("%width", "Image width"),
    ("%height", "Image height"),
    ("%un", "User name"),
    ("%cn", "Computer name"),
    ("%n", "New line"),
];

fn random_from(chars: &[u8], n: usize) -> String {
    let mut rng = rand::thread_rng();
    (0..n)
        .map(|_| chars[rng.gen_range(0..chars.len())] as char)
        .collect()
}

pub fn parse(pattern: &str, ctx: &NameContext) -> String {
    let now = jiff::ZonedDateTime::now();
    let mut out = String::new();
    let mut rest = pattern;
    // Longest codes first so `%mon2` wins over `%mon` and `%mo`.
    let mut codes: Vec<&str> = vec![
        "%unix", "%guid", "%mon2", "%mon", "%width", "%height", "%yy", "%mo", "%mi", "%ms", "%pm",
        "%w2", "%wy", "%ra", "%rn", "%rx", "%pn", "%fn", "%un", "%cn", "%y", "%d", "%h", "%s",
        "%w", "%i", "%t", "%n",
    ];
    codes.sort_by_key(|c| std::cmp::Reverse(c.len()));
    'outer: while !rest.is_empty() {
        if rest.starts_with('%') {
            for code in &codes {
                if let Some(after) = rest.strip_prefix(code) {
                    // Optional {n} argument for random codes.
                    let (arg, after) = match after.strip_prefix('{').and_then(|a| a.split_once('}'))
                    {
                        Some((n, tail)) if matches!(*code, "%ra" | "%rn" | "%rx") => {
                            (n.parse::<usize>().ok(), tail)
                        }
                        _ => (None, after),
                    };
                    let n = arg.unwrap_or(match *code {
                        "%ra" => 10,
                        _ => 1,
                    });
                    let v = match *code {
                        "%y" => format!("{:04}", now.year()),
                        "%yy" => format!("{:02}", now.year() % 100),
                        "%mo" => format!("{:02}", now.month()),
                        "%mon" => now.strftime("%B").to_string(),
                        "%mon2" => now.strftime("%b").to_string(),
                        "%d" => format!("{:02}", now.day()),
                        "%h" => format!("{:02}", now.hour()),
                        "%mi" => format!("{:02}", now.minute()),
                        "%s" => format!("{:02}", now.second()),
                        "%ms" => format!("{:03}", now.subsec_nanosecond() / 1_000_000),
                        "%pm" => now.strftime("%p").to_string(),
                        "%w" => now.strftime("%A").to_string(),
                        "%w2" => now.strftime("%a").to_string(),
                        "%wy" => format!("{:02}", now.iso_week_date().week()),
                        "%unix" => now.timestamp().as_second().to_string(),
                        "%i" => (AUTO_INCREMENT.fetch_add(1, Ordering::Relaxed) + 1).to_string(),
                        "%ra" => random_from(
                            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
                            n,
                        ),
                        "%rn" => random_from(b"0123456789", n),
                        "%rx" => random_from(b"0123456789abcdef", n),
                        "%guid" => uuid::Uuid::new_v4().to_string(),
                        "%t" => ctx.window_title.clone(),
                        "%pn" => {
                            if ctx.process_name.is_empty() {
                                crate::config::APP_NAME.to_string()
                            } else {
                                ctx.process_name.clone()
                            }
                        }
                        "%fn" => ctx.file_name.clone(),
                        "%width" => ctx.width.to_string(),
                        "%height" => ctx.height.to_string(),
                        "%un" => std::env::var("USER").unwrap_or_default(),
                        "%cn" => std::fs::read_to_string("/etc/hostname")
                            .unwrap_or_default()
                            .trim()
                            .to_string(),
                        "%n" => "\n".into(),
                        _ => unreachable!(),
                    };
                    out.push_str(&v);
                    rest = after;
                    continue 'outer;
                }
            }
        }
        let ch = rest.chars().next().unwrap();
        out.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    out
}

/// Make a string safe as a file name (ShareX "Replace problematic characters").
pub fn sanitize_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.');
    let cleaned = truncate_bytes(cleaned, MAX_NAME_BYTES)
        .trim_end()
        .trim_end_matches('.');
    if cleaned.is_empty() {
        "file".into()
    } else {
        cleaned.to_string()
    }
}

/// Byte budget for a file name stem: file systems limit names to 255 *bytes*, which leaves
/// room for a ` (n)` uniqueness suffix and an extension.
pub const MAX_NAME_BYTES: usize = 200;

/// The longest prefix of `s` with at most `max` bytes that ends on a char boundary.
pub fn truncate_bytes(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_codes() {
        let ctx = NameContext {
            window_title: "Firefox".into(),
            width: 10,
            height: 20,
            ..Default::default()
        };
        let s = parse("%t_%widthx%height_%ra{5}", &ctx);
        assert!(s.starts_with("Firefox_10x20_"), "{s}");
        assert_eq!(s.len(), "Firefox_10x20_".len() + 5);
        let y = parse("%y-%mo", &ctx);
        assert_eq!(y.len(), 7);
        assert_eq!(parse("100%", &ctx), "100%");
        assert_eq!(parse("%rn{4}", &ctx).len(), 4);
    }

    #[test]
    fn sanitizes() {
        assert_eq!(sanitize_file_name("a/b:c?"), "a_b_c_");
        assert_eq!(sanitize_file_name("  "), "file");
    }

    #[test]
    fn truncates_by_bytes_on_char_boundaries() {
        assert_eq!(truncate_bytes("abc", 10), "abc");
        assert_eq!(truncate_bytes("abc", 2), "ab");
        // "é" is 2 bytes, "日" 3, "😀" 4: never split one.
        assert_eq!(truncate_bytes("éé", 3), "é");
        assert_eq!(truncate_bytes("日本", 5), "日");
        assert_eq!(truncate_bytes("😀", 3), "");
        let long = "日".repeat(200);
        let s = sanitize_file_name(&long);
        assert!(s.len() <= MAX_NAME_BYTES);
        assert_eq!(s, "日".repeat(MAX_NAME_BYTES / 3));
        let emoji = sanitize_file_name(&"😀".repeat(100));
        assert!(emoji.len() <= MAX_NAME_BYTES && emoji.chars().all(|c| c == '😀'));
    }
}

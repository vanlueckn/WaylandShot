//! ShareX custom uploaders (`.sxcu`), fully compatible with the ShareX 13.7+/14+ format
//! including the `{function:args}` syntax, and with automatic migration of legacy
//! (`$json:...$`, `RequestType`/`ResponseType`) uploaders.

use super::http::{self, truncate};
use super::{Category, FileRequest, Service, UploadContext, UploadResult};
use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use indexmap::IndexMap;
use rand::seq::SliceRandom;
use reqwest::blocking::multipart;
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "PascalCase")]
pub struct CustomUploaderItem {
    pub version: String,
    pub name: String,
    /// Comma separated flags: ImageUploader, TextUploader, FileUploader, URLShortener, URLSharingService.
    pub destination_type: String,
    pub request_method: String,
    #[serde(rename = "RequestURL")]
    pub request_url: String,
    #[serde(skip_serializing_if = "IndexMap::is_empty")]
    pub parameters: IndexMap<String, String>,
    #[serde(skip_serializing_if = "IndexMap::is_empty")]
    pub headers: IndexMap<String, String>,
    /// None, MultipartFormData, FormURLEncoded, JSON, XML, Binary.
    pub body: String,
    #[serde(skip_serializing_if = "IndexMap::is_empty")]
    pub arguments: IndexMap<String, String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub file_form_name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub data: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub regex_list: Vec<String>,
    #[serde(rename = "URL", skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(rename = "ThumbnailURL", skip_serializing_if = "String::is_empty")]
    pub thumbnail_url: String,
    #[serde(rename = "DeletionURL", skip_serializing_if = "String::is_empty")]
    pub deletion_url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error_message: String,
    // ---- legacy (pre 13.7) fields, migrated on load ----
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_type: Option<String>,
}

impl Default for CustomUploaderItem {
    fn default() -> Self {
        Self {
            version: "16.1.0".into(),
            name: String::new(),
            destination_type: "ImageUploader, TextUploader, FileUploader".into(),
            request_method: "POST".into(),
            request_url: String::new(),
            parameters: IndexMap::new(),
            headers: IndexMap::new(),
            body: "MultipartFormData".into(),
            arguments: IndexMap::new(),
            // ShareX default: empty. A missing FileFormName in a .sxcu means "no file part"
            // (text uploaders / shorteners); new uploaders get "file" via `new_default()`.
            file_form_name: String::new(),
            data: String::new(),
            regex_list: Vec::new(),
            url: String::new(),
            thumbnail_url: String::new(),
            deletion_url: String::new(),
            error_message: String::new(),
            request_type: None,
            response_type: None,
        }
    }
}

pub const BODY_TYPES: &[&str] = &[
    "None",
    "MultipartFormData",
    "FormURLEncoded",
    "JSON",
    "XML",
    "Binary",
];
pub const METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE"];
pub const DESTINATION_FLAGS: &[(&str, Category)] = &[
    ("ImageUploader", Category::Image),
    ("TextUploader", Category::Text),
    ("FileUploader", Category::File),
    ("URLShortener", Category::UrlShortener),
    ("URLSharingService", Category::UrlSharing),
];

impl CustomUploaderItem {
    /// A new uploader created in the UI: multipart upload with the file in the `file` field.
    // Remove the allow once the "New uploader" button in ui/destinations.rs calls this.
    #[allow(dead_code)]
    pub fn new_default(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            file_form_name: "file".into(),
            ..Default::default()
        }
    }

    pub fn from_json(text: &str) -> Result<Self> {
        let text = text.trim_start_matches('\u{feff}');
        let mut item: CustomUploaderItem =
            serde_json::from_str(text).context("invalid .sxcu JSON")?;
        item.migrate();
        if item.name.trim().is_empty() {
            item.name = url::Url::parse(&item.request_url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_string))
                .unwrap_or_else(|| "Custom uploader".into());
        }
        Ok(item)
    }

    pub fn from_file(path: &Path) -> Result<Self> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Self::from_json(&text)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    pub fn destination_categories(&self) -> Vec<Category> {
        let flags: Vec<String> = self
            .destination_type
            .split(',')
            .map(|s| s.trim().to_ascii_lowercase())
            .collect();
        DESTINATION_FLAGS
            .iter()
            .filter(|(f, _)| flags.iter().any(|x| x == &f.to_ascii_lowercase()))
            .map(|(_, c)| *c)
            .collect()
    }

    fn method(&self) -> String {
        let m = self.request_method.trim().to_ascii_uppercase();
        if m.is_empty() { "POST".into() } else { m }
    }

    fn body_type(&self) -> String {
        let b = self.body.trim();
        BODY_TYPES
            .iter()
            .find(|t| t.eq_ignore_ascii_case(b))
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                if b.is_empty() {
                    "None".into()
                } else {
                    b.to_string()
                }
            })
    }

    /// Convert legacy ShareX syntax and fields to the 13.7+ format.
    pub fn migrate(&mut self) {
        let legacy = self.request_type.is_some()
            || self.response_type.is_some()
            || [
                &self.url,
                &self.thumbnail_url,
                &self.deletion_url,
                &self.request_url,
                &self.data,
            ]
            .iter()
            .any(|s| s.contains('$'))
                && !self.url.contains('{');
        if let Some(rt) = self.request_type.take() {
            if self.request_method.is_empty() || self.request_method == "POST" {
                self.request_method = rt.to_ascii_uppercase();
            }
            if self.body.is_empty() || self.body == "MultipartFormData" {
                self.body = if !self.file_form_name.is_empty() {
                    "MultipartFormData".into()
                } else if self.arguments.is_empty() || self.request_method == "GET" {
                    // Legacy GET requests sent arguments as query parameters.
                    if self.request_method == "GET" {
                        let args = std::mem::take(&mut self.arguments);
                        self.parameters.extend(args);
                    }
                    "None".into()
                } else {
                    "FormURLEncoded".into()
                };
            }
        }
        if !legacy {
            return;
        }
        let regex_list = self.regex_list.clone();
        let conv = |s: &str| migrate_syntax(s, &regex_list);
        self.request_url = conv(&self.request_url);
        self.url = conv(&self.url);
        self.thumbnail_url = conv(&self.thumbnail_url);
        self.deletion_url = conv(&self.deletion_url);
        self.error_message = conv(&self.error_message);
        self.data = conv(&self.data);
        for v in self
            .arguments
            .values_mut()
            .chain(self.headers.values_mut())
            .chain(self.parameters.values_mut())
        {
            *v = conv(v);
        }
        match self.response_type.take().as_deref() {
            Some("RedirectionURL") if self.url.is_empty() => self.url = "{responseurl}".into(),
            Some("LocationHeader") if self.url.is_empty() => self.url = "{header:Location}".into(),
            _ => {}
        }
    }
}

/// `$json:data.link$` → `{json:data.link}`, `$regex:1,1$` → `{regex:<pattern>|1}` …
fn migrate_syntax(s: &str, regex_list: &[String]) -> String {
    if !s.contains('$') {
        return s.to_string();
    }
    let re = regex::Regex::new(r"\$([a-zA-Z]+)(?::((?:[^$\\]|\\.)*))?\$").unwrap();
    re.replace_all(s, |c: &regex::Captures| {
        let name = c[1].to_ascii_lowercase();
        let args = c.get(2).map(|m| m.as_str()).unwrap_or("");
        let escape = |a: &str| a.replace('{', "\\{").replace('}', "\\}");
        match name.as_str() {
            "regex" => {
                let mut parts = args.split(',');
                let idx: usize = parts
                    .next()
                    .and_then(|p| p.trim().parse().ok())
                    .unwrap_or(1);
                let group = parts.next().unwrap_or("").trim();
                let pattern = regex_list
                    .get(idx.saturating_sub(1))
                    .cloned()
                    .unwrap_or_default();
                let pattern = escape(&pattern).replace('|', "\\|");
                if group.is_empty() {
                    format!("{{regex:{pattern}}}")
                } else {
                    format!("{{regex:{pattern}|{group}}}")
                }
            }
            "prompt" => format!("{{inputbox:{}}}", escape(args)),
            _ if args.is_empty() => format!("{{{name}}}"),
            _ => format!("{{{name}:{}}}", escape(args)),
        }
    })
    .into_owned()
}

// ------------------------------------------------------------------------------------------
// Syntax parser
// ------------------------------------------------------------------------------------------

const FUNCTIONS: &[&str] = &[
    "response",
    "responseurl",
    "header",
    "json",
    "xml",
    "regex",
    "random",
    "select",
    "inputbox",
    "prompt",
    "input",
    "filename",
    "outputurl",
    "base64",
];

#[derive(Default, Clone)]
pub struct ResponseInfo {
    pub status: u16,
    pub text: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Encode {
    None,
    Url,
    Json,
    Xml,
}

pub struct SyntaxParser<'a> {
    pub file_name: String,
    pub input: String,
    pub response: Option<&'a ResponseInfo>,
    pub output_url: String,
    pub encode: Encode,
    pub ctx: Option<&'a UploadContext>,
}

impl<'a> SyntaxParser<'a> {
    pub fn new(file_name: &str, input: &str) -> Self {
        Self {
            file_name: file_name.into(),
            input: input.into(),
            response: None,
            output_url: String::new(),
            encode: Encode::None,
            ctx: None,
        }
    }

    pub fn parse(&self, text: &str) -> Result<String> {
        let chars: Vec<char> = text.chars().collect();
        let mut pos = 0;
        let out = self.parse_text(&chars, &mut pos, &[], 0)?;
        Ok(out)
    }

    fn parse_text(
        &self,
        c: &[char],
        pos: &mut usize,
        stops: &[char],
        depth: usize,
    ) -> Result<String> {
        let mut out = String::new();
        while *pos < c.len() {
            let ch = c[*pos];
            if ch == '\\' && *pos + 1 < c.len() {
                out.push(c[*pos + 1]);
                *pos += 2;
            } else if stops.contains(&ch) {
                return Ok(out);
            } else if ch == '{' && Self::is_call_start(c, *pos + 1) {
                *pos += 1;
                let value = self.parse_call(c, pos, depth + 1)?;
                if depth == 0 {
                    out.push_str(&self.encode_value(&value));
                } else {
                    out.push_str(&value);
                }
            } else {
                out.push(ch);
                *pos += 1;
            }
        }
        Ok(out)
    }

    /// `{` only starts a function call when followed by a known function name; otherwise it is
    /// literal text (so JSON bodies like `{"a":"{input}"}` work, as in ShareX).
    fn is_call_start(c: &[char], start: usize) -> bool {
        let mut name = String::new();
        for &ch in &c[start.min(c.len())..] {
            if ch == ':' || ch == '}' {
                return FUNCTIONS.contains(&name.to_ascii_lowercase().as_str());
            }
            if !ch.is_ascii_alphanumeric() {
                return false;
            }
            name.push(ch);
        }
        false
    }

    fn parse_call(&self, c: &[char], pos: &mut usize, depth: usize) -> Result<String> {
        let mut name = String::new();
        while *pos < c.len() && c[*pos] != ':' && c[*pos] != '}' {
            name.push(c[*pos]);
            *pos += 1;
        }
        let mut params = Vec::new();
        if *pos < c.len() && c[*pos] == ':' {
            *pos += 1;
            loop {
                let p = self.parse_text(c, pos, &['|', '}'], depth)?;
                params.push(p);
                if *pos >= c.len() {
                    bail!("Unclosed function call '{{{name}'");
                }
                if c[*pos] == '|' {
                    *pos += 1;
                    continue;
                }
                break;
            }
        }
        if *pos >= c.len() || c[*pos] != '}' {
            bail!("Unclosed function call '{{{name}'");
        }
        *pos += 1;
        self.call(name.trim(), &params)
    }

    fn encode_value(&self, v: &str) -> String {
        match self.encode {
            Encode::None => v.to_string(),
            Encode::Url => urlencoding::encode(v).into_owned(),
            Encode::Json => {
                let s = serde_json::to_string(v).unwrap_or_default();
                s[1..s.len() - 1].to_string()
            }
            Encode::Xml => v
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;")
                .replace('\'', "&apos;"),
        }
    }

    fn response(&self) -> Result<&ResponseInfo> {
        self.response
            .ok_or_else(|| anyhow!("response is not available here"))
    }

    fn call(&self, name: &str, p: &[String]) -> Result<String> {
        Ok(match name.to_ascii_lowercase().as_str() {
            "response" => self.response()?.text.clone(),
            "responseurl" => self.response()?.url.clone(),
            "header" => {
                let key = p.first().ok_or_else(|| anyhow!("header requires a name"))?;
                self.response()?
                    .headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(key))
                    .map(|(_, v)| v.clone())
                    .unwrap_or_default()
            }
            "json" => {
                let (input, path) = match p.len() {
                    0 => bail!("json requires a path"),
                    1 => (self.response()?.text.as_str(), p[0].as_str()),
                    _ => (p[0].as_str(), p[1].as_str()),
                };
                let v: Value = serde_json::from_str(input).context("response is not valid JSON")?;
                json_select(&v, path)
                    .map(|v| match v {
                        Value::String(s) => s.clone(),
                        Value::Null => String::new(),
                        other => other.to_string(),
                    })
                    .unwrap_or_default()
            }
            "xml" => {
                let (input, path) = match p.len() {
                    0 => bail!("xml requires an XPath"),
                    1 => (self.response()?.text.as_str(), p[0].as_str()),
                    _ => (p[0].as_str(), p[1].as_str()),
                };
                xml_select(input, path).unwrap_or_default()
            }
            "regex" => {
                let pattern = p
                    .first()
                    .ok_or_else(|| anyhow!("regex requires a pattern"))?;
                let re = regex::Regex::new(pattern)
                    .with_context(|| format!("invalid regex {pattern}"))?;
                let text = &self.response()?.text;
                match re.captures(text) {
                    Some(caps) => match p.get(1).map(|s| s.trim()).filter(|s| !s.is_empty()) {
                        Some(g) => match g.parse::<usize>() {
                            Ok(i) => caps
                                .get(i)
                                .map(|m| m.as_str().to_string())
                                .unwrap_or_default(),
                            Err(_) => caps
                                .name(g)
                                .map(|m| m.as_str().to_string())
                                .unwrap_or_default(),
                        },
                        None => caps.get(0).unwrap().as_str().to_string(),
                    },
                    None => String::new(),
                }
            }
            "random" => p
                .choose(&mut rand::thread_rng())
                .cloned()
                .unwrap_or_default(),
            "select" => {
                let picked = self.ctx.and_then(|c| c.select.as_ref()).and_then(|f| f(p));
                picked.or_else(|| p.first().cloned()).unwrap_or_default()
            }
            "inputbox" | "prompt" => {
                let title = p.first().map(String::as_str).unwrap_or("Input");
                let default = p.get(1).map(String::as_str).unwrap_or("");
                self.ctx
                    .and_then(|c| c.prompt.as_ref())
                    .and_then(|f| f(title, default))
                    .unwrap_or_else(|| default.to_string())
            }
            "input" => self.input.clone(),
            "filename" => self.file_name.clone(),
            "outputurl" => self.output_url.clone(),
            "base64" => base64::engine::general_purpose::STANDARD
                .encode(p.first().map(String::as_str).unwrap_or("")),
            other => bail!("Unknown custom uploader function '{other}'"),
        })
    }
}

/// Newtonsoft-style `SelectToken` subset: `$.data.files[0].url`, `data['url']`, `[0].link`.
pub fn json_select<'v>(v: &'v Value, path: &str) -> Option<&'v Value> {
    let path = path.trim();
    let path = path.strip_prefix('$').unwrap_or(path);
    let mut cur = v;
    let chars: Vec<char> = path.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '.' => i += 1,
            '[' => {
                let end = chars[i..].iter().position(|&c| c == ']')? + i;
                let inner: String = chars[i + 1..end].iter().collect();
                let inner = inner.trim();
                if let Ok(idx) = inner.parse::<i64>() {
                    let arr = cur.as_array()?;
                    let idx = if idx < 0 { arr.len() as i64 + idx } else { idx };
                    cur = arr.get(idx as usize)?;
                } else {
                    let key = inner.trim_matches(|c| c == '\'' || c == '"');
                    cur = cur.get(key)?;
                }
                i = end + 1;
            }
            _ => {
                let start = i;
                while i < chars.len() && chars[i] != '.' && chars[i] != '[' {
                    i += 1;
                }
                let key: String = chars[start..i].iter().collect();
                cur = match (cur, key.parse::<usize>()) {
                    (Value::Array(a), Ok(idx)) => a.get(idx)?,
                    _ => cur.get(&key)?,
                };
            }
        }
    }
    Some(cur)
}

#[derive(Debug, Default)]
struct XmlNode {
    name: String,
    attrs: Vec<(String, String)>,
    text: String,
    children: Vec<XmlNode>,
}

fn parse_xml(input: &str) -> Option<XmlNode> {
    use quick_xml::events::Event;
    // Entity references arrive as separate events, so text is trimmed per node, not per chunk.
    let mut reader = quick_xml::Reader::from_str(input);
    let mut stack: Vec<XmlNode> = vec![XmlNode {
        name: "#document".into(),
        ..Default::default()
    }];
    loop {
        match reader.read_event().ok()? {
            Event::Start(e) => {
                let node = xml_node_from(&e);
                stack.push(node);
            }
            Event::Empty(e) => {
                let node = xml_node_from(&e);
                stack.last_mut()?.children.push(node);
            }
            Event::End(_) => {
                let mut node = stack.pop()?;
                node.text = node.text.trim().to_string();
                stack.last_mut()?.children.push(node);
            }
            Event::Text(t) => {
                if let Some(last) = stack.last_mut() {
                    last.text.push_str(&t.decode().ok()?);
                }
            }
            Event::GeneralRef(r) => {
                let resolved = match r.resolve_char_ref().ok()? {
                    Some(c) => c.to_string(),
                    None => {
                        let name = r.decode().ok()?;
                        quick_xml::escape::resolve_predefined_entity(&name)
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("&{name};"))
                    }
                };
                if let Some(last) = stack.last_mut() {
                    last.text.push_str(&resolved);
                }
            }
            Event::CData(t) => {
                if let Some(last) = stack.last_mut() {
                    last.text.push_str(&String::from_utf8_lossy(&t));
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    stack.into_iter().next()
}

fn xml_node_from(e: &quick_xml::events::BytesStart) -> XmlNode {
    let name = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
    let attrs = e
        .attributes()
        .flatten()
        .map(|a| {
            (
                String::from_utf8_lossy(a.key.local_name().as_ref()).into_owned(),
                a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                    .map(|v| v.into_owned())
                    .unwrap_or_default(),
            )
        })
        .collect();
    XmlNode {
        name,
        attrs,
        ..Default::default()
    }
}

/// Minimal XPath: `/a/b/c`, `//c`, `/a/b[2]`, `/a/b/@attr`, `/a/b/text()`.
pub fn xml_select(input: &str, xpath: &str) -> Option<String> {
    let doc = parse_xml(input)?;
    let mut nodes: Vec<&XmlNode> = vec![&doc];
    let mut rest = xpath.trim();
    while !rest.is_empty() {
        let descendant = rest.starts_with("//");
        rest = rest.trim_start_matches('/');
        let (step, tail) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        rest = tail;
        if let Some(attr) = step.strip_prefix('@') {
            return nodes.first().and_then(|n| {
                n.attrs
                    .iter()
                    .find(|(k, _)| k == attr)
                    .map(|(_, v)| v.clone())
            });
        }
        if step == "text()" {
            break;
        }
        let (name, index) = match step.find('[') {
            Some(i) => (
                &step[..i],
                step[i + 1..]
                    .trim_end_matches(']')
                    .trim()
                    .parse::<usize>()
                    .ok(),
            ),
            None => (step, None),
        };
        let mut next = Vec::new();
        for n in &nodes {
            if descendant {
                collect_descendants(n, name, &mut next);
            } else {
                next.extend(n.children.iter().filter(|c| name == "*" || c.name == name));
            }
        }
        if let Some(i) = index {
            next = next
                .into_iter()
                .nth(i.saturating_sub(1))
                .into_iter()
                .collect();
        }
        nodes = next;
        if nodes.is_empty() {
            return None;
        }
    }
    nodes.first().map(|n| collect_text(n))
}

fn collect_descendants<'a>(n: &'a XmlNode, name: &str, out: &mut Vec<&'a XmlNode>) {
    for c in &n.children {
        if name == "*" || c.name == name {
            out.push(c);
        }
        collect_descendants(c, name, out);
    }
}

fn collect_text(n: &XmlNode) -> String {
    let mut s = n.text.clone();
    for c in &n.children {
        s.push_str(&collect_text(c));
    }
    s
}

// ------------------------------------------------------------------------------------------
// Request execution
// ------------------------------------------------------------------------------------------

pub enum Payload<'a> {
    File(&'a FileRequest<'a>),
    Text { text: &'a str, file_name: &'a str },
    Url(&'a str),
}

impl CustomUploaderItem {
    pub fn execute(
        &self,
        ctx: &UploadContext,
        payload: Payload,
    ) -> Result<(UploadResult, ResponseInfo)> {
        if self.request_url.trim().is_empty() {
            bail!("Custom uploader '{}' has no request URL", self.name);
        }
        let (file_name, input) = match &payload {
            Payload::File(f) => (f.file_name.to_string(), String::new()),
            Payload::Text { text, file_name } => (file_name.to_string(), text.to_string()),
            Payload::Url(u) => (String::new(), u.to_string()),
        };
        let mut parser = SyntaxParser::new(&file_name, &input);
        parser.ctx = Some(ctx);

        // URL + query parameters.
        parser.encode = Encode::Url;
        let mut url = parser.parse(&self.request_url)?;
        parser.encode = Encode::None;
        if !self.parameters.is_empty() {
            let mut u =
                url::Url::parse(&url).with_context(|| format!("invalid request URL {url}"))?;
            {
                let mut q = u.query_pairs_mut();
                for (k, v) in &self.parameters {
                    q.append_pair(&parser.parse(k)?, &parser.parse(v)?);
                }
            }
            url = u.to_string();
        }

        let method =
            reqwest::Method::from_bytes(self.method().as_bytes()).context("invalid HTTP method")?;
        let client = http::client();
        let mut rb = client.request(method, &url);

        let mut headers = HeaderMap::new();
        for (k, v) in &self.headers {
            let name = HeaderName::from_bytes(parser.parse(k)?.as_bytes())
                .context("invalid header name")?;
            headers.insert(
                name,
                HeaderValue::from_str(&parser.parse(v)?).context("invalid header value")?,
            );
        }

        let body = self.body_type();
        let parse_args = |p: &SyntaxParser| -> Result<Vec<(String, String)>> {
            self.arguments
                .iter()
                .map(|(k, v)| Ok((p.parse(k)?, p.parse(v)?)))
                .collect()
        };
        match body.as_str() {
            "None" => {}
            "MultipartFormData" => {
                let mut form = multipart::Form::new();
                for (k, v) in parse_args(&parser)? {
                    form = form.text(k, v);
                }
                let text_req;
                let file_req = match &payload {
                    Payload::File(f) => Some(*f),
                    Payload::Text { text, file_name } if !self.file_form_name.is_empty() => {
                        text_req = FileRequest {
                            data: text.as_bytes(),
                            file_name,
                            mime: "text/plain".into(),
                        };
                        Some(&text_req)
                    }
                    _ => None,
                };
                if let Some(f) = file_req {
                    if self.file_form_name.is_empty() {
                        bail!("FileFormName is required for multipart file uploads");
                    }
                    form = form.part(
                        parser.parse(&self.file_form_name)?,
                        http::file_part(f, ctx)?,
                    );
                }
                rb = rb.multipart(form);
            }
            "FormURLEncoded" => {
                rb = rb.form(&parse_args(&parser)?);
            }
            "JSON" | "XML" => {
                parser.encode = if body == "JSON" {
                    Encode::Json
                } else {
                    Encode::Xml
                };
                let data = parser.parse(&self.data)?;
                parser.encode = Encode::None;
                if !headers.contains_key(CONTENT_TYPE) {
                    let ct = if body == "JSON" {
                        "application/json"
                    } else {
                        "application/xml"
                    };
                    headers.insert(CONTENT_TYPE, HeaderValue::from_static(ct));
                }
                rb = rb.body(data);
            }
            "Binary" => {
                let (data, mime): (&[u8], String) = match &payload {
                    Payload::File(f) => (f.data, f.mime.clone()),
                    Payload::Text { text, .. } => (text.as_bytes(), "text/plain".into()),
                    Payload::Url(u) => (u.as_bytes(), "text/plain".into()),
                };
                if !headers.contains_key(CONTENT_TYPE) {
                    headers.insert(CONTENT_TYPE, HeaderValue::from_str(&mime)?);
                }
                rb = rb.body(http::body(data, ctx));
            }
            other => bail!("Unsupported body type '{other}'"),
        }
        rb = rb.headers(headers);

        let resp = http::send(rb)?;
        let info = ResponseInfo {
            status: resp.status().as_u16(),
            url: resp.url().to_string(),
            headers: resp
                .headers()
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_str().unwrap_or_default().to_string()))
                .collect(),
            text: resp.text().unwrap_or_default(),
        };
        let mut parser = SyntaxParser::new(&file_name, &input);
        parser.ctx = Some(ctx);
        parser.response = Some(&info);

        if !(200..300).contains(&info.status) {
            let msg = if self.error_message.is_empty() {
                truncate(&info.text, 500)
            } else {
                parser
                    .parse(&self.error_message)
                    .unwrap_or_else(|_| truncate(&info.text, 500))
            };
            bail!("HTTP {}: {msg}", info.status);
        }

        let mut result = UploadResult {
            response: info.text.clone(),
            is_url_expected: true,
            ..Default::default()
        };
        result.url = if self.url.trim().is_empty() {
            info.text.trim().to_string()
        } else {
            parser.parse(&self.url)?.trim().to_string()
        };
        parser.output_url = result.url.clone();
        if !self.thumbnail_url.is_empty() {
            result.thumbnail_url = parser.parse(&self.thumbnail_url)?;
        }
        if !self.deletion_url.is_empty() {
            result.deletion_url = parser.parse(&self.deletion_url)?;
        }
        if result.url.is_empty()
            && !self.error_message.is_empty()
            && let Ok(msg) = parser.parse(&self.error_message)
            && !msg.is_empty()
        {
            bail!("{msg}");
        }
        Ok((result, info))
    }
}

/// Adapter exposing a custom uploader as a [`Service`].
pub struct CustomUploaderService {
    pub item: CustomUploaderItem,
    id: String,
    categories: Vec<Category>,
}

impl CustomUploaderService {
    pub fn new(item: CustomUploaderItem) -> Self {
        Self {
            id: format!("custom:{}", item.name),
            categories: item.destination_categories(),
            item,
        }
    }
}

impl Service for CustomUploaderService {
    fn id(&self) -> &str {
        &self.id
    }
    fn name(&self) -> &str {
        &self.item.name
    }
    fn categories(&self) -> &[Category] {
        &self.categories
    }
    fn upload_file(
        &self,
        _cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        Ok(self.item.execute(ctx, Payload::File(req))?.0)
    }
    fn upload_text(
        &self,
        _cfg: &mut Value,
        ctx: &UploadContext,
        text: &str,
        file_name: &str,
    ) -> Result<UploadResult> {
        Ok(self.item.execute(ctx, Payload::Text { text, file_name })?.0)
    }
    fn shorten_url(
        &self,
        _cfg: &mut Value,
        ctx: &UploadContext,
        url: &str,
    ) -> Result<UploadResult> {
        let (mut r, _) = self.item.execute(ctx, Payload::Url(url))?;
        r.shortened_url = std::mem::take(&mut r.url);
        r.url = url.to_string();
        Ok(r)
    }
    fn share_url(&self, _cfg: &mut Value, ctx: &UploadContext, url: &str) -> Result<String> {
        self.item.execute(ctx, Payload::Url(url))?;
        Ok(String::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resp(text: &str) -> ResponseInfo {
        ResponseInfo {
            status: 200,
            text: text.into(),
            url: "https://x/y".into(),
            headers: vec![("Location".into(), "https://loc".into())],
        }
    }

    #[test]
    fn parses_functions() {
        let r = resp(
            r#"{"data":{"link":"https://i.example/abc.png","files":[{"url":"u0"},{"url":"u1"}]}}"#,
        );
        let mut p = SyntaxParser::new("a.png", "hello");
        p.response = Some(&r);
        assert_eq!(
            p.parse("{json:data.link}").unwrap(),
            "https://i.example/abc.png"
        );
        assert_eq!(p.parse("{json:$.data.files[1].url}").unwrap(), "u1");
        assert_eq!(p.parse("{json:data['files'][0].url}").unwrap(), "u0");
        assert_eq!(
            p.parse("x/{filename}?t={input}").unwrap(),
            "x/a.png?t=hello"
        );
        assert_eq!(p.parse("{header:location}").unwrap(), "https://loc");
        assert_eq!(p.parse("{regex:abc\\.(png)|1}").unwrap(), "png");
        assert_eq!(p.parse("\\{literal\\}").unwrap(), "{literal}");
        assert_eq!(p.parse("{base64:user:pass}").unwrap(), "dXNlcjpwYXNz");
        assert_eq!(
            p.parse("{json:{response}|data.link}").unwrap(),
            "https://i.example/abc.png"
        );
        assert!(["a", "b"].contains(&p.parse("{random:a|b}").unwrap().as_str()));
    }

    #[test]
    fn xml_paths() {
        let x = r#"<?xml version="1.0"?><rsp stat="ok"><image><url>https://u</url><thumb size="s">t</thumb></image></rsp>"#;
        assert_eq!(
            xml_select(x, "/rsp/image/url").as_deref(),
            Some("https://u")
        );
        assert_eq!(xml_select(x, "//thumb").as_deref(), Some("t"));
        assert_eq!(xml_select(x, "/rsp/@stat").as_deref(), Some("ok"));

        // Entity and character references inside text and attributes.
        let x = "<r a=\"x&amp;y\">\n  <u>https://h/?a=1&amp;b=2 &#x26; c&#33;</u>\n</r>";
        assert_eq!(
            xml_select(x, "/r/u").as_deref(),
            Some("https://h/?a=1&b=2 & c!")
        );
        assert_eq!(xml_select(x, "/r/@a").as_deref(), Some("x&y"));
    }

    #[test]
    fn json_encoding() {
        let mut p = SyntaxParser::new("a", "quote\"d");
        p.encode = Encode::Json;
        assert_eq!(
            p.parse(r#"{"t":"{input}"}"#).unwrap(),
            r#"{"t":"quote\"d"}"#
        );
    }

    #[test]
    fn migrates_legacy() {
        let legacy = r#"{"Name":"old","RequestType":"POST","RequestURL":"https://h/up","FileFormName":"f",
          "RegexList":["(https://[^\"]+)"],"URL":"$json:data.url$","ThumbnailURL":"$regex:1,1$","DeletionURL":"$response$"}"#;
        let item = CustomUploaderItem::from_json(legacy).unwrap();
        assert_eq!(item.url, "{json:data.url}");
        assert_eq!(item.deletion_url, "{response}");
        assert!(item.thumbnail_url.starts_with("{regex:(https://"));
        assert_eq!(item.body, "MultipartFormData");
    }

    #[test]
    fn sxcu_roundtrip() {
        let sxcu = r#"{
          "Version": "15.0.0", "Name": "catbox.moe", "DestinationType": "ImageUploader, FileUploader",
          "RequestMethod": "POST", "RequestURL": "https://catbox.moe/user/api.php",
          "Body": "MultipartFormData", "Arguments": {"reqtype": "fileupload"}, "FileFormName": "fileToUpload"
        }"#;
        let item = CustomUploaderItem::from_json(sxcu).unwrap();
        assert_eq!(
            item.destination_categories(),
            vec![Category::Image, Category::File]
        );
        let back = CustomUploaderItem::from_json(&item.to_json()).unwrap();
        assert_eq!(item, back);
    }

    #[test]
    fn file_form_name_defaults_to_empty() {
        // Text uploader without FileFormName: the text goes into the arguments only.
        let sxcu = r#"{"Name":"paste","DestinationType":"TextUploader","RequestURL":"https://p/api",
          "Body":"MultipartFormData","Arguments":{"content":"{input}"}}"#;
        let item = CustomUploaderItem::from_json(sxcu).unwrap();
        assert_eq!(item.file_form_name, "");
        assert!(!item.to_json().contains("FileFormName"));

        // Legacy GET shortener: arguments become query parameters, no multipart body.
        let legacy = r#"{"Name":"short","DestinationType":"URLShortener","RequestType":"GET",
          "RequestURL":"https://s/api","Arguments":{"url":"$input$"},"URL":"$response$"}"#;
        let item = CustomUploaderItem::from_json(legacy).unwrap();
        assert_eq!(item.request_method, "GET");
        assert_eq!(item.body, "None");
        assert!(item.arguments.is_empty());
        assert_eq!(item.parameters["url"], "{input}");

        let new = CustomUploaderItem::new_default("New");
        assert_eq!(new.name, "New");
        assert_eq!(new.file_form_name, "file");
    }
}

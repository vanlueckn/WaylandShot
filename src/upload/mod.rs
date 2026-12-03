//! Upload destinations. Every service implements [`Service`]; its settings live as a JSON
//! object in `UploadersConfig::services[id]` and are described by [`Field`]s so the
//! destination settings UI can be generated automatically.

pub mod custom;
pub mod http;
pub mod oauth;
pub mod prompt;
pub mod services;

#[cfg(test)]
mod live_tests;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::config::UploadersConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Category {
    Image,
    Text,
    File,
    UrlShortener,
    UrlSharing,
}

impl Category {
    pub const ALL: &'static [Category] = &[
        Category::Image,
        Category::Text,
        Category::File,
        Category::UrlShortener,
        Category::UrlSharing,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Category::Image => "Image uploaders",
            Category::Text => "Text uploaders",
            Category::File => "File uploaders",
            Category::UrlShortener => "URL shorteners",
            Category::UrlSharing => "URL sharing services",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct UploadResult {
    pub url: String,
    pub thumbnail_url: String,
    pub deletion_url: String,
    pub shortened_url: String,
    /// Raw response body (shown in the debug/response viewer).
    pub response: String,
    pub is_url_expected: bool,
}

impl UploadResult {
    pub fn url(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            is_url_expected: true,
            ..Default::default()
        }
    }
    pub fn best_url(&self) -> &str {
        if !self.shortened_url.is_empty() {
            &self.shortened_url
        } else {
            &self.url
        }
    }
}

/// Progress + cancellation shared between the worker thread and the UI.
#[derive(Clone, Default)]
pub struct UploadContext {
    pub cancelled: Arc<AtomicBool>,
    pub progress: Option<Arc<dyn Fn(u64, u64) + Send + Sync>>,
    /// Interactive callbacks for custom uploader `{prompt:}` / `{select:}` functions.
    /// Without UI these fall back to the default / first value.
    pub prompt: Option<Arc<dyn Fn(&str, &str) -> Option<String> + Send + Sync>>,
    pub select: Option<Arc<dyn Fn(&[String]) -> Option<String> + Send + Sync>>,
}

impl UploadContext {
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
    pub fn report(&self, done: u64, total: u64) {
        if let Some(p) = &self.progress {
            p(done, total);
        }
    }
}

pub struct FileRequest<'a> {
    pub data: &'a [u8],
    pub file_name: &'a str,
    pub mime: String,
}

impl<'a> FileRequest<'a> {
    pub fn new(data: &'a [u8], file_name: &'a str) -> Self {
        let mime = mime_guess::from_path(file_name)
            .first_or_octet_stream()
            .essence_str()
            .to_string();
        Self {
            data,
            file_name,
            mime,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum FieldKind {
    Text,
    Password,
    Multiline,
    Bool,
    Number,
    /// One of the given values (value, label).
    Choice(Vec<(&'static str, &'static str)>),
    /// Read-only informational line.
    Info,
    /// Button that triggers `Service::action(name)`, e.g. OAuth login.
    Action,
}

#[derive(Debug, Clone)]
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub kind: FieldKind,
    pub default: Value,
    pub help: &'static str,
}

impl Field {
    pub fn text(key: &'static str, label: &'static str, default: &str) -> Self {
        Self {
            key,
            label,
            kind: FieldKind::Text,
            default: Value::String(default.into()),
            help: "",
        }
    }
    pub fn password(key: &'static str, label: &'static str) -> Self {
        Self {
            key,
            label,
            kind: FieldKind::Password,
            default: Value::String(String::new()),
            help: "",
        }
    }
    pub fn multiline(key: &'static str, label: &'static str, default: &str) -> Self {
        Self {
            key,
            label,
            kind: FieldKind::Multiline,
            default: Value::String(default.into()),
            help: "",
        }
    }
    pub fn bool(key: &'static str, label: &'static str, default: bool) -> Self {
        Self {
            key,
            label,
            kind: FieldKind::Bool,
            default: Value::Bool(default),
            help: "",
        }
    }
    pub fn number(key: &'static str, label: &'static str, default: i64) -> Self {
        Self {
            key,
            label,
            kind: FieldKind::Number,
            default: Value::from(default),
            help: "",
        }
    }
    pub fn choice(
        key: &'static str,
        label: &'static str,
        options: Vec<(&'static str, &'static str)>,
        default: &str,
    ) -> Self {
        Self {
            key,
            label,
            kind: FieldKind::Choice(options),
            default: Value::String(default.into()),
            help: "",
        }
    }
    pub fn info(label: &'static str) -> Self {
        Self {
            key: "",
            label,
            kind: FieldKind::Info,
            default: Value::Null,
            help: "",
        }
    }
    pub fn action(key: &'static str, label: &'static str) -> Self {
        Self {
            key,
            label,
            kind: FieldKind::Action,
            default: Value::Null,
            help: "",
        }
    }
    pub fn help(mut self, help: &'static str) -> Self {
        self.help = help;
        self
    }
}

/// Typed accessors on a service's JSON settings object.
pub trait SettingsExt {
    fn str(&self, key: &str) -> String;
    fn bool(&self, key: &str) -> bool;
    fn int(&self, key: &str) -> i64;
    fn set(&mut self, key: &str, v: impl Into<Value>);
}

impl SettingsExt for Value {
    fn str(&self, key: &str) -> String {
        match self.get(key) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            Some(Value::Bool(b)) => b.to_string(),
            _ => String::new(),
        }
    }
    fn bool(&self, key: &str) -> bool {
        match self.get(key) {
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => s == "true",
            _ => false,
        }
    }
    fn int(&self, key: &str) -> i64 {
        match self.get(key) {
            Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
            Some(Value::String(s)) => s.parse().unwrap_or(0),
            _ => 0,
        }
    }
    fn set(&mut self, key: &str, v: impl Into<Value>) {
        if !self.is_object() {
            *self = Value::Object(Default::default());
        }
        self.as_object_mut()
            .unwrap()
            .insert(key.to_string(), v.into());
    }
}

/// An upload destination. `cfg` is the service's settings object, which the service may
/// update (e.g. refreshed OAuth tokens); the caller persists it afterwards.
pub trait Service: Send + Sync {
    fn id(&self) -> &str;
    fn name(&self) -> &str;
    fn categories(&self) -> &[Category];
    fn fields(&self) -> Vec<Field> {
        Vec::new()
    }
    /// Whether the service has the settings it needs (shown as a warning in the UI).
    fn is_configured(&self, _cfg: &Value) -> bool {
        true
    }
    fn upload_file(
        &self,
        _cfg: &mut Value,
        _ctx: &UploadContext,
        _req: &FileRequest,
    ) -> Result<UploadResult> {
        bail!("{} does not support file uploads", self.name())
    }
    fn upload_text(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        text: &str,
        file_name: &str,
    ) -> Result<UploadResult> {
        self.upload_file(
            cfg,
            ctx,
            &FileRequest {
                data: text.as_bytes(),
                file_name,
                mime: "text/plain".into(),
            },
        )
    }
    fn shorten_url(
        &self,
        _cfg: &mut Value,
        _ctx: &UploadContext,
        _url: &str,
    ) -> Result<UploadResult> {
        bail!("{} cannot shorten URLs", self.name())
    }
    /// URL sharing services return the URL to open (or perform the share themselves and
    /// return an empty string).
    fn share_url(&self, _cfg: &mut Value, _ctx: &UploadContext, _url: &str) -> Result<String> {
        bail!("{} cannot share URLs", self.name())
    }
    /// Handle an `Action` field (e.g. "authorize" for OAuth). Returns a status message.
    fn action(&self, _cfg: &mut Value, action: &str) -> Result<String> {
        bail!("unknown action {action}")
    }
}

/// All built-in services.
pub fn builtin_services() -> &'static [Box<dyn Service>] {
    use once_cell::sync::Lazy;
    static SERVICES: Lazy<Vec<Box<dyn Service>>> = Lazy::new(services::all);
    &SERVICES
}

/// Resolved destination: either a built-in service or a custom uploader.
pub enum Resolved<'a> {
    Builtin(&'a dyn Service),
    Custom(Box<custom::CustomUploaderService>),
}

impl Resolved<'_> {
    pub fn service(&self) -> &dyn Service {
        match self {
            Resolved::Builtin(s) => *s,
            Resolved::Custom(c) => c.as_ref(),
        }
    }
}

pub fn resolve<'a>(id: &str, cfg: &UploadersConfig) -> Option<Resolved<'a>> {
    if let Some(name) = id.strip_prefix("custom:") {
        return cfg
            .custom(name)
            .map(|c| Resolved::Custom(Box::new(custom::CustomUploaderService::new(c.clone()))));
    }
    builtin_services()
        .iter()
        .find(|s| s.id() == id)
        .map(|s| Resolved::Builtin(s.as_ref()))
}

/// (id, display name) of all destinations for a category, including custom uploaders.
pub fn destinations_for(category: Category, cfg: &UploadersConfig) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    if matches!(category, Category::Image | Category::Text) {
        out.push(("file".into(), "File uploader".into()));
    }
    for s in builtin_services() {
        if s.categories().contains(&category) {
            out.push((s.id().to_string(), s.name().to_string()));
        }
    }
    for c in &cfg.custom_uploaders {
        if c.destination_categories().contains(&category) {
            out.push((format!("custom:{}", c.name), format!("Custom: {}", c.name)));
        }
    }
    out
}

/// Run an operation against a destination with its settings; updated settings (e.g. refreshed
/// tokens) are written back into `cfg`.
pub fn with_service<T>(
    id: &str,
    cfg: &mut UploadersConfig,
    f: impl FnOnce(&dyn Service, &mut Value) -> Result<T>,
) -> Result<T> {
    let Some(resolved) = resolve(id, cfg) else {
        bail!("Unknown upload destination '{id}'")
    };
    let service = resolved.service();
    let mut settings = cfg.service(service.id());
    let before = settings.clone();
    let result = f(service, &mut settings);
    if settings != before && !id.starts_with("custom:") {
        // The caller detects the change (compare `services`) and persists it on the main thread.
        cfg.set_service(service.id(), settings);
    }
    result
}

//! URL sharing services (ShareX "Share URL"): open a share page in the browser, or push it.

use crate::upload::http;
use crate::upload::{Category, Field, Service, SettingsExt, UploadContext};
use anyhow::{Result, bail};
use serde_json::{Value, json};

const CATS: &[Category] = &[Category::UrlSharing];

/// Services that just open a share URL; `{url}` is replaced with the encoded URL.
struct WebShare {
    id: &'static str,
    name: &'static str,
    template: &'static str,
}

impl Service for WebShare {
    fn id(&self) -> &str {
        self.id
    }
    fn name(&self) -> &str {
        self.name
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn share_url(&self, _cfg: &mut Value, _ctx: &UploadContext, url: &str) -> Result<String> {
        Ok(self.template.replace("{url}", &urlencoding::encode(url)))
    }
}

struct Email;
impl Service for Email {
    fn id(&self) -> &str {
        "email"
    }
    fn name(&self) -> &str {
        "Email"
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("to", "Default recipient", ""),
            Field::text("subject", "Subject", "Shared from WaylandShot"),
        ]
    }
    fn share_url(&self, cfg: &mut Value, _ctx: &UploadContext, url: &str) -> Result<String> {
        Ok(format!(
            "mailto:{}?subject={}&body={}",
            cfg.str("to"),
            urlencoding::encode(&cfg.str("subject")),
            urlencoding::encode(url)
        ))
    }
}

struct Pushbullet;
impl Service for Pushbullet {
    fn id(&self) -> &str {
        "pushbullet-share"
    }
    fn name(&self) -> &str {
        "Pushbullet"
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::info(
                "Uses the access token and device from the Pushbullet file uploader settings.",
            ),
            Field::password("access_token", "Access token"),
            Field::text("device_iden", "Device identifier (empty = all devices)", ""),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("access_token").is_empty()
    }
    fn share_url(&self, cfg: &mut Value, _ctx: &UploadContext, url: &str) -> Result<String> {
        let token = cfg.str("access_token");
        if token.is_empty() {
            bail!("Pushbullet access token is not set");
        }
        let mut body = json!({ "type": "link", "title": "WaylandShot", "url": url });
        let dev = cfg.str("device_iden");
        if !dev.is_empty() {
            body["device_iden"] = json!(dev);
        }
        http::send_text(
            http::client()
                .post("https://api.pushbullet.com/v2/pushes")
                .header("Access-Token", token)
                .json(&body),
        )?;
        Ok(String::new())
    }
}

pub fn services() -> Vec<Box<dyn Service>> {
    vec![
        Box::new(Email),
        Box::new(WebShare {
            id: "twitter",
            name: "X (Twitter)",
            template: "https://x.com/intent/post?text={url}",
        }),
        Box::new(WebShare {
            id: "facebook",
            name: "Facebook",
            template: "https://www.facebook.com/sharer/sharer.php?u={url}",
        }),
        Box::new(WebShare {
            id: "reddit",
            name: "Reddit",
            template: "https://www.reddit.com/submit?url={url}",
        }),
        Box::new(WebShare {
            id: "pinterest",
            name: "Pinterest",
            template: "https://pinterest.com/pin/create/button/?url={url}&media={url}",
        }),
        Box::new(WebShare {
            id: "tumblr",
            name: "Tumblr",
            template: "https://www.tumblr.com/widgets/share/tool?canonicalUrl={url}",
        }),
        Box::new(WebShare {
            id: "linkedin",
            name: "LinkedIn",
            template: "https://www.linkedin.com/sharing/share-offsite/?url={url}",
        }),
        Box::new(WebShare {
            id: "bluesky",
            name: "Bluesky",
            template: "https://bsky.app/intent/compose?text={url}",
        }),
        Box::new(WebShare {
            id: "mastodon",
            name: "Mastodon (share.joinmastodon.org)",
            template: "https://mastodonshare.com/?url={url}",
        }),
        Box::new(Pushbullet),
        Box::new(WebShare {
            id: "google-image-search",
            name: "Google Lens",
            template: "https://lens.google.com/uploadbyurl?url={url}",
        }),
        Box::new(WebShare {
            id: "bing-visual-search",
            name: "Bing visual search",
            template: "https://www.bing.com/images/search?view=detailv2&iss=sbi&q=imgurl:{url}",
        }),
    ]
}

//! Live tests against public anonymous services. They upload a small generated image, so they
//! are ignored by default and never run in CI:
//!
//! ```sh
//! cargo nextest run --run-ignored ignored-only live_
//! ```

use super::{FileRequest, Service, UploadContext, builtin_services, custom};
use serde_json::{Value, json};

fn service(id: &str) -> &'static dyn Service {
    builtin_services()
        .iter()
        .find(|s| s.id() == id)
        .unwrap_or_else(|| panic!("no service {id}"))
        .as_ref()
}

/// A small, unique PNG (random noise, so hosts never deduplicate it to an old upload).
fn test_png() -> Vec<u8> {
    let img = image::RgbaImage::from_fn(64, 48, |_, _| {
        let v: u32 = rand::random();
        image::Rgba([v as u8, (v >> 8) as u8, (v >> 16) as u8, 255])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// Fetch with curl: an independent client (some hosts treat unknown TLS clients as bots).
fn curl(args: &[&str]) -> std::process::Output {
    std::process::Command::new("curl")
        .args([
            "-sS",
            "--retry",
            "2",
            "-A",
            "Mozilla/5.0 (X11; Linux x86_64)",
        ])
        .args(args)
        .output()
        .expect("curl")
}

fn download(url: &str) -> Vec<u8> {
    let out = curl(&["-f", url]);
    assert!(
        out.status.success(),
        "GET {url}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

/// Upload the test image; returns the URL and the uploaded bytes.
fn upload(svc: &dyn Service, mut cfg: Value) -> (String, Vec<u8>) {
    let data = test_png();
    let req = FileRequest::new(&data, "waylandshot-live-test.png");
    let res = svc
        .upload_file(&mut cfg, &UploadContext::default(), &req)
        .unwrap_or_else(|e| panic!("{} upload failed: {e:#}", svc.name()));
    let url = res.best_url().to_string();
    assert!(
        url.starts_with("https://"),
        "{}: bad URL {url:?}",
        svc.name()
    );
    eprintln!("{}: {url}", svc.name());
    (url, data)
}

/// Upload the test image and check that the returned URL serves the same bytes.
fn roundtrip(svc: &dyn Service, mut cfg: Value) -> String {
    let data = test_png();
    let req = FileRequest::new(&data, "waylandshot-live-test.png");
    let res = svc
        .upload_file(&mut cfg, &UploadContext::default(), &req)
        .unwrap_or_else(|e| panic!("{} upload failed: {e:#}", svc.name()));
    let url = res.best_url().to_string();
    assert!(
        url.starts_with("https://"),
        "{}: bad URL {url:?}",
        svc.name()
    );
    assert_eq!(
        download(&url),
        data,
        "{}: downloaded file differs",
        svc.name()
    );
    eprintln!("{}: {url}", svc.name());
    url
}

#[test]
#[ignore = "uploads to a public host"]
fn live_catbox() {
    roundtrip(service("catbox"), json!({}));
}

#[test]
#[ignore = "uploads to a public host"]
fn live_litterbox() {
    roundtrip(service("litterbox"), json!({ "time": "1h" }));
}

#[test]
#[ignore = "uploads to a public host"]
fn live_uguu() {
    let (url, _) = upload(service("uguu"), json!({}));
    assert!(url.contains("uguu.se/"), "{url}");
}

/// Gofile returns a download page, not the file itself.
#[test]
#[ignore = "uploads to a public host"]
fn live_gofile() {
    let (url, _) = upload(service("gofile"), json!({}));
    assert!(url.starts_with("https://gofile.io/d/"), "{url}");
}

#[test]
#[ignore = "uploads text to a public paste site"]
fn live_dpaste() {
    let text = format!("WaylandShot live test {}", rand::random::<u64>());
    let res = service("dpaste")
        .upload_text(
            &mut json!({ "raw_url": true, "expires": "3600" }),
            &UploadContext::default(),
            &text,
            "test.txt",
        )
        .expect("dpaste");
    let url = res.best_url().to_string();
    eprintln!("dpaste: {url}");
    assert_eq!(String::from_utf8(download(&url)).unwrap().trim(), text);
}

fn check_redirect(short: &str, target: &str) {
    let out = curl(&["-o", "/dev/null", "-w", "%{redirect_url}", short]);
    assert_eq!(String::from_utf8_lossy(&out.stdout), target, "{short}");
}

#[test]
#[ignore = "contacts a public URL shortener"]
fn live_vgd() {
    let target = "https://github.com/vanlueckn/WaylandShot";
    let res = service("vgd")
        .shorten_url(&mut json!({}), &UploadContext::default(), target)
        .expect("v.gd");
    let short = res.best_url().to_string();
    assert!(short.starts_with("https://v.gd/"), "{short}");
    check_redirect(&short, target);
}

#[test]
#[ignore = "contacts a public URL shortener"]
fn live_tinyurl() {
    let target = "https://github.com/vanlueckn/WaylandShot";
    let res = service("tinyurl")
        .shorten_url(&mut json!({}), &UploadContext::default(), target)
        .expect("TinyURL");
    let short = res.best_url().to_string();
    assert!(short.starts_with("https://tinyurl.com/"), "{short}");
    check_redirect(&short, target);
}

#[test]
#[ignore = "contacts a public URL shortener"]
fn live_isgd() {
    let target = "https://github.com/vanlueckn/WaylandShot";
    let res = service("isgd")
        .shorten_url(&mut json!({}), &UploadContext::default(), target)
        .expect("is.gd");
    let short = res.best_url().to_string();
    assert!(short.starts_with("https://is.gd/"), "{short}");
    check_redirect(&short, target);
}

/// A ShareX custom uploader (`.sxcu`) as shipped by catbox, run through the custom engine.
#[test]
#[ignore = "uploads to a public host"]
fn live_sxcu_catbox() {
    let sxcu = r#"{
      "Version": "15.0.0",
      "Name": "catbox.moe (sxcu)",
      "DestinationType": "ImageUploader, FileUploader",
      "RequestMethod": "POST",
      "RequestURL": "https://catbox.moe/user/api.php",
      "Body": "MultipartFormData",
      "Arguments": { "reqtype": "fileupload" },
      "FileFormName": "fileToUpload",
      "URL": "{response}"
    }"#;
    let item = custom::CustomUploaderItem::from_json(sxcu).unwrap();
    let svc = custom::CustomUploaderService::new(item);
    roundtrip(&svc, json!({}));
}

// ───────── Real protocol servers on localhost (e.g. `rclone serve s3|webdav|sftp|ftp`) ─────────
//
// WAYLANDSHOT_LOCAL_SERVERS=<root> with <root>/{s3/shots,dav,sftp,ftp} served on 127.0.0.1:
// S3 :39001 (wsaccess / wssecret123), WebDAV :39002, SFTP :39003, FTP :39004 (ws / wspass).

fn local_root() -> Option<std::path::PathBuf> {
    std::env::var_os("WAYLANDSHOT_LOCAL_SERVERS").map(Into::into)
}

/// Upload into `dir` (relative upload path) and check the bytes that arrived on disk.
fn local_roundtrip(id: &str, cfg: Value, stored_in: &std::path::Path) {
    let data = test_png();
    let name = format!("ws-{}.png", rand::random::<u32>());
    let req = FileRequest::new(&data, &name);
    let mut cfg = cfg;
    let res = service(id)
        .upload_file(&mut cfg, &UploadContext::default(), &req)
        .unwrap_or_else(|e| panic!("{id} upload failed: {e:#}"));
    eprintln!("{id}: {}", res.best_url());
    let on_disk = std::fs::read(stored_in.join("live").join(&name))
        .unwrap_or_else(|e| panic!("{id}: file not on the server: {e}"));
    assert_eq!(on_disk, data, "{id}: stored file differs");
}

#[test]
#[ignore = "needs local protocol servers"]
fn local_s3() {
    let Some(root) = local_root() else { return };
    local_roundtrip(
        "s3",
        json!({
            "access_key": "wsaccess", "secret_key": "wssecret123", "region": "us-east-1",
            "bucket": "shots", "endpoint": "http://127.0.0.1:39001", "path_style": true,
            "upload_path": "live",
        }),
        &root.join("s3/shots"),
    );
}

#[test]
#[ignore = "needs local protocol servers"]
fn local_webdav() {
    let Some(root) = local_root() else { return };
    local_roundtrip(
        "webdav",
        json!({
            "url": "http://127.0.0.1:39002/", "user": "ws", "password": "wspass",
            "create_dirs": true, "upload_path": "live",
        }),
        &root.join("dav"),
    );
}

#[test]
#[ignore = "needs local protocol servers"]
fn local_sftp() {
    let Some(root) = local_root() else { return };
    local_roundtrip(
        "ftp",
        json!({
            "protocol": "sftp", "host": "127.0.0.1", "port": 39003, "user": "ws",
            "password": "wspass", "create_dirs": true, "upload_path": "live",
        }),
        &root.join("sftp"),
    );
}

#[test]
#[ignore = "needs local protocol servers"]
fn local_ftp() {
    let Some(root) = local_root() else { return };
    local_roundtrip(
        "ftp",
        json!({
            "protocol": "ftp", "host": "127.0.0.1", "port": 39004, "user": "ws",
            "password": "wspass", "passive": true, "create_dirs": true, "upload_path": "live",
        }),
        &root.join("ftp"),
    );
}

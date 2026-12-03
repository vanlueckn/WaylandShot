//! The task pipeline (ShareX `WorkerTask`): after-capture tasks → upload → after-upload tasks,
//! with progress shown in the main window task list, history and notifications.
//!
//! Everything here runs on the GTK main thread as `async` code; blocking work (encoding,
//! uploading, external actions) is moved to worker threads with `gio::spawn_blocking`.

use crate::app::{App, app};
use crate::capture::WindowInfo;
use crate::config::{Config, ImageFormat, TaskSettings, UploadersConfig};
use crate::history::HistoryItem;
use crate::namepattern::{self, NameContext};
use crate::notify::{self, ClickAction};
use crate::upload::{self, Category, FileRequest, UploadContext, UploadResult};
use anyhow::{Result, anyhow, bail};
use gtk::gio;
use image::RgbaImage;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    Preparing,
    Working,
    Uploading,
    Completed,
    Failed,
    Stopped,
}

impl TaskStatus {
    pub fn label(self) -> &'static str {
        match self {
            TaskStatus::Preparing => "Preparing",
            TaskStatus::Working => "Working",
            TaskStatus::Uploading => "Uploading",
            TaskStatus::Completed => "Done",
            TaskStatus::Failed => "Error",
            TaskStatus::Stopped => "Stopped",
        }
    }
}

pub struct TaskInfo {
    pub id: u64,
    pub kind: Category,
    pub status: TaskStatus,
    pub name: String,
    pub file_path: Option<PathBuf>,
    pub thumbnail: Option<RgbaImage>,
    pub progress: f64,
    pub result: UploadResult,
    pub host: String,
    pub error: String,
    pub started: jiff::ZonedDateTime,
    pub upload_ctx: UploadContext,
    pub window: Option<WindowInfo>,
}

pub type TaskRef = Rc<RefCell<TaskInfo>>;

fn new_task(kind: Category, name: &str) -> TaskRef {
    let a = app();
    let t = Rc::new(RefCell::new(TaskInfo {
        id: a.next_task_id(),
        kind,
        status: TaskStatus::Preparing,
        name: name.to_string(),
        file_path: None,
        thumbnail: None,
        progress: 0.0,
        result: UploadResult::default(),
        host: String::new(),
        error: String::new(),
        started: jiff::ZonedDateTime::now(),
        upload_ctx: UploadContext::default(),
        window: None,
    }));
    a.add_task(t.clone());
    t
}

fn update(t: &TaskRef, f: impl FnOnce(&mut TaskInfo)) {
    f(&mut t.borrow_mut());
    app().task_changed(t);
}

/// Run a blocking closure on a worker thread.
pub async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    gio::spawn_blocking(f)
        .await
        .unwrap_or_else(|e| std::panic::resume_unwind(e))
}

// ---------------------------------------------------------------------------------------------
// File naming
// ---------------------------------------------------------------------------------------------

pub fn screenshots_folder(cfg: &Config, settings: &TaskSettings) -> PathBuf {
    let root = if settings.screenshots_folder.trim().is_empty() {
        cfg.app.screenshots_folder.clone()
    } else {
        settings.screenshots_folder.clone()
    };
    let root = expand_home(&root);
    let sub = namepattern::parse(&cfg.app.sub_folder_pattern, &NameContext::default());
    if sub.trim().is_empty() {
        root
    } else {
        root.join(sub)
    }
}

pub fn expand_home(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/") {
        dirs::home_dir().unwrap_or_default().join(rest)
    } else if p.is_empty() {
        crate::config::default_screenshots_dir()
    } else {
        PathBuf::from(p)
    }
}

fn file_name_for(settings: &TaskSettings, ctx: &NameContext, ext: &str) -> String {
    let pattern = if ctx.window_title.is_empty() {
        &settings.upload.name_pattern
    } else {
        &settings.upload.name_pattern_window
    };
    let mut name = namepattern::parse(pattern, ctx);
    if settings.upload.replace_problematic_characters || name.contains('/') {
        name = namepattern::sanitize_file_name(&name);
    }
    if name.is_empty() {
        name = namepattern::parse("%ra{10}", ctx);
    }
    // Always within the byte limit (sanitizing may be off), before the extension.
    let name = namepattern::truncate_bytes(&name, namepattern::MAX_NAME_BYTES);
    format!("{name}.{ext}")
}

/// `name.ext` for `n <= 1`, otherwise `name (n).ext`.
fn numbered_name(file_name: &str, n: u32) -> String {
    if n <= 1 {
        return file_name.to_string();
    }
    let p = Path::new(file_name);
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = p
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy()))
        .unwrap_or_default();
    format!("{stem} ({n}){ext}")
}

/// `dir/name.ext`, adding ` (2)`, ` (3)` … when the file exists. Only a hint: prefer
/// [`create_unique`] when the file is written by us, which claims the name atomically.
pub fn unique_path(dir: &Path, file_name: &str) -> PathBuf {
    (1..)
        .map(|n| dir.join(numbered_name(file_name, n)))
        .find(|p| !p.exists())
        .unwrap()
}

/// Atomically create a new file `dir/name.ext` (or `name (2).ext`, … when taken), so two
/// captures in the same second never overwrite each other. Never follows a symlink.
pub fn create_unique(dir: &Path, file_name: &str) -> std::io::Result<(PathBuf, std::fs::File)> {
    for n in 1..=10_000 {
        let p = dir.join(numbered_name(file_name, n));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&p)
        {
            Ok(f) => return Ok((p, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        format!("no free file name for {file_name} in {}", dir.display()),
    ))
}

/// Create `dir` (if needed) and write `data` to a new unique file in it.
fn write_unique(dir: &Path, file_name: &str, data: &[u8]) -> Result<PathBuf> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    let (p, mut f) = create_unique(dir, file_name)?;
    if let Err(e) = f.write_all(data) {
        drop(f);
        let _ = std::fs::remove_file(&p);
        return Err(anyhow::Error::new(e).context(format!("writing {}", p.display())));
    }
    Ok(p)
}

/// A private directory for temporary files: `$XDG_RUNTIME_DIR/waylandshot`, or a per-user
/// directory in the temp dir. Created with mode 0700; an existing one must be a real
/// directory (not a symlink) owned by the current user.
pub fn private_temp_dir() -> Result<PathBuf> {
    let dir = match std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_dir())
    {
        Some(run) => run.join("waylandshot"),
        // SAFETY: getuid never fails.
        None => std::env::temp_dir().join(format!("waylandshot-{}", unsafe { libc::getuid() })),
    };
    ensure_private_dir(&dir)?;
    Ok(dir)
}

fn ensure_private_dir(dir: &Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(anyhow::Error::new(e).context(format!("creating {}", dir.display()))),
    }
    let m = std::fs::symlink_metadata(dir)?;
    if !m.file_type().is_dir() {
        bail!("{} is not a directory", dir.display());
    }
    // SAFETY: getuid never fails.
    if m.uid() != unsafe { libc::getuid() } {
        bail!("{} is owned by another user", dir.display());
    }
    if m.mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Encode an image according to the task settings (with the size-limit fallback format).
fn encode_image(img: &RgbaImage, settings: &TaskSettings) -> Result<(Vec<u8>, ImageFormat)> {
    let s = &settings.image;
    let data = crate::imgutil::encode(img, s.format, s.jpeg_quality)?;
    if s.image_size_limit_kb > 0
        && data.len() as u64 > s.image_size_limit_kb as u64 * 1024
        && s.format2 != s.format
    {
        let data2 = crate::imgutil::encode(img, s.format2, s.jpeg_quality)?;
        return Ok((data2, s.format2));
    }
    Ok((data, s.format))
}

// ---------------------------------------------------------------------------------------------
// Image pipeline
// ---------------------------------------------------------------------------------------------

/// Process a captured image with the given task settings.
pub async fn process_image(
    mut img: RgbaImage,
    mut settings: TaskSettings,
    window: Option<WindowInfo>,
) {
    let a = app();
    let mut ctx = NameContext {
        width: img.width(),
        height: img.height(),
        ..Default::default()
    };
    if let Some(w) = &window {
        ctx.window_title = w.title.clone();
        ctx.process_name = w.class.clone();
    }
    let task = new_task(Category::Image, "Screenshot");
    update(&task, |t| {
        t.thumbnail = Some(crate::imgutil::thumbnail(&img, 256, 256));
        t.window = window.clone();
    });
    if settings.capture.play_sound {
        notify::play_capture_sound();
    }

    let ac = &mut settings.after_capture;
    if ac.show_quick_task_menu {
        match crate::ui::dialogs::quick_task_menu(&a).await {
            Some(tasks) => *ac = tasks,
            None => return cancel(&task),
        }
    }
    if settings.after_capture.show_after_capture_window {
        match crate::ui::dialogs::after_capture_window(&a, &img, settings.clone()).await {
            Some(s) => settings = s,
            None => return cancel(&task),
        }
    }
    let ac = settings.after_capture.clone();

    if ac.add_image_effects {
        let preset = settings.image.effects.clone();
        img = blocking(move || crate::tools::effects::apply(&img, &preset)).await;
    }
    if ac.annotate_image {
        let (tx, rx) = async_channel::bounded(1);
        crate::editor::open(&a.gtk, img.clone(), None, move |outcome| {
            let _ = tx.try_send(outcome);
        });
        match rx.recv().await {
            Ok(crate::editor::EditorOutcome::Continue(edited)) => img = edited,
            Ok(crate::editor::EditorOutcome::Upload(edited)) => {
                img = edited;
                settings.after_capture.upload_image_to_host = true;
            }
            _ => return cancel(&task),
        }
        update(&task, |t| {
            t.thumbnail = Some(crate::imgutil::thumbnail(&img, 256, 256))
        });
    }
    ctx.width = img.width();
    ctx.height = img.height();
    let ac = settings.after_capture.clone();

    if ac.copy_image_to_clipboard {
        crate::clipboard::set_image(&img);
    }
    if ac.pin_to_screen {
        crate::tools::pin::pin_image(&a.gtk, img.clone());
    }
    if ac.print_image {
        crate::ui::dialogs::print_image(&a, &img);
    }

    // Encode once; used for saving and uploading.
    let enc_img = img.clone();
    let enc_settings = settings.clone();
    let (data, format) = match blocking(move || encode_image(&enc_img, &enc_settings)).await {
        Ok(v) => v,
        Err(e) => return fail(&task, &settings, e),
    };
    let file_name = file_name_for(&settings, &ctx, format.extension());
    update(&task, |t| {
        t.name = file_name.clone();
        t.status = TaskStatus::Working;
    });

    let needs_file = ac.save_image_to_file
        || ac.copy_file_to_clipboard
        || ac.copy_file_path_to_clipboard
        || ac.show_in_file_manager
        || ac.perform_actions;
    let mut file_path: Option<PathBuf> = None;
    if needs_file {
        let dir = screenshots_folder(&a.config.borrow(), &settings);
        let d = data.clone();
        let name = file_name.clone();
        // The name is claimed on the worker when the file is created (no exists() race).
        match blocking(move || write_unique(&dir, &name, &d)).await {
            Ok(path) => file_path = Some(path),
            Err(e) => return fail(&task, &settings, e.context("saving screenshot")),
        }
    }
    if ac.save_image_to_file_with_dialog
        && let Some(p) = crate::ui::dialogs::save_file_dialog(&a, &file_name).await
    {
        let d = data.clone();
        let p2 = p.clone();
        match blocking(move || std::fs::write(&p2, &d)).await {
            Ok(()) => file_path = Some(p),
            Err(e) => notify::error("Save failed", &e.to_string()),
        }
    }
    if ac.save_thumbnail_to_file {
        let dir = screenshots_folder(&a.config.borrow(), &settings);
        let s = settings.image.clone();
        let base = Path::new(&file_name)
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let thumb_name = format!("{base}{}.{}", s.thumbnail_name_suffix, format.extension());
        let img2 = img.clone();
        let settings2 = settings.clone();
        let _ = blocking(move || -> Result<()> {
            let t = crate::imgutil::thumbnail(&img2, s.thumbnail_width, s.thumbnail_height);
            let (d, _) = encode_image(&t, &settings2)?;
            write_unique(&dir, &thumb_name, &d)?;
            Ok(())
        })
        .await;
    }
    update(&task, |t| t.file_path = file_path.clone());

    let mut data = data;
    // Name and type of the uploaded file; an action with an output extension changes both.
    let mut upload_name = file_name.clone();
    let mut mime = format.mime().to_string();
    if ac.perform_actions
        && let Some(p) = &file_path
    {
        let actions = settings.actions.clone();
        let p2 = p.clone();
        match blocking(move || run_actions(&actions, &p2)).await {
            Ok(Some(new_path)) => {
                if let Ok(d) = std::fs::read(&new_path) {
                    data = d;
                    if let Some(n) = new_path.file_name() {
                        upload_name = n.to_string_lossy().into_owned();
                    }
                    mime = mime_guess::from_path(&new_path)
                        .first_or_octet_stream()
                        .essence_str()
                        .to_string();
                }
                file_path = Some(new_path);
            }
            Ok(None) => {
                if let Ok(d) = std::fs::read(p) {
                    data = d;
                }
            }
            Err(e) => notify::error("Action failed", &e.to_string()),
        }
        update(&task, |t| {
            t.file_path = file_path.clone();
            t.name = upload_name.clone();
        });
    }
    if let Some(p) = &file_path {
        if ac.copy_file_to_clipboard {
            crate::clipboard::set_file(p);
        } else if ac.copy_file_path_to_clipboard {
            crate::clipboard::set_text(&p.to_string_lossy());
        }
        if ac.show_in_file_manager {
            notify::show_in_folder(p);
        }
    }
    if ac.scan_qr_code {
        let img2 = img.clone();
        let codes = blocking(move || crate::tools::qr::decode(&img2)).await;
        if codes.is_empty() {
            notify::show("QR code", "No QR code found", None, ClickAction::None);
        } else {
            crate::tools::qr::open_qr_window(&a.gtk, Some(codes.join("\n")));
        }
    }
    if ac.do_ocr {
        crate::tools::ocr::open_ocr_window(
            &a.gtk,
            img.clone(),
            settings.capture.ocr_language.clone(),
        );
    }

    if ac.upload_image_to_host {
        // An action may have turned the image into something else (e.g. a PDF).
        let category = if mime.starts_with("image/") {
            Category::Image
        } else {
            Category::File
        };
        if ac.show_before_upload_window {
            let (dest, eff_cat) = destination(&settings, category);
            let (host, will_fail) = {
                let cfg = a.config.borrow();
                let sec = secondaries_for(&cfg, eff_cat);
                (
                    host_name(&dest, &cfg.uploaders),
                    upload_bound_to_fail(&dest, &cfg.uploaders, &sec),
                )
            };
            if !crate::ui::dialogs::before_upload(&a, &upload_name, &host, will_fail, Some(&img))
                .await
            {
                return finish_local(&task, &settings, file_path);
            }
        }
        let result = upload_with_task(
            &task,
            &settings,
            category,
            Payload::File {
                data,
                name: upload_name,
                mime,
            },
        )
        .await;
        match result {
            Ok(result) => {
                after_upload(&task, &settings, result, file_path.clone()).await;
                if ac.delete_file
                    && let Some(p) = &file_path
                {
                    let _ = std::fs::remove_file(p);
                }
            }
            Err(e) => fail(&task, &settings, e),
        }
    } else {
        finish_local(&task, &settings, file_path);
    }
}

/// Run the enabled external actions. Returns the new file if an action produced an output.
fn run_actions(actions: &[crate::config::ExternalAction], input: &Path) -> Result<Option<PathBuf>> {
    let mut current = input.to_path_buf();
    let mut changed = false;
    for a in actions
        .iter()
        .filter(|a| a.enabled && !a.command.is_empty())
    {
        let output = if a.output_extension.is_empty() {
            None
        } else {
            Some(current.with_extension(a.output_extension.trim_start_matches('.')))
        };
        let args = shell_words::split(&a.args).unwrap_or_default();
        let args: Vec<String> = args
            .iter()
            .map(|s| {
                s.replace("$input", &current.to_string_lossy()).replace(
                    "$output",
                    &output
                        .as_ref()
                        .map(|o| o.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                )
            })
            .collect();
        let st = std::process::Command::new(&a.command)
            .args(&args)
            .status()
            .map_err(|e| anyhow!("{}: {e}", a.command))?;
        if !st.success() {
            bail!("{} exited with {st}", a.name);
        }
        if let Some(o) = output.filter(|o| o.exists()) {
            if a.delete_input && o != current {
                let _ = std::fs::remove_file(&current);
            }
            current = o;
            changed = true;
        }
    }
    Ok(changed.then_some(current))
}

fn cancel(task: &TaskRef) {
    update(task, |t| t.status = TaskStatus::Stopped);
}

fn fail(task: &TaskRef, settings: &TaskSettings, e: anyhow::Error) {
    let msg = format!("{e:#}");
    update(task, |t| {
        t.status = TaskStatus::Failed;
        t.error = msg.clone();
    });
    if settings.show_notification {
        notify::error("Task failed", &msg);
    } else {
        log::error!("Task failed: {msg}");
    }
}

/// Task finished without upload.
fn finish_local(task: &TaskRef, settings: &TaskSettings, file_path: Option<PathBuf>) {
    update(task, |t| {
        t.status = TaskStatus::Completed;
        t.progress = 1.0;
    });
    let t = task.borrow();
    if let Some(p) = &file_path {
        add_history(&t, p, &UploadResult::default());
        if settings.show_notification {
            notify::show(
                "Screenshot saved",
                &p.to_string_lossy(),
                Some(p),
                ClickAction::OpenFile(p.clone()),
            );
        }
    } else if settings.show_notification && settings.after_capture.copy_image_to_clipboard {
        notify::show(
            "Screenshot copied",
            "The image was copied to the clipboard",
            None,
            ClickAction::None,
        );
    }
}

fn add_history(t: &TaskInfo, path: &Path, r: &UploadResult) {
    if !app().config.borrow().app.history_save {
        return;
    }
    let item = HistoryItem {
        id: uuid::Uuid::new_v4().to_string(),
        date: crate::history::format_date(&t.started),
        kind: match t.kind {
            Category::Image => "Image",
            Category::Text => "Text",
            Category::UrlShortener | Category::UrlSharing => "URL",
            Category::File => "File",
        }
        .into(),
        file_name: if path.as_os_str().is_empty() {
            t.name.clone()
        } else {
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        },
        file_path: path.to_string_lossy().into_owned(),
        host: t.host.clone(),
        url: r.url.clone(),
        thumbnail_url: r.thumbnail_url.clone(),
        deletion_url: r.deletion_url.clone(),
        shortened_url: r.shortened_url.clone(),
        window_title: t
            .window
            .as_ref()
            .map(|w| w.title.clone())
            .unwrap_or_default(),
        process_name: t
            .window
            .as_ref()
            .map(|w| w.class.clone())
            .unwrap_or_default(),
    };
    crate::history::append(&item);
    app().history_changed();
}

// ---------------------------------------------------------------------------------------------
// Uploading
// ---------------------------------------------------------------------------------------------

pub enum Payload {
    File {
        data: Vec<u8>,
        name: String,
        mime: String,
    },
    Text {
        text: String,
        name: String,
    },
    Url(String),
}

/// Resolve the destination id for a category ("file" redirects image/text to the file uploader).
fn destination(settings: &TaskSettings, category: Category) -> (String, Category) {
    let d = &settings.destinations;
    match category {
        Category::Image if d.image == "file" => (d.file.clone(), Category::File),
        Category::Image => (d.image.clone(), Category::Image),
        Category::Text if d.text == "file" => (d.file.clone(), Category::File),
        Category::Text => (d.text.clone(), Category::Text),
        Category::File => (d.file.clone(), Category::File),
        Category::UrlShortener => (d.url_shortener.clone(), Category::UrlShortener),
        Category::UrlSharing => (d.url_sharing.clone(), Category::UrlSharing),
    }
}

/// Secondary destinations configured for `category` (empty entries dropped), or none when
/// secondary uploaders are turned off.
fn secondaries_for(cfg: &crate::config::Config, category: Category) -> Vec<String> {
    if !cfg.app.use_secondary_uploaders {
        return Vec::new();
    }
    let list = match category {
        Category::Image => &cfg.app.secondary_image_uploaders,
        Category::Text => &cfg.app.secondary_text_uploaders,
        Category::File => &cfg.app.secondary_file_uploaders,
        _ => return Vec::new(),
    };
    list.iter()
        .filter(|s| !s.trim().is_empty())
        .cloned()
        .collect()
}

/// An upload to `dest` is bound to fail: the host is missing its settings and no secondary
/// destination can take over. Unknown destinations are not reported here; the upload says
/// so itself.
fn upload_bound_to_fail(dest: &str, uploaders: &UploadersConfig, secondaries: &[String]) -> bool {
    let configured = upload::resolve(dest, uploaders).is_none_or(|r| {
        let s = r.service();
        s.is_configured(&uploaders.service(s.id()))
    });
    // A secondary that is the destination itself is dropped later (dedup), so it cannot help.
    !configured && secondaries.iter().all(|s| s == dest)
}

/// Display name of the host that `settings` upload `category` to, e.g. "Catbox".
pub fn host_label(settings: &TaskSettings, category: Category) -> String {
    let (dest, _) = destination(settings, category);
    host_name(&dest, &app().config.borrow().uploaders)
}

fn host_name(id: &str, cfg: &UploadersConfig) -> String {
    upload::resolve(id, cfg)
        .map(|r| r.service().name().to_string())
        .unwrap_or_else(|| id.to_string())
}

/// Upload on a worker thread, with progress, retries and secondary destinations.
async fn upload_with_task(
    task: &TaskRef,
    settings: &TaskSettings,
    category: Category,
    payload: Payload,
) -> Result<UploadResult> {
    let a = app();
    let (dest, eff_cat) = destination(settings, category);
    let (uploaders, retries, secondaries) = {
        let cfg = a.config.borrow();
        let sec = secondaries_for(&cfg, eff_cat);
        (cfg.uploaders.clone(), cfg.app.retry_upload_count, sec)
    };
    let host = host_name(&dest, &uploaders);
    // Fail with a pointer to the fix instead of the service's own low-level error (and
    // without retrying) when the destination is missing its settings and nothing else can
    // take over.
    if upload_bound_to_fail(&dest, &uploaders, &secondaries) {
        bail!("{host} is not set up yet. Set it up in Destinations, or pick another host.");
    }
    // Progress reporting from the worker thread, throttled to changes of at least 1% or
    // 100 ms so the main loop is not flooded.
    let (ptx, prx) = async_channel::unbounded::<f64>();
    let last = std::sync::Mutex::new((-1.0f64, std::time::Instant::now()));
    let ctx = upload::prompt::with_dialogs(UploadContext {
        progress: Some(Arc::new(move |done, total| {
            let p = if total == 0 {
                0.0
            } else {
                done as f64 / total as f64
            };
            let mut l = last.lock().unwrap();
            if p != l.0
                && ((p - l.0).abs() >= 0.01
                    || p >= 1.0
                    || l.1.elapsed() >= std::time::Duration::from_millis(100))
            {
                *l = (p, std::time::Instant::now());
                let _ = ptx.try_send(p);
            }
        })),
        ..task.borrow().upload_ctx.clone()
    });
    update(task, |t| {
        t.status = TaskStatus::Uploading;
        t.host = host;
        t.upload_ctx = ctx.clone();
    });
    {
        let task = task.clone();
        let prx = prx.clone();
        glib_spawn(async move {
            while let Ok(p) = prx.recv().await {
                // Late updates must not move a finished task's progress backwards.
                if task.borrow().status == TaskStatus::Uploading {
                    update(&task, |t| t.progress = p);
                }
            }
        });
    }
    let mut destinations = vec![dest];
    destinations.extend(secondaries);
    destinations.dedup();

    let (result, changes) = blocking(move || {
        let before = uploaders.clone();
        let mut uploaders = uploaders;
        let mut last_err = anyhow!("no destination");
        let result = 'outer: {
            for dest in &destinations {
                for attempt in 0..=retries {
                    if ctx.cancelled.load(Ordering::Relaxed) {
                        break 'outer Err(anyhow!("Upload stopped"));
                    }
                    match upload_once(&mut uploaders, dest, eff_cat, &payload, &ctx) {
                        Ok(r) => break 'outer Ok((r, dest.clone())),
                        Err(e) => {
                            log::warn!("Upload to {dest} failed (attempt {}): {e:#}", attempt + 1);
                            last_err = e;
                        }
                    }
                }
            }
            Err(last_err)
        };
        (result, uploaders.changes_since(&before))
    })
    .await;
    // End the progress forwarder and drop the progress sender kept in the task's context
    // (otherwise task → context → sender keeps the forwarder, and with it the task, alive).
    prx.close();
    task.borrow_mut().upload_ctx.progress = None;
    a.merge_uploader_settings(changes);
    let (mut r, used) = result?;
    if !r.url.is_empty()
        && settings.upload.url_regex_replace
        && !settings.upload.url_regex_pattern.is_empty()
        && let Ok(re) = regex::Regex::new(&settings.upload.url_regex_pattern)
    {
        r.url = re
            .replace_all(&r.url, settings.upload.url_regex_replacement.as_str())
            .into_owned();
    }
    let host = host_name(&used, &a.config.borrow().uploaders);
    update(task, |t| t.host = host);
    Ok(r)
}

fn upload_once(
    cfg: &mut UploadersConfig,
    dest: &str,
    category: Category,
    payload: &Payload,
    ctx: &UploadContext,
) -> Result<UploadResult> {
    upload::with_service(dest, cfg, |service, settings| match (payload, category) {
        (Payload::Text { text, name }, Category::Text) => {
            service.upload_text(settings, ctx, text, name)
        }
        (Payload::Text { text, name }, _) => service.upload_file(
            settings,
            ctx,
            &FileRequest {
                data: text.as_bytes(),
                file_name: name,
                mime: "text/plain".into(),
            },
        ),
        (Payload::File { data, name, mime }, _) => service.upload_file(
            settings,
            ctx,
            &FileRequest {
                data,
                file_name: name,
                mime: mime.clone(),
            },
        ),
        (Payload::Url(url), Category::UrlShortener) => service.shorten_url(settings, ctx, url),
        (Payload::Url(url), _) => service.share_url(settings, ctx, url).map(UploadResult::url),
    })
}

/// Shorten a URL with the configured shortener (blocking worker).
async fn shorten(settings: &TaskSettings, url: &str) -> Result<String> {
    let a = app();
    let (dest, _) = destination(settings, Category::UrlShortener);
    let uploaders = a.config.borrow().uploaders.clone();
    let url = url.to_string();
    let (r, changes) = blocking(move || {
        let mut u = uploaders.clone();
        let r = upload::with_service(&dest, &mut u, |s, cfg| {
            s.shorten_url(cfg, &UploadContext::default(), &url)
        });
        (r, u.changes_since(&uploaders))
    })
    .await;
    a.merge_uploader_settings(changes);
    Ok(r?.shortened_url)
}

/// Format the clipboard text (ShareX clipboard content format).
fn clipboard_text(settings: &TaskSettings, r: &UploadResult, file: Option<&Path>) -> String {
    let fmt = &settings.upload.clipboard_format;
    let result = r.best_url().to_string();
    if fmt.trim().is_empty() || fmt.trim() == "$result" {
        return result;
    }
    fmt.replace("$result", &result)
        .replace("$shorturl", &r.shortened_url)
        .replace("$thumbnailurl", &r.thumbnail_url)
        .replace("$deletionurl", &r.deletion_url)
        .replace("$url", &r.url)
        .replace(
            "$filename",
            &file
                .and_then(|f| f.file_name())
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default(),
        )
        .replace(
            "$filepath",
            &file
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default(),
        )
        .replace(
            "$folderpath",
            &file
                .and_then(|f| f.parent())
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default(),
        )
}

async fn after_upload(
    task: &TaskRef,
    settings: &TaskSettings,
    mut r: UploadResult,
    file: Option<PathBuf>,
) {
    let a = app();
    let au = &settings.after_upload;
    if au.use_url_shortener && !r.url.is_empty() && r.shortened_url.is_empty() {
        match shorten(settings, &r.url).await {
            Ok(s) => r.shortened_url = s,
            Err(e) => notify::error("URL shortener failed", &format!("{e:#}")),
        }
    }
    let url = r.best_url().to_string();
    if au.share_url && !url.is_empty() {
        let (dest, _) = destination(settings, Category::UrlSharing);
        let uploaders = a.config.borrow().uploaders.clone();
        let u2 = url.clone();
        let res = blocking(move || {
            let mut u = uploaders;
            upload::with_service(&dest, &mut u, |s, cfg| {
                s.share_url(cfg, &UploadContext::default(), &u2)
            })
        })
        .await;
        match res {
            Ok(open) if !open.is_empty() => notify::open_url(&open),
            Ok(_) => {}
            Err(e) => notify::error("Sharing failed", &format!("{e:#}")),
        }
    }
    if au.copy_url_to_clipboard && !url.is_empty() {
        crate::clipboard::set_text(&clipboard_text(settings, &r, file.as_deref()));
    }
    if au.open_url && !url.is_empty() {
        notify::open_url(&url);
    }
    if au.show_qr_code && !url.is_empty() {
        crate::tools::qr::open_qr_window(&a.gtk, Some(url.clone()));
    }
    update(task, |t| {
        t.status = TaskStatus::Completed;
        t.progress = 1.0;
        t.result = r.clone();
    });
    add_history(&task.borrow(), file.as_deref().unwrap_or(Path::new("")), &r);
    if au.show_after_upload_window {
        crate::ui::dialogs::after_upload_window(&a, &r, file.as_deref());
    }
    if settings.show_notification {
        let host = task.borrow().host.clone();
        let body = if url.is_empty() {
            format!("Uploaded to {host}")
        } else {
            url.clone()
        };
        let action = if settings.notification_click_opens_url && !url.is_empty() {
            ClickAction::OpenUrl(url.clone())
        } else {
            file.clone()
                .map(ClickAction::OpenFile)
                .unwrap_or(ClickAction::None)
        };
        notify::show(
            "Upload completed",
            &body,
            file.as_deref()
                .filter(|f| task.borrow().kind == Category::Image && f.exists()),
            action,
        );
    }
}

pub fn glib_spawn<F: std::future::Future<Output = ()> + 'static>(f: F) {
    gtk::glib::MainContext::default().spawn_local(f);
}

// ---------------------------------------------------------------------------------------------
// Other task kinds
// ---------------------------------------------------------------------------------------------

/// Upload a file from disk (ShareX "Upload file"); images go through the image destination.
pub async fn upload_file(path: PathBuf, settings: TaskSettings) {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let mime = mime_guess::from_path(&path).first_or_octet_stream();
    let category = match mime.type_().as_str() {
        "image" => Category::Image,
        "text" => Category::Text,
        _ => Category::File,
    };
    let task = new_task(category, &name);
    update(&task, |t| t.file_path = Some(path.clone()));
    let p = path.clone();
    let data = match blocking(move || std::fs::read(&p)).await {
        Ok(d) => d,
        Err(e) => return fail(&task, &settings, anyhow!("reading {}: {e}", path.display())),
    };
    if category == Category::Image
        && let Ok(img) = image::load_from_memory(&data)
    {
        update(&task, |t| {
            t.thumbnail = Some(crate::imgutil::thumbnail(&img.to_rgba8(), 256, 256))
        });
    }
    let upload_name = if settings.upload.file_upload_use_name_pattern {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_default();
        let ctx = NameContext {
            file_name: path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            ..Default::default()
        };
        file_name_for(&settings, &ctx, &ext)
    } else {
        name.clone()
    };
    let payload = if category == Category::Text && settings.destinations.text != "file" {
        Payload::Text {
            text: String::from_utf8_lossy(&data).into_owned(),
            name: upload_name,
        }
    } else {
        Payload::File {
            data,
            name: upload_name,
            mime: mime.essence_str().to_string(),
        }
    };
    match upload_with_task(&task, &settings, category, payload).await {
        Ok(r) => after_upload(&task, &settings, r, Some(path)).await,
        Err(e) => fail(&task, &settings, e),
    }
}

pub async fn upload_text(text: String, settings: TaskSettings) {
    let name = file_name_for(&settings, &NameContext::default(), "txt");
    let task = new_task(Category::Text, &name);
    match upload_with_task(
        &task,
        &settings,
        Category::Text,
        Payload::Text { text, name },
    )
    .await
    {
        Ok(r) => after_upload(&task, &settings, r, None).await,
        Err(e) => fail(&task, &settings, e),
    }
}

pub async fn shorten_url(url: String, settings: TaskSettings) {
    let task = new_task(Category::UrlShortener, &url);
    match upload_with_task(
        &task,
        &settings,
        Category::UrlShortener,
        Payload::Url(url.clone()),
    )
    .await
    {
        Ok(r) => {
            let mut s = settings.clone();
            s.after_upload.use_url_shortener = false;
            after_upload(&task, &s, r, None).await
        }
        Err(e) => fail(&task, &settings, e),
    }
}

/// Download a URL and upload the file (ShareX "Upload from URL").
pub async fn upload_from_url(url: String, settings: TaskSettings) {
    let u = url.clone();
    let res = blocking(move || -> Result<(Vec<u8>, String)> {
        let resp = upload::http::client().get(&u).send()?.error_for_status()?;
        let name = resp
            .url()
            .path_segments()
            .and_then(|mut s| s.next_back().map(str::to_string))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "download".into());
        Ok((resp.bytes()?.to_vec(), name))
    })
    .await;
    match res {
        Ok((data, name)) => {
            let name =
                namepattern::sanitize_file_name(&urlencoding::decode(&name).unwrap_or_default());
            // Private (0700) directory and an exclusively created file: no shared /tmp path
            // another user could pre-create or symlink.
            let path =
                match blocking(move || write_unique(&private_temp_dir()?, &name, &data)).await {
                    Ok(p) => p,
                    Err(e) => return notify::error("Download failed", &format!("{e:#}")),
                };
            upload_file(path.clone(), settings).await;
            let _ = std::fs::remove_file(&path);
        }
        Err(e) => notify::error("Download failed", &format!("{e:#}")),
    }
}

/// Upload whatever is on the clipboard.
pub async fn upload_clipboard(settings: TaskSettings) {
    match crate::clipboard::read().await {
        crate::clipboard::ClipContent::Image(img) => {
            let mut s = settings;
            s.after_capture.upload_image_to_host = true;
            s.after_capture.copy_image_to_clipboard = false;
            process_image(img, s, None).await;
        }
        crate::clipboard::ClipContent::Files(files) => {
            for f in files {
                if f.is_dir() {
                    upload_folder(f, settings.clone()).await;
                } else {
                    upload_file(f, settings.clone()).await;
                }
            }
        }
        crate::clipboard::ClipContent::Text(text) => {
            let t = text.trim();
            if settings.upload.clipboard_url_shorten
                && url::Url::parse(t).is_ok_and(|u| u.scheme().starts_with("http"))
            {
                shorten_url(t.to_string(), settings).await;
            } else if Path::new(t).is_file() {
                upload_file(PathBuf::from(t), settings).await;
            } else {
                upload_text(text, settings).await;
            }
        }
        crate::clipboard::ClipContent::Empty => notify::show(
            "Clipboard upload",
            "The clipboard is empty",
            None,
            ClickAction::None,
        ),
    }
}

/// Upload every file in a folder (non-recursive, like ShareX).
pub async fn upload_folder(dir: PathBuf, settings: TaskSettings) {
    let files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map(|r| {
            r.flatten()
                .map(|e| e.path())
                .filter(|p| p.is_file())
                .collect()
        })
        .unwrap_or_default();
    for f in files {
        upload_file(f, settings.clone()).await;
    }
}

/// Process a finished recording (save is implicit: it is already on disk).
pub async fn process_recording(path: PathBuf, settings: TaskSettings) {
    let a: Rc<App> = app();
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let task = new_task(Category::File, &name);
    update(&task, |t| {
        t.file_path = Some(path.clone());
        t.status = TaskStatus::Working;
    });
    {
        // Preview for the task card: first frame of the GIF / video.
        let p = path.clone();
        if let Ok(Some(thumb)) = blocking(move || anyhow::Ok(recording_thumbnail(&p))).await {
            update(&task, |t| t.thumbnail = Some(thumb));
        }
    }
    let ac = &settings.after_capture;
    if ac.copy_file_to_clipboard {
        crate::clipboard::set_file(&path);
    } else if ac.copy_file_path_to_clipboard {
        crate::clipboard::set_text(&path.to_string_lossy());
    }
    if ac.show_in_file_manager {
        notify::show_in_folder(&path);
    }
    if ac.upload_image_to_host {
        let p = path.clone();
        let data = match blocking(move || std::fs::read(p)).await {
            Ok(d) => d,
            Err(e) => return fail(&task, &settings, e.into()),
        };
        let mime = mime_guess::from_path(&path)
            .first_or_octet_stream()
            .essence_str()
            .to_string();
        let cat = if mime == "image/gif" {
            Category::Image
        } else {
            Category::File
        };
        match upload_with_task(&task, &settings, cat, Payload::File { data, name, mime }).await {
            Ok(r) => after_upload(&task, &settings, r, Some(path)).await,
            Err(e) => fail(&task, &settings, e),
        }
    } else {
        finish_local(&task, &settings, Some(path));
    }
    drop(a);
}

/// First frame of a recording, scaled for the task card.
fn recording_thumbnail(path: &Path) -> Option<RgbaImage> {
    let is_gif = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("gif"));
    let img = if is_gif {
        image::open(path).ok()?
    } else {
        let out = std::process::Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
            .arg(path)
            .args(["-frames:v", "1", "-f", "image2pipe", "-vcodec", "png", "-"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        image::load_from_memory(&out.stdout).ok()?
    };
    Some(crate::imgutil::thumbnail(&img.to_rgba8(), 256, 256))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "ws-task-test-{tag}-{}-{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn numbered_names() {
        assert_eq!(numbered_name("a.png", 1), "a.png");
        assert_eq!(numbered_name("a.png", 2), "a (2).png");
        assert_eq!(numbered_name("a.tar.gz", 3), "a.tar (3).gz");
        assert_eq!(numbered_name("noext", 2), "noext (2)");
    }

    #[test]
    fn create_unique_claims_new_names() {
        let d = temp_dir("unique");
        let (p1, _) = create_unique(&d, "shot.png").unwrap();
        let (p2, _) = create_unique(&d, "shot.png").unwrap();
        let p3 = write_unique(&d, "shot.png", b"data").unwrap();
        assert_eq!(p1, d.join("shot.png"));
        assert_eq!(p2, d.join("shot (2).png"));
        assert_eq!(p3, d.join("shot (3).png"));
        assert_eq!(std::fs::read(&p3).unwrap(), b"data");
        assert_eq!(unique_path(&d, "shot.png"), d.join("shot (4).png"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn create_unique_does_not_follow_symlinks() {
        let d = temp_dir("symlink");
        let target = d.join("target");
        std::os::unix::fs::symlink(&target, d.join("x.png")).unwrap();
        let (p, _) = create_unique(&d, "x.png").unwrap();
        assert_eq!(p, d.join("x (2).png"));
        assert!(!target.exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn private_dir_is_0700_and_symlinks_are_rejected() {
        use std::os::unix::fs::PermissionsExt;
        let d = temp_dir("private");
        let p = d.join("priv");
        ensure_private_dir(&p).unwrap();
        let mode = std::fs::metadata(&p).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        // Loose permissions on an existing directory are tightened.
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        ensure_private_dir(&p).unwrap();
        let mode = std::fs::metadata(&p).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        let link = d.join("link");
        std::os::unix::fs::symlink(&p, &link).unwrap();
        assert!(ensure_private_dir(&link).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn file_names_are_truncated_by_bytes() {
        let mut s = TaskSettings::default();
        s.upload.name_pattern = "日本語".repeat(100);
        for sanitize in [true, false] {
            s.upload.replace_problematic_characters = sanitize;
            let n = file_name_for(&s, &NameContext::default(), "png");
            assert!(n.ends_with(".png"), "{n}");
            assert!(n.len() <= namepattern::MAX_NAME_BYTES + ".png".len(), "{n}");
            assert!(n.len() > 150, "{n}");
        }
    }
}

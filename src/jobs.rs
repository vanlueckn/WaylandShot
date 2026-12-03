//! Job dispatch: what each workflow / hotkey / tray entry / CLI command does.

use crate::app::app;
use crate::capture::{self, Compositor, Rect, Screenshot, WindowInfo};
use crate::config::{Job, TaskSettings};
use crate::notify::{self, ClickAction};
use crate::overlay::{self, Mode, Selection};
use crate::task::{self, blocking, glib_spawn};
use crate::ui::dialogs;
use crate::upload::Category;
use gtk::glib;
use gtk::prelude::*;
use image::RgbaImage;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

async fn delay(settings: &TaskSettings) {
    let secs = settings.capture.delay_secs;
    if secs > 0.0 {
        glib::timeout_future(Duration::from_millis((secs * 1000.0) as u64)).await;
    }
}

fn report(title: &str, e: anyhow::Error) {
    notify::error(title, &format!("{e:#}"));
}

/// Capture the full screen and window list on a worker thread.
async fn freeze(cursor: bool) -> anyhow::Result<(Screenshot, Vec<WindowInfo>)> {
    let mons = capture::gdk_outputs();
    blocking(move || {
        let shot = capture::capture_full(cursor, &mons)?;
        let windows = Compositor::detect().windows();
        Ok((shot, windows))
    })
    .await
}

/// Show the selector and wait for the result.
async fn select(
    shot: Option<Rc<Screenshot>>,
    windows: Vec<WindowInfo>,
    opts: overlay::Options,
) -> Selection {
    let (tx, rx) = async_channel::bounded(1);
    overlay::select(&app().gtk, shot, windows, opts, move |sel| {
        let _ = tx.try_send(sel);
    });
    rx.recv().await.unwrap_or(Selection::Cancelled)
}

/// Region selection on a frozen screen; returns the cropped image, the rect and the window.
pub async fn region_capture(
    settings: &TaskSettings,
    mode: Mode,
    hint: &str,
) -> Option<(RgbaImage, Rect, Option<WindowInfo>)> {
    let cursor = settings.capture.show_cursor;
    let mut opts = overlay::Options::from_settings(mode, &settings.capture);
    opts.hint = hint.to_string();
    let transparent = mode == Mode::RegionLight && !settings.capture.freeze_screen;
    if transparent {
        let windows = blocking(|| Compositor::detect().windows()).await;
        let Selection::Region { rect, window } = select(None, windows, opts).await else {
            return None;
        };
        let mons = capture::gdk_outputs();
        return match blocking(move || capture::capture_rect(rect, cursor, &mons)).await {
            Ok(s) => Some((s.image, rect, window)),
            Err(e) => {
                report("Capture failed", e);
                None
            }
        };
    }
    let (shot, windows) = match freeze(cursor).await {
        Ok(v) => v,
        Err(e) => {
            report("Capture failed", e);
            return None;
        }
    };
    let shot = Rc::new(shot);
    match select(Some(shot.clone()), windows, opts).await {
        Selection::Region { rect, window } => shot.crop(&rect).map(|img| (img, rect, window)),
        _ => None,
    }
}

/// For the tool host: select a region and return the image.
pub async fn select_region_image() -> Option<RgbaImage> {
    let settings = app().config.borrow().app.default_task.clone();
    region_capture(&settings, Mode::Region, "")
        .await
        .map(|(img, _, _)| img)
}

/// Screen colour picker: frozen screen + magnifier; returns the picked colour.
pub async fn pick_screen_color() -> Option<[u8; 4]> {
    let settings = app().config.borrow().app.default_task.clone();
    let (shot, _) = match freeze(false).await {
        Ok(v) => v,
        Err(e) => {
            report("Capture failed", e);
            return None;
        }
    };
    let mut opts = overlay::Options::from_settings(Mode::ColorPick, &settings.capture);
    opts.magnifier = true;
    opts.info = true;
    opts.hint = "Click to pick a colour · Esc to cancel".into();
    match select(Some(Rc::new(shot)), Vec::new(), opts).await {
        Selection::Color { rgba, .. } => Some(rgba),
        _ => None,
    }
}

fn remember_region(rect: Rect) {
    let a = app();
    a.config.borrow_mut().app.last_region = Some((rect.x, rect.y, rect.w, rect.h));
    let _ = crate::config::save_json(
        &crate::config::config_file("settings.json"),
        &a.config.borrow().app,
    );
}

fn recording_path(settings: &TaskSettings, gif: bool) -> PathBuf {
    let a = app();
    let cfg = a.config.borrow();
    let dir = task::screenshots_folder(&cfg, settings);
    let name = crate::namepattern::sanitize_file_name(&crate::namepattern::parse(
        &settings.upload.name_pattern,
        &Default::default(),
    ));
    task::unique_path(
        &dir,
        &format!(
            "{name}.{}",
            if gif {
                "gif"
            } else {
                settings.recording.video_extension.as_str()
            }
        ),
    )
}

/// Clears [`RECORDING_STARTING`] however `start_recording` returns.
struct StartingGuard;

impl Drop for StartingGuard {
    fn drop(&mut self) {
        RECORDING_STARTING.set(false);
    }
}

async fn start_recording(settings: TaskSettings, gif: bool, target: Mode) {
    let a = app();
    if a.is_recording() {
        // Same hotkey stops the recording (ShareX behaviour).
        a.stop_recording(false);
        return;
    }
    if RECORDING_STARTING.replace(true) {
        // Region selection or start countdown already running: ignore the repeat.
        return;
    }
    let _starting = StartingGuard;
    let (rect, output) = match target {
        Mode::Window => match Compositor::detect().active_window() {
            Some(w) => (w.rect, None),
            None => {
                return report(
                    "Screen recording",
                    anyhow::anyhow!("Active window not available on this desktop"),
                );
            }
        },
        Mode::Monitor => match capture::active_output() {
            Some(o) => (o.rect, Some(o.name)),
            None => return,
        },
        _ => {
            // Portal-based recorders (KDE/GNOME) capture a whole monitor; the recording is
            // cropped to the selected region afterwards.
            let windows = blocking(|| Compositor::detect().windows()).await;
            let mut opts = overlay::Options::from_settings(Mode::RegionLight, &settings.capture);
            opts.detect_windows = true;
            opts.hint = if gif {
                "Select a region to record as GIF".into()
            } else {
                "Select a region to record".into()
            };
            match select(None, windows, opts).await {
                Selection::Region { rect, .. } => (rect, None),
                _ => return,
            }
        }
    };
    let start_delay = settings.recording.start_delay_secs;
    if start_delay > 0 {
        notify::show(
            "Recording",
            &format!("Recording starts in {start_delay} s"),
            None,
            ClickAction::None,
        );
        glib::timeout_future(Duration::from_secs(start_delay as u64)).await;
    }
    let path = recording_path(&settings, gif);
    match crate::recorder::Recording::start(&a.gtk, rect, output, gif, settings, path) {
        Ok(rec) => {
            let mut slot = a.recording.borrow_mut();
            if slot.is_some() {
                // Never orphan a running recorder; dropping `rec` stops the new one.
                log::warn!("A recording is already running; discarding the new one");
                return;
            }
            *slot = Some(rec);
            drop(slot);
            if let Some(t) = a.tray.borrow().as_ref() {
                t.set_recording(true);
            }
        }
        Err(e) => report("Screen recording failed", e),
    }
}

thread_local! {
    /// A recording is being set up (region selection / start delay); repeats are ignored.
    static RECORDING_STARTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Stop flag of the running scrolling capture; running the action again finishes it.
    static SCROLLING: std::cell::RefCell<Option<Rc<std::cell::Cell<bool>>>> =
        const { std::cell::RefCell::new(None) };
    /// The scrolling area is being selected; a repeated action is ignored meanwhile.
    static SCROLLING_SELECT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

async fn scrolling_capture(settings: TaskSettings) {
    if let Some(stop) = SCROLLING.with(|s| s.borrow_mut().take()) {
        stop.set(true);
        return;
    }
    if SCROLLING_SELECT.replace(true) {
        return;
    }
    let windows = blocking(|| Compositor::detect().windows()).await;
    let mut opts = overlay::Options::from_settings(Mode::RegionLight, &settings.capture);
    opts.detect_windows = true;
    opts.hint = "Select the scrolling area".into();
    let selection = select(None, windows, opts).await;
    SCROLLING_SELECT.set(false);
    let Selection::Region { rect, window } = selection else {
        return;
    };
    let max_frames = settings.capture.scrolling_max_frames.max(2);
    let interval = Duration::from_millis(settings.capture.scrolling_delay_ms.max(100));
    let auto = blocking(crate::scrolling::auto_scroll).await;
    let (stop, controls) = dialogs::scrolling_controls(&app(), auto);
    SCROLLING.with(|s| *s.borrow_mut() = Some(stop.clone()));
    if !auto {
        notify::show(
            "Scrolling capture",
            "Scroll the content slowly, then press Done (or run Scrolling capture again).",
            None,
            ClickAction::None,
        );
    }
    let mut frames: Vec<RgbaImage> = Vec::new();
    let mut unchanged = 0;
    while frames.len() < max_frames as usize && !stop.get() {
        // Keep the controls out of the frames: they may overlap the area (always on desktops
        // without layer-shell, where the compositor places them).
        controls.set_visible(false);
        glib::timeout_future(Duration::from_millis(150)).await;
        let mons = capture::gdk_outputs();
        let shot = blocking(move || capture::capture_rect(rect, false, &mons)).await;
        log::debug!(
            "Scrolling capture: frame {} ok={}",
            frames.len(),
            shot.is_ok()
        );
        if !stop.get() {
            controls.set_visible(true);
        }
        match shot {
            Ok(s) => {
                if frames.last().is_some_and(|l| *l == s.image) {
                    unchanged += 1;
                    if auto && unchanged >= 2 {
                        break; // reached the end of the page
                    }
                } else {
                    unchanged = 0;
                    frames.push(s.image);
                }
            }
            Err(e) => {
                stop.set(true);
                controls.close();
                SCROLLING.with(|s| s.borrow_mut().take());
                return report("Scrolling capture failed", e);
            }
        }
        if auto {
            blocking(crate::scrolling::auto_scroll).await;
        }
        glib::timeout_future(interval).await;
    }
    stop.set(true);
    controls.close();
    SCROLLING.with(|s| s.borrow_mut().take());
    log::info!("Scrolling capture: stitching {} frames", frames.len());
    if let Some(dir) = std::env::var_os("WAYLANDSHOT_DEBUG_SNAPSHOT_DIR") {
        for (i, f) in frames.iter().enumerate() {
            let _ = f.save(std::path::Path::new(&dir).join(format!("scroll-{i:02}.png")));
        }
    }
    let Some(img) = blocking(move || crate::scrolling::stitch(&frames)).await else {
        return report(
            "Scrolling capture",
            anyhow::anyhow!("Nothing was captured (the content did not change)"),
        );
    };
    task::process_image(img, settings, window).await;
}

fn toggle_auto_capture(settings: TaskSettings, interval: f64, region: Option<Rect>) {
    let a = app();
    if let Some(id) = a.auto_capture.borrow_mut().take() {
        id.remove();
        notify::show(
            "Auto capture",
            "Auto capture stopped",
            None,
            ClickAction::None,
        );
        return;
    }
    let repeat = settings.capture.auto_capture_repeat;
    let busy = Rc::new(std::cell::Cell::new(false));
    let run = move || {
        if busy.replace(true) {
            log::debug!("Auto capture: previous capture still running; skipping this one");
            return;
        }
        let s = settings.clone();
        let busy = busy.clone();
        glib_spawn(async move {
            let cursor = s.capture.show_cursor;
            let mons = capture::gdk_outputs();
            let res = blocking(move || match region {
                Some(r) => capture::capture_rect(r, cursor, &mons),
                None => capture::capture_full(cursor, &mons),
            })
            .await;
            match res {
                Ok(shot) => task::process_image(shot.image, s, None).await,
                Err(e) => report("Auto capture failed", e),
            }
            busy.set(false);
        });
    };
    run();
    if repeat {
        let id = glib::timeout_add_local(Duration::from_secs_f64(interval.max(1.0)), move || {
            run();
            glib::ControlFlow::Continue
        });
        *a.auto_capture.borrow_mut() = Some(id);
        notify::show(
            "Auto capture",
            &format!("Capturing every {interval} s. Run the job again to stop."),
            None,
            ClickAction::None,
        );
    }
}

fn first_path(args: &[String]) -> Option<PathBuf> {
    args.first().map(PathBuf::from)
}

async fn image_from_args_or_dialog(args: &[String], title: &str) -> Option<(RgbaImage, PathBuf)> {
    let path = match first_path(args) {
        Some(p) => p,
        None => dialogs::open_file_dialog(&app(), title, true).await?,
    };
    let p = path.clone();
    match blocking(move || image::open(&p).map(|i| i.to_rgba8())).await {
        Ok(img) => Some((img, path)),
        Err(e) => {
            notify::error("Cannot open image", &e.to_string());
            None
        }
    }
}

pub async fn run(job: Job, settings: TaskSettings, args: Vec<String>) {
    let a = app();
    let gtk_app = a.gtk.clone();
    if job.is_capture()
        && !matches!(
            job,
            Job::AutoCapture | Job::StartAutoCapture | Job::ScrollingCapture
        )
    {
        delay(&settings).await;
    }
    let cursor = settings.capture.show_cursor;
    // GDK is main-thread only: snapshot the monitors before capturing on a worker thread.
    let mons = capture::gdk_outputs();
    match job {
        // ---------------- Screen capture ----------------
        Job::PrintScreen => match blocking(move || capture::capture_full(cursor, &mons)).await {
            Ok(s) => task::process_image(s.image, settings, None).await,
            Err(e) => report("Capture failed", e),
        },
        Job::ActiveMonitor => {
            let Some(out) = capture::active_output() else {
                return;
            };
            match blocking(move || capture::capture_output(&out, cursor, &mons)).await {
                Ok(s) => task::process_image(s.image, settings, None).await,
                Err(e) => report("Capture failed", e),
            }
        }
        Job::ActiveWindow => {
            match blocking(move || capture::capture_active_window(cursor, &mons)).await {
                Ok((s, w)) => task::process_image(s.image, settings, w).await,
                Err(e) => report("Capture failed", e),
            }
        }
        Job::CustomWindow => {
            if let Some((img, _, w)) =
                region_capture(&settings, Mode::Window, "Click a window to capture it").await
            {
                task::process_image(img, settings, w).await;
            }
        }
        Job::CustomMonitor => {
            if let Some((img, _, _)) =
                region_capture(&settings, Mode::Monitor, "Click a monitor to capture it").await
            {
                task::process_image(img, settings, None).await;
            }
        }
        Job::RectangleRegion | Job::RectangleLight | Job::RectangleTransparent => {
            let mode = if job == Job::RectangleRegion {
                Mode::Region
            } else {
                Mode::RegionLight
            };
            let mut s = settings.clone();
            if job == Job::RectangleTransparent {
                s.capture.freeze_screen = false;
            }
            if let Some((img, rect, w)) = region_capture(&s, mode, "").await {
                remember_region(rect);
                task::process_image(img, settings, w).await;
            }
        }
        Job::LastRegion => {
            let last = a.config.borrow().app.last_region;
            match last {
                Some((x, y, w, h)) => {
                    let r = Rect::new(x, y, w, h);
                    match blocking(move || capture::capture_rect(r, cursor, &mons)).await {
                        Ok(s) => task::process_image(s.image, settings, None).await,
                        Err(e) => report("Capture failed", e),
                    }
                }
                None => {
                    if let Some((img, rect, w)) = region_capture(&settings, Mode::Region, "").await
                    {
                        remember_region(rect);
                        task::process_image(img, settings, w).await;
                    }
                }
            }
        }
        Job::ScrollingCapture => scrolling_capture(settings).await,
        Job::AutoCapture => {
            if a.auto_capture.borrow().is_some() {
                return toggle_auto_capture(settings, 0.0, None);
            }
            if let Some((interval, use_region, repeat)) =
                dialogs::auto_capture_dialog(&a, &settings).await
            {
                let mut s = settings.clone();
                s.capture.auto_capture_repeat = repeat;
                let region = if use_region {
                    match region_capture(&s, Mode::RegionLight, "Select the auto capture region")
                        .await
                    {
                        Some((_, r, _)) => Some(r),
                        None => return,
                    }
                } else {
                    None
                };
                toggle_auto_capture(s, interval, region);
            }
        }
        Job::StartAutoCapture => {
            let region = a
                .config
                .borrow()
                .app
                .last_region
                .map(|(x, y, w, h)| Rect::new(x, y, w, h));
            toggle_auto_capture(
                settings.clone(),
                settings.capture.auto_capture_interval_secs,
                region,
            );
        }

        // ---------------- Screen recording ----------------
        Job::ScreenRecorder => start_recording(settings, false, Mode::Region).await,
        Job::ScreenRecorderActiveWindow => start_recording(settings, false, Mode::Window).await,
        Job::ScreenRecorderFullscreen => start_recording(settings, false, Mode::Monitor).await,
        Job::ScreenRecorderGif => start_recording(settings, true, Mode::Region).await,
        Job::ScreenRecorderGifActiveWindow => start_recording(settings, true, Mode::Window).await,
        Job::StopScreenRecording => a.stop_recording(false),
        Job::AbortScreenRecording => a.stop_recording(true),

        // ---------------- Upload ----------------
        Job::FileUpload => {
            let files = if args.is_empty() {
                dialogs::open_files_dialog(&a, "Upload files").await
            } else {
                args.iter().map(PathBuf::from).collect()
            };
            for f in files {
                task::upload_file(f, settings.clone()).await;
            }
        }
        Job::FolderUpload => {
            let dir = match first_path(&args) {
                Some(p) => Some(p),
                None => dialogs::open_folder_dialog(&a, "Upload folder").await,
            };
            if let Some(d) = dir {
                task::upload_folder(d, settings).await;
            }
        }
        Job::ClipboardUpload => task::upload_clipboard(settings).await,
        Job::ClipboardUploadWithContentViewer | Job::ClipboardViewer => {
            crate::tools::clipboard_viewer::open_clipboard_viewer(&gtk_app)
        }
        Job::UploadText => {
            let initial = match crate::clipboard::read().await {
                crate::clipboard::ClipContent::Text(t) => t,
                _ => String::new(),
            };
            let text = if args.is_empty() {
                let to = format!("to {}", task::host_label(&settings, Category::Text));
                dialogs::text_input(
                    &a,
                    "Upload Text",
                    &to,
                    "Upload",
                    "Type or paste the text to upload",
                    &initial,
                    true,
                )
                .await
            } else {
                Some(args.join(" "))
            };
            if let Some(t) = text.filter(|t| !t.trim().is_empty()) {
                task::upload_text(t, settings).await;
            }
        }
        Job::UploadUrl | Job::ShortenUrl => {
            let initial = match crate::clipboard::read().await {
                crate::clipboard::ClipContent::Text(t) if t.trim().starts_with("http") => {
                    t.trim().to_string()
                }
                _ => String::new(),
            };
            let (title, action) = if job == Job::UploadUrl {
                ("Upload from URL", "Upload")
            } else {
                ("Shorten URL", "Shorten")
            };
            let url = if args.is_empty() {
                let via = if job == Job::ShortenUrl {
                    format!(
                        "with {}",
                        task::host_label(&settings, Category::UrlShortener)
                    )
                } else {
                    String::new()
                };
                dialogs::text_input(&a, title, &via, action, "URL", &initial, false).await
            } else {
                Some(args.join(" "))
            };
            if let Some(u) = url.filter(|u| !u.trim().is_empty()) {
                if job == Job::UploadUrl {
                    task::upload_from_url(u.trim().to_string(), settings).await;
                } else {
                    task::shorten_url(u.trim().to_string(), settings).await;
                }
            }
        }
        Job::DragDropUpload => dialogs::drop_window(&a, settings),
        Job::StopUploads => {
            for t in a.tasks.borrow().iter() {
                t.borrow()
                    .upload_ctx
                    .cancelled
                    .store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }

        // ---------------- Tools ----------------
        Job::ColorPicker => crate::tools::color::open_color_picker(&gtk_app, None),
        Job::ScreenColorPicker => {
            if let Some(c) = pick_screen_color().await {
                let fmt = app().config.borrow().app.screen_color_format;
                let text = crate::tools::color::format_color(c, fmt);
                crate::tools::color::add_recent(c);
                crate::clipboard::set_text(&text);
                notify::show(
                    "Color copied",
                    &format!("{text}  ({})", crate::imgutil::hex(c)),
                    None,
                    ClickAction::None,
                );
            }
        }
        Job::ImageEditor => {
            if let Some((img, path)) =
                image_from_args_or_dialog(&args, "Open image in editor").await
            {
                open_editor_task(img, Some(path), settings);
            }
        }
        Job::ImageEffects => {
            if let Some((img, _)) = image_from_args_or_dialog(&args, "Image effects").await {
                let preset = settings.image.effects.clone();
                crate::tools::effects::open_effects_window(&gtk_app, img, preset, move |res| {
                    if let Some((img, preset)) = res {
                        let a = app();
                        a.config.borrow_mut().app.default_task.image.effects = preset;
                        a.save_config();
                        let s = a.config.borrow().app.default_task.clone();
                        glib_spawn(task::process_image(img, s, None));
                    }
                });
            }
        }
        Job::ImageViewer => {
            let path = match first_path(&args) {
                Some(p) => Some(p),
                None => dialogs::open_file_dialog(&a, "Open image", true).await,
            };
            if let Some(p) = path {
                crate::tools::image_viewer::open_image_viewer(
                    &gtk_app,
                    p,
                    Some(Box::new(|p: PathBuf| {
                        if let Ok(img) = image::open(&p) {
                            let s = app().config.borrow().app.default_task.clone();
                            open_editor_task(img.to_rgba8(), Some(p), s);
                        }
                    })),
                );
            }
        }
        Job::ImageCombiner => crate::tools::combiner::open_combiner(
            &gtk_app,
            args.iter().map(PathBuf::from).collect(),
        ),
        Job::ImageSplitter => crate::tools::splitter::open_splitter(&gtk_app, first_path(&args)),
        Job::ImageThumbnailer => crate::tools::thumbnailer::open_thumbnailer(
            &gtk_app,
            args.iter().map(PathBuf::from).collect(),
        ),
        Job::VideoConverter => {
            crate::tools::video::open_video_converter(&gtk_app, first_path(&args))
        }
        Job::VideoThumbnailer => {
            crate::tools::video::open_video_thumbnailer(&gtk_app, first_path(&args))
        }
        Job::Ruler => {
            let shot = blocking(move || capture::capture_full(false, &mons))
                .await
                .ok();
            let tex = shot.and_then(|s| {
                let out = capture::active_output()?;
                s.crop(&out.rect).map(|i| crate::imgutil::to_texture(&i))
            });
            crate::tools::ruler::open_ruler(&gtk_app, tex);
        }
        Job::PinToScreen => {
            let img = match crate::clipboard::read().await {
                crate::clipboard::ClipContent::Image(i) => Some(i),
                _ => image_from_args_or_dialog(&args, "Pin image to screen")
                    .await
                    .map(|(i, _)| i),
            };
            if let Some(i) = img {
                crate::tools::pin::pin_image(&gtk_app, i);
            }
        }
        Job::PinToScreenFromScreen => {
            if let Some((img, _, _)) =
                region_capture(&settings, Mode::Region, "Select a region to pin").await
            {
                crate::tools::pin::pin_image(&gtk_app, img);
            }
        }
        Job::Ocr => {
            if let Some((img, _, _)) =
                region_capture(&settings, Mode::Region, "Select text to recognise").await
            {
                crate::tools::ocr::open_ocr_window(
                    &gtk_app,
                    img,
                    settings.capture.ocr_language.clone(),
                );
            }
        }
        Job::QrCode => crate::tools::qr::open_qr_window(
            &gtk_app,
            if args.is_empty() {
                None
            } else {
                Some(args.join(" "))
            },
        ),
        Job::QrCodeDecodeFromScreen => {
            if let Some((img, _, _)) =
                region_capture(&settings, Mode::Region, "Select the QR code").await
            {
                let codes = blocking(move || crate::tools::qr::decode(&img)).await;
                if codes.is_empty() {
                    notify::show(
                        "QR code",
                        "No QR code found in the selection",
                        None,
                        ClickAction::None,
                    );
                } else {
                    crate::clipboard::set_text(&codes.join("\n"));
                    crate::tools::qr::open_qr_window(&gtk_app, Some(codes.join("\n")));
                }
            }
        }
        Job::HashCheck => crate::tools::hash::open_hash_checker(&gtk_app, first_path(&args)),
        Job::IndexFolder => crate::tools::indexer::open_indexer(&gtk_app, first_path(&args)),
        Job::MonitorTest => crate::tools::monitor_test::open_monitor_test(&gtk_app),

        // ---------------- Other ----------------
        Job::OpenMainWindow => a.show_main_window(),
        Job::OpenScreenshotsFolder => {
            let dir = task::screenshots_folder(&a.config.borrow(), &settings);
            let _ = std::fs::create_dir_all(&dir);
            notify::open_uri(&dir.to_string_lossy());
        }
        Job::OpenHistory => crate::ui::history::open(&a, false),
        Job::OpenImageHistory => crate::ui::history::open(&a, true),
        Job::ToggleHotkeys => {
            let disabled = {
                let mut cfg = a.config.borrow_mut();
                cfg.hotkeys.disabled = !cfg.hotkeys.disabled;
                cfg.hotkeys.disabled
            };
            a.save_config();
            notify::show(
                "Hotkeys",
                if disabled {
                    "Hotkeys disabled"
                } else {
                    "Hotkeys enabled"
                },
                None,
                ClickAction::None,
            );
        }
        Job::Exit => a.quit(),
    }
}

/// Open the editor and continue the task pipeline with the result.
pub fn open_editor_task(img: RgbaImage, path: Option<PathBuf>, settings: TaskSettings) {
    let a = app();
    crate::editor::open(&a.gtk, img, path, move |outcome| {
        let mut s = settings.clone();
        s.after_capture.annotate_image = false;
        match outcome {
            crate::editor::EditorOutcome::Continue(img) => {
                glib_spawn(task::process_image(img, s, None))
            }
            crate::editor::EditorOutcome::Upload(img) => {
                s.after_capture.upload_image_to_host = true;
                glib_spawn(task::process_image(img, s, None));
            }
            crate::editor::EditorOutcome::Cancel => {}
        }
    });
}

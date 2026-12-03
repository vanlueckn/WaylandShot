//! Application state and GTK application lifecycle. WaylandShot runs as a single instance
//! (GApplication): further `waylandshot <job>` invocations are forwarded to the running
//! instance, which is how compositor key bindings trigger captures.

use crate::config::{Config, HotkeySetting, Job, UploadersConfig};
use crate::recorder::Recording;
use crate::task::{TaskRef, glib_spawn};
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

pub struct App {
    pub gtk: adw::Application,
    pub config: RefCell<Config>,
    pub tasks: RefCell<Vec<TaskRef>>,
    task_listeners: RefCell<Vec<Box<dyn Fn(&TaskRef, bool) -> bool>>>,
    history_listeners: RefCell<Vec<Box<dyn Fn() -> bool>>>,
    config_listeners: RefCell<Vec<Box<dyn Fn() -> bool>>>,
    pub recording: RefCell<Option<Recording>>,
    pub auto_capture: RefCell<Option<glib::SourceId>>,
    next_id: Cell<u64>,
    pub tray: RefCell<Option<crate::tray::TrayHandle>>,
    pub main_window: RefCell<Option<glib::WeakRef<adw::ApplicationWindow>>>,
    hold: RefCell<Option<gio::ApplicationHoldGuard>>,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

/// The running application (main thread only).
pub fn app() -> Rc<App> {
    APP.with(|a| a.borrow().clone())
        .expect("application not initialised")
}

impl App {
    pub fn next_task_id(&self) -> u64 {
        let id = self.next_id.get() + 1;
        self.next_id.set(id);
        id
    }

    pub fn add_task(&self, t: TaskRef) {
        let max = self.config.borrow().app.recent_tasks_count.max(1);
        {
            let mut tasks = self.tasks.borrow_mut();
            tasks.insert(0, t.clone());
            tasks.truncate(max);
        }
        notify_listeners(&self.task_listeners, |l| l(&t, true));
    }

    pub fn task_changed(&self, t: &TaskRef) {
        notify_listeners(&self.task_listeners, |l| l(t, false));
        // The tray only updates when the busy state actually flips (see TrayHandle::set_busy).
        if let Some(tray) = self.tray.borrow().as_ref() {
            let busy = self.tasks.borrow().iter().any(|t| {
                matches!(
                    t.borrow().status,
                    crate::task::TaskStatus::Uploading | crate::task::TaskStatus::Working
                )
            });
            tray.set_busy(busy);
        }
    }

    /// `f(task, is_new)` is called for new and updated tasks. Listeners return `false` once
    /// they are dead (e.g. their window is gone) and are then dropped.
    pub fn on_task(&self, f: impl Fn(&TaskRef, bool) -> bool + 'static) {
        self.task_listeners.borrow_mut().push(Box::new(f));
    }

    pub fn history_changed(&self) {
        notify_listeners(&self.history_listeners, |l| l());
    }

    /// See [`App::on_task`]: return `false` to unregister.
    pub fn on_history_changed(&self, f: impl Fn() -> bool + 'static) {
        self.history_listeners.borrow_mut().push(Box::new(f));
    }

    /// See [`App::on_task`]: return `false` to unregister.
    pub fn on_config_changed(&self, f: impl Fn() -> bool + 'static) {
        self.config_listeners.borrow_mut().push(Box::new(f));
    }

    /// Persist the configuration and re-apply runtime settings.
    pub fn save_config(&self) {
        {
            let cfg = self.config.borrow();
            if let Err(e) = cfg.save() {
                crate::notify::error("Saving settings failed", &e.to_string());
            }
            apply_runtime_settings(&cfg);
        }
        if let Some(tray) = self.tray.borrow().as_ref() {
            tray.refresh(&self.config.borrow());
        }
        notify_listeners(&self.config_listeners, |l| l());
    }

    /// Merge uploader settings changed by a worker (e.g. refreshed OAuth tokens). Only the keys
    /// the worker actually changed are written, so edits made meanwhile are kept.
    pub fn merge_uploader_settings(&self, changes: crate::config::uploaders::ServiceChanges) {
        if changes.is_empty() {
            return;
        }
        let mut cfg = self.config.borrow_mut();
        let changed = UploadersConfig::apply_changes(&mut cfg.uploaders, changes);
        if changed && let Err(e) = cfg.save_uploaders() {
            log::error!("Saving uploader settings failed: {e}");
        }
    }

    pub fn stop_recording(&self, abort: bool) {
        let Some(rec) = self.recording.borrow_mut().take() else {
            return;
        };
        let settings = rec.settings.clone();
        if let Some(tray) = self.tray.borrow().as_ref() {
            tray.set_recording(false);
        }
        self.spawn_held(async move {
            match rec.stop(abort).await {
                Ok(Some(path)) => crate::task::process_recording(path, settings).await,
                Ok(None) => {}
                Err(e) => crate::notify::error("Screen recording failed", &format!("{e:#}")),
            }
        });
    }

    /// Run a job future on the main loop, keeping the application alive until it finishes
    /// (a cold-started `waylandshot region` would otherwise exit before the job runs when
    /// "run in background" is off).
    pub fn spawn_held<F: std::future::Future<Output = ()> + 'static>(&self, f: F) {
        let guard = self.gtk.hold();
        glib_spawn(async move {
            f.await;
            drop(guard);
        });
    }

    pub fn is_recording(&self) -> bool {
        self.recording.borrow().is_some()
    }

    pub fn show_main_window(&self) {
        let existing = self.main_window.borrow().as_ref().and_then(|w| w.upgrade());
        let win = match existing {
            Some(w) => w,
            None => {
                let w = crate::ui::main_window::build(self);
                *self.main_window.borrow_mut() = Some(w.downgrade());
                w
            }
        };
        win.present();
    }

    /// Run a workflow (hotkey setting) by index.
    pub fn run_workflow(&self, index: usize) {
        let hk: Option<HotkeySetting> = self.config.borrow().hotkeys.hotkeys.get(index).cloned();
        match hk {
            Some(h) => self.run_job_with(h.job, Some(&h), Vec::new()),
            None => crate::notify::error("Unknown workflow", &format!("No workflow #{index}")),
        }
    }

    pub fn run_job(&self, job: Job, args: Vec<String>) {
        self.run_job_with(job, None, args)
    }

    pub fn run_job_with(&self, job: Job, hotkey: Option<&HotkeySetting>, args: Vec<String>) {
        let settings = self.config.borrow().task_settings_for(hotkey);
        self.spawn_held(crate::jobs::run(job, settings, args));
    }

    pub fn quit(&self) {
        // Dropping the recording stops the recorder synchronously (SIGINT, then SIGKILL after
        // a short timeout), so it never outlives the application.
        let rec = self.recording.borrow_mut().take();
        drop(rec);
        if let Some(t) = self.tray.borrow_mut().take() {
            t.shutdown();
        }
        self.hold.borrow_mut().take();
        self.gtk.quit();
    }
}

fn apply_runtime_settings(cfg: &Config) {
    crate::upload::http::configure(&cfg.app.proxy, cfg.app.upload_timeout_secs);
    crate::capture::backend::configure(cfg.app.capture_backend);
    let style = adw::StyleManager::default();
    style.set_color_scheme(match cfg.app.dark_mode {
        Some(true) => adw::ColorScheme::ForceDark,
        Some(false) => adw::ColorScheme::ForceLight,
        None => adw::ColorScheme::Default,
    });
}

/// Parsed command-line request.
#[derive(Debug, PartialEq)]
pub enum Command {
    /// Open the main window (no arguments).
    Activate,
    /// Start without window (tray only).
    Background,
    Job(Job, Vec<String>),
    Workflow(String),
    Upload(Vec<PathBuf>),
    UploadText(String),
    Shorten(String),
    Import(Vec<PathBuf>),
    /// Open a settings window: settings, task-settings, hotkey-settings, destinations, custom-uploaders.
    OpenUi(String),
    Quit,
}

pub fn parse_command(args: &[String], cwd: Option<PathBuf>) -> Result<Command, String> {
    let abs = |p: &String| {
        let p = PathBuf::from(p);
        match (&cwd, p.is_absolute()) {
            (Some(c), false) => c.join(p),
            _ => p,
        }
    };
    let mut it = args.iter().skip(1).filter(|a| !a.is_empty());
    let Some(first) = it.next() else {
        return Ok(Command::Activate);
    };
    let rest: Vec<String> = it.cloned().collect();
    Ok(match first.as_str() {
        "--background" | "-b" | "--tray" | "daemon" => Command::Background,
        "--quit" | "quit" => Command::Quit,
        "upload" => {
            if rest.is_empty() {
                Command::Job(Job::FileUpload, Vec::new())
            } else {
                Command::Upload(rest.iter().map(abs).collect())
            }
        }
        "text" => Command::UploadText(rest.join(" ")),
        "shorten" => Command::Shorten(rest.join(" ")),
        "import" => Command::Import(rest.iter().map(abs).collect()),
        "workflow" => Command::Workflow(rest.join(" ")),
        "settings" | "task-settings" | "hotkey-settings" | "destinations" | "custom-uploaders" => {
            Command::OpenUi(first.clone())
        }
        other if other.ends_with(".sxcu") => {
            Command::Import(std::iter::once(first).chain(rest.iter()).map(abs).collect())
        }
        other => match Job::from_id(other) {
            Some(job) => {
                let args = rest
                    .iter()
                    .map(|a| {
                        // Relative paths are relative to the caller's working directory,
                        // not the running instance's.
                        let p = abs(a);
                        if p.exists() || a.contains('/') {
                            p.to_string_lossy().into_owned()
                        } else {
                            a.clone()
                        }
                    })
                    .collect();
                Command::Job(job, args)
            }
            None => {
                return Err(format!(
                    "Unknown command '{other}'. Run `waylandshot --help` for a list of commands."
                ));
            }
        },
    })
}

fn handle_command(app: &App, cmd: Command) {
    match cmd {
        Command::Activate => app.show_main_window(),
        Command::Background => {}
        Command::Job(job, args) => app.run_job(job, args),
        Command::Workflow(w) => {
            let idx = w.parse::<usize>().ok().or_else(|| {
                app.config
                    .borrow()
                    .hotkeys
                    .hotkeys
                    .iter()
                    .position(|h| h.display_name().eq_ignore_ascii_case(&w))
            });
            match idx {
                Some(i) => app.run_workflow(i),
                None => crate::notify::error("Unknown workflow", &w),
            }
        }
        Command::Upload(files) => {
            let settings = app.config.borrow().app.default_task.clone();
            app.spawn_held(async move {
                for f in files {
                    if f.is_dir() {
                        crate::task::upload_folder(f, settings.clone()).await;
                    } else {
                        crate::task::upload_file(f, settings.clone()).await;
                    }
                }
            });
        }
        Command::UploadText(t) => {
            let settings = app.config.borrow().app.default_task.clone();
            app.spawn_held(crate::task::upload_text(t, settings));
        }
        Command::Shorten(u) => {
            let settings = app.config.borrow().app.default_task.clone();
            app.spawn_held(crate::task::shorten_url(u, settings));
        }
        Command::Import(files) => {
            for f in files {
                crate::ui::destinations::import_sxcu(app, &f);
            }
        }
        Command::OpenUi(which) => {
            app.show_main_window();
            match which.as_str() {
                "settings" => crate::ui::settings::open_app_settings(app),
                "task-settings" => crate::ui::settings::open_task_settings(app, None),
                "hotkey-settings" => crate::ui::hotkeys::open(app),
                "destinations" => crate::ui::destinations::open(app),
                _ => crate::ui::destinations::open_custom(app),
            }
        }
        Command::Quit => app.quit(),
    }
}

fn install_tool_host() {
    use crate::tools::host::{self, Host};
    host::install(Host {
        pick_color: Box::new(|cb| {
            glib_spawn(async move { cb(crate::jobs::pick_screen_color().await) })
        }),
        capture_region: Box::new(|cb| {
            glib_spawn(async move { cb(crate::jobs::select_region_image().await) })
        }),
        upload_file: Box::new(|p| {
            let s = app().config.borrow().app.default_task.clone();
            glib_spawn(crate::task::upload_file(p, s));
        }),
        upload_text: Box::new(|t| {
            let s = app().config.borrow().app.default_task.clone();
            glib_spawn(crate::task::upload_text(t, s));
        }),
        process_image: Box::new(|img| {
            let s = app().config.borrow().app.default_task.clone();
            glib_spawn(crate::task::process_image(img, s, None));
        }),
        notify: Box::new(|t, b| crate::notify::show(t, b, None, crate::notify::ClickAction::None)),
    });
}

pub fn run() -> glib::ExitCode {
    let gtk_app = adw::Application::builder()
        .application_id(crate::config::APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE | gio::ApplicationFlags::HANDLES_OPEN)
        .build();

    gtk_app.connect_startup(|gtk_app| {
        let config = Config::load();
        apply_runtime_settings(&config);
        let state = Rc::new(App {
            gtk: gtk_app.clone(),
            config: RefCell::new(config),
            tasks: RefCell::new(Vec::new()),
            task_listeners: RefCell::new(Vec::new()),
            history_listeners: RefCell::new(Vec::new()),
            config_listeners: RefCell::new(Vec::new()),
            recording: RefCell::new(None),
            auto_capture: RefCell::new(None),
            next_id: Cell::new(0),
            tray: RefCell::new(None),
            main_window: RefCell::new(None),
            hold: RefCell::new(None),
        });
        APP.with(|a| *a.borrow_mut() = Some(state.clone()));
        install_tool_host();
        if let Some(dir) = std::env::var_os("WAYLANDSHOT_DEBUG_SNAPSHOT_DIR") {
            debug_snapshots(gtk_app, PathBuf::from(dir));
        }
        crate::ui::install_css();
        if state.config.borrow().app.run_in_background {
            *state.hold.borrow_mut() = Some(gtk_app.hold());
        }
        if state.config.borrow().app.show_tray {
            *state.tray.borrow_mut() = crate::tray::start(&state.config.borrow());
        }
        if state.config.borrow().app.register_portal_shortcuts {
            crate::hotkeys::register_portal(&state.config.borrow().hotkeys);
        }
        crate::history::trim(state.config.borrow().app.history_max_items);
    });

    gtk_app.connect_command_line(|_, cmdline| {
        let args: Vec<String> = cmdline
            .arguments()
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let a = app();
        match parse_command(&args, cmdline.cwd()) {
            Ok(Command::Activate)
                if !cmdline.is_remote() && a.config.borrow().app.start_minimized => {}
            Ok(cmd) => handle_command(&a, cmd),
            Err(e) => {
                log::error!("{e}");
                return glib::ExitCode::FAILURE;
            }
        }
        glib::ExitCode::SUCCESS
    });

    gtk_app.connect_activate(|_| app().show_main_window());

    gtk_app.connect_open(|_, files, _| {
        let a = app();
        let paths: Vec<PathBuf> = files.iter().filter_map(|f| f.path()).collect();
        let (sxcu, other): (Vec<_>, Vec<_>) = paths
            .into_iter()
            .partition(|p| p.extension().is_some_and(|e| e == "sxcu"));
        if !sxcu.is_empty() {
            handle_command(&a, Command::Import(sxcu));
        }
        if !other.is_empty() {
            handle_command(&a, Command::Upload(other));
        }
    });

    gtk_app.run()
}

/// Debug aid: periodically render every application window offscreen to
/// `<dir>/<n>-<title>.png`. Works for windows on hidden workspaces, so the UI can be
/// inspected without showing anything on the user's screen.
fn debug_snapshots(gtk_app: &adw::Application, dir: PathBuf) {
    let _ = std::fs::create_dir_all(&dir);
    let gtk_app = gtk_app.downgrade();
    glib::timeout_add_local(std::time::Duration::from_millis(1500), move || {
        let Some(gtk_app) = gtk_app.upgrade() else {
            return glib::ControlFlow::Break;
        };
        for (i, win) in gtk_app.windows().iter().enumerate() {
            if !win.is_visible() {
                continue;
            }
            let (w, h) = (win.width(), win.height());
            if w <= 0 || h <= 0 {
                continue;
            }
            let paintable = gtk::WidgetPaintable::new(Some(win));
            let snapshot = gtk::Snapshot::new();
            paintable.snapshot(&snapshot, w as f64, h as f64);
            let (Some(node), Some(renderer)) = (snapshot.to_node(), win.renderer()) else {
                continue;
            };
            let tex = renderer.render_texture(node, None);
            let title = win.title().map(|t| t.to_string()).unwrap_or_default();
            let name =
                crate::namepattern::sanitize_file_name(&format!("{i}-{title}")).replace(' ', "_");
            let _ = tex.save_to_png(dir.join(format!("{name}.png")));
        }
        glib::ControlFlow::Continue
    });
}

/// Call every listener and drop the ones that report themselves dead (`false`). Listeners are
/// only ever appended, so indices stay valid between the call and the clean-up.
fn notify_listeners<F: ?Sized>(list: &RefCell<Vec<Box<F>>>, call: impl Fn(&F) -> bool) {
    let dead: Vec<usize> = list
        .borrow()
        .iter()
        .enumerate()
        .filter(|(_, l)| !call(l))
        .map(|(i, _)| i)
        .collect();
    if !dead.is_empty() {
        let mut list = list.borrow_mut();
        for i in dead.into_iter().rev() {
            list.remove(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dead_listeners_are_dropped() {
        let calls = std::rc::Rc::new(std::cell::Cell::new(0));
        let list: RefCell<Vec<Box<dyn Fn() -> bool>>> = RefCell::new(Vec::new());
        let c = calls.clone();
        list.borrow_mut().push(Box::new(move || {
            c.set(c.get() + 1);
            true
        }));
        list.borrow_mut().push(Box::new(|| false));
        notify_listeners(&list, |l| l());
        assert_eq!(list.borrow().len(), 1);
        notify_listeners(&list, |l| l());
        assert_eq!(calls.get(), 2);
    }

    fn args(a: &[&str]) -> Vec<String> {
        std::iter::once("waylandshot")
            .chain(a.iter().copied())
            .map(String::from)
            .collect()
    }

    #[test]
    fn parses_commands() {
        assert_eq!(parse_command(&args(&[]), None), Ok(Command::Activate));
        assert_eq!(
            parse_command(&args(&["region"]), None),
            Ok(Command::Job(Job::RectangleRegion, vec![]))
        );
        assert_eq!(
            parse_command(&args(&["fullscreen"]), None),
            Ok(Command::Job(Job::PrintScreen, vec![]))
        );
        assert_eq!(
            parse_command(&args(&["upload", "a.png"]), Some(PathBuf::from("/home/x"))),
            Ok(Command::Upload(vec![PathBuf::from("/home/x/a.png")]))
        );
        assert_eq!(
            parse_command(&args(&["workflow", "2"]), None),
            Ok(Command::Workflow("2".into()))
        );
        assert!(parse_command(&args(&["nope"]), None).is_err());
        assert_eq!(
            parse_command(&args(&["x.sxcu"]), Some(PathBuf::from("/d"))),
            Ok(Command::Import(vec![PathBuf::from("/d/x.sxcu")]))
        );
    }

    #[test]
    fn job_paths_resolve_against_caller_cwd() {
        let dir = std::env::temp_dir().join(format!("ws-cwd-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("only-in-caller-cwd.png"), b"x").unwrap();
        let parsed = parse_command(
            &args(&[
                "file-upload",
                "only-in-caller-cwd.png",
                "sub/x.png",
                "plain",
            ]),
            Some(dir.clone()),
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            parsed,
            Ok(Command::Job(
                Job::FileUpload,
                vec![
                    dir.join("only-in-caller-cwd.png")
                        .to_string_lossy()
                        .into_owned(),
                    dir.join("sub/x.png").to_string_lossy().into_owned(),
                    "plain".into(),
                ]
            ))
        );
    }
}

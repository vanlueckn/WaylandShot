//! System tray icon (StatusNotifierItem) with the ShareX tray menu: capture, upload, workflows,
//! tools, after capture/upload tasks, destinations, history …

use crate::config::settings::TrayClickAction;
use crate::config::{AfterCaptureTasks, AfterUploadTasks, Config, Job};
use crate::upload::{self, Category};
use ksni::MenuItem;
use ksni::blocking::TrayMethods;
use ksni::menu::{CheckmarkItem, StandardItem, SubMenu};

#[derive(Debug, Clone)]
pub enum TrayCmd {
    Activate,
    Job(Job),
    Workflow(usize),
    ToggleAfterCapture(&'static str),
    ToggleAfterUpload(&'static str),
    SetDestination(Category, String),
}

#[derive(Clone, Default)]
struct Snapshot {
    workflows: Vec<String>,
    after_capture: AfterCaptureTasks,
    after_upload: AfterUploadTasks,
    destinations: Vec<(Category, String, Vec<(String, String)>)>,
    recording: bool,
    busy: bool,
    hotkeys_disabled: bool,
}

fn snapshot(cfg: &Config) -> Snapshot {
    let d = &cfg.app.default_task.destinations;
    Snapshot {
        workflows: cfg
            .hotkeys
            .hotkeys
            .iter()
            .map(|h| h.display_name())
            .collect(),
        after_capture: cfg.app.default_task.after_capture.clone(),
        after_upload: cfg.app.default_task.after_upload.clone(),
        destinations: Category::ALL
            .iter()
            .map(|c| {
                let cur = match c {
                    Category::Image => &d.image,
                    Category::Text => &d.text,
                    Category::File => &d.file,
                    Category::UrlShortener => &d.url_shortener,
                    Category::UrlSharing => &d.url_sharing,
                };
                (
                    *c,
                    cur.clone(),
                    upload::destinations_for(*c, &cfg.uploaders),
                )
            })
            .collect(),
        recording: false,
        busy: false,
        hotkeys_disabled: cfg.hotkeys.disabled,
    }
}

struct WsTray {
    tx: async_channel::Sender<TrayCmd>,
    snap: Snapshot,
}

impl WsTray {
    fn send(&self, c: TrayCmd) {
        let _ = self.tx.try_send(c);
    }
}

fn job_item(job: Job) -> MenuItem<WsTray> {
    StandardItem {
        label: job.label().into(),
        activate: Box::new(move |t: &mut WsTray| t.send(TrayCmd::Job(job))),
        ..Default::default()
    }
    .into()
}

fn sub(label: &str, items: Vec<MenuItem<WsTray>>) -> MenuItem<WsTray> {
    SubMenu {
        label: label.into(),
        submenu: items,
        ..Default::default()
    }
    .into()
}

impl ksni::Tray for WsTray {
    fn id(&self) -> String {
        "waylandshot".into()
    }
    fn title(&self) -> String {
        crate::config::APP_NAME.into()
    }
    fn icon_name(&self) -> String {
        if self.snap.recording {
            "media-record".into()
        } else if self.snap.busy {
            "emblem-synchronizing".into()
        } else {
            crate::config::app_icon_name().into()
        }
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: crate::config::APP_NAME.into(),
            description: if self.snap.recording {
                "Recording… (click to stop)".into()
            } else {
                String::new()
            },
            ..Default::default()
        }
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(TrayCmd::Activate);
    }
    fn secondary_activate(&mut self, _x: i32, _y: i32) {
        self.send(TrayCmd::Job(Job::OpenMainWindow));
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let s = &self.snap;
        let jobs_in = |cat: &str| {
            Job::ALL
                .iter()
                .filter(|j| j.category() == cat)
                .map(|j| job_item(*j))
                .collect::<Vec<_>>()
        };
        let mut items = vec![];
        if s.recording {
            items.push(job_item(Job::StopScreenRecording));
            items.push(job_item(Job::AbortScreenRecording));
            items.push(MenuItem::Separator);
        }
        items.push(sub(
            "Capture",
            jobs_in("Screen capture")
                .into_iter()
                .chain([MenuItem::Separator])
                .chain(jobs_in("Screen record"))
                .collect(),
        ));
        items.push(sub("Upload", jobs_in("Upload")));
        if !s.workflows.is_empty() {
            items.push(sub(
                "Workflows",
                s.workflows
                    .iter()
                    .enumerate()
                    .map(|(i, name)| {
                        StandardItem {
                            label: name.clone(),
                            activate: Box::new(move |t: &mut WsTray| t.send(TrayCmd::Workflow(i))),
                            ..Default::default()
                        }
                        .into()
                    })
                    .collect(),
            ));
        }
        items.push(sub("Tools", jobs_in("Tools")));
        items.push(MenuItem::Separator);
        items.push(sub(
            "After capture tasks",
            AfterCaptureTasks::LABELS
                .iter()
                .map(|(id, label)| {
                    let id: &'static str = id;
                    CheckmarkItem {
                        label: label.to_string(),
                        checked: s.after_capture.get(id),
                        activate: Box::new(move |t: &mut WsTray| {
                            let v = !t.snap.after_capture.get(id);
                            t.snap.after_capture.set(id, v);
                            t.send(TrayCmd::ToggleAfterCapture(id));
                        }),
                        ..Default::default()
                    }
                    .into()
                })
                .collect(),
        ));
        items.push(sub(
            "After upload tasks",
            AfterUploadTasks::LABELS
                .iter()
                .map(|(id, label)| {
                    let id: &'static str = id;
                    CheckmarkItem {
                        label: label.to_string(),
                        checked: s.after_upload.get(id),
                        activate: Box::new(move |t: &mut WsTray| {
                            let v = !t.snap.after_upload.get(id);
                            t.snap.after_upload.set(id, v);
                            t.send(TrayCmd::ToggleAfterUpload(id));
                        }),
                        ..Default::default()
                    }
                    .into()
                })
                .collect(),
        ));
        items.push(sub(
            "Destinations",
            s.destinations
                .iter()
                .map(|(cat, current, list)| {
                    let cat = *cat;
                    sub(
                        cat.label(),
                        list.iter()
                            .map(|(id, name)| {
                                let id2 = id.clone();
                                CheckmarkItem {
                                    label: name.clone(),
                                    checked: id == current,
                                    activate: Box::new(move |t: &mut WsTray| {
                                        if let Some(d) =
                                            t.snap.destinations.iter_mut().find(|d| d.0 == cat)
                                        {
                                            d.1 = id2.clone();
                                        }
                                        t.send(TrayCmd::SetDestination(cat, id2.clone()));
                                    }),
                                    ..Default::default()
                                }
                                .into()
                            })
                            .collect(),
                    )
                })
                .collect(),
        ));
        items.push(MenuItem::Separator);
        items.push(job_item(Job::OpenScreenshotsFolder));
        items.push(job_item(Job::OpenHistory));
        items.push(job_item(Job::OpenImageHistory));
        items.push(
            CheckmarkItem {
                label: "Disable hotkeys".into(),
                checked: s.hotkeys_disabled,
                activate: Box::new(|t: &mut WsTray| t.send(TrayCmd::Job(Job::ToggleHotkeys))),
                ..Default::default()
            }
            .into(),
        );
        items.push(MenuItem::Separator);
        items.push(
            StandardItem {
                label: "Show main window".into(),
                activate: Box::new(|t: &mut WsTray| t.send(TrayCmd::Job(Job::OpenMainWindow))),
                ..Default::default()
            }
            .into(),
        );
        items.push(
            StandardItem {
                label: "Exit".into(),
                icon_name: "application-exit".into(),
                activate: Box::new(|t: &mut WsTray| t.send(TrayCmd::Job(Job::Exit))),
                ..Default::default()
            }
            .into(),
        );
        items
    }
}

pub struct TrayHandle {
    handle: ksni::blocking::Handle<WsTray>,
    /// Last busy state sent to the tray: every `update` is a blocking round trip that
    /// rebuilds the menu, so it is only sent when the state flips.
    busy: std::cell::Cell<bool>,
}

impl TrayHandle {
    pub fn refresh(&self, cfg: &Config) {
        let snap = snapshot(cfg);
        self.handle.update(move |t| {
            let (rec, busy) = (t.snap.recording, t.snap.busy);
            t.snap = snap;
            t.snap.recording = rec;
            t.snap.busy = busy;
        });
    }
    pub fn set_recording(&self, on: bool) {
        self.handle.update(move |t| t.snap.recording = on);
    }
    pub fn set_busy(&self, on: bool) {
        if self.busy.replace(on) != on {
            self.handle.update(move |t| t.snap.busy = on);
        }
    }
    pub fn shutdown(self) {
        let _ = self.handle.shutdown();
    }
}

pub fn start(cfg: &Config) -> Option<TrayHandle> {
    let (tx, rx) = async_channel::unbounded::<TrayCmd>();
    let tray = WsTray {
        tx,
        snap: snapshot(cfg),
    };
    let handle = match tray.spawn() {
        Ok(h) => h,
        Err(e) => {
            log::warn!("System tray not available: {e}");
            return None;
        }
    };
    crate::task::glib_spawn(async move {
        while let Ok(cmd) = rx.recv().await {
            handle_cmd(cmd);
        }
    });
    Some(TrayHandle {
        handle,
        busy: std::cell::Cell::new(false),
    })
}

fn handle_cmd(cmd: TrayCmd) {
    let a = crate::app::app();
    match cmd {
        TrayCmd::Activate => {
            if a.is_recording() {
                return a.stop_recording(false);
            }
            let action = a.config.borrow().app.tray_left_click;
            match action {
                TrayClickAction::RectangleRegion => a.run_job(Job::RectangleRegion, vec![]),
                TrayClickAction::PrintScreen => a.run_job(Job::PrintScreen, vec![]),
                TrayClickAction::OpenMainWindow => a.show_main_window(),
                TrayClickAction::Nothing => {}
            }
        }
        TrayCmd::Job(j) => a.run_job(j, vec![]),
        TrayCmd::Workflow(i) => a.run_workflow(i),
        TrayCmd::ToggleAfterCapture(id) => {
            {
                let mut c = a.config.borrow_mut();
                let v = !c.app.default_task.after_capture.get(id);
                c.app.default_task.after_capture.set(id, v);
            }
            a.save_config();
        }
        TrayCmd::ToggleAfterUpload(id) => {
            {
                let mut c = a.config.borrow_mut();
                let v = !c.app.default_task.after_upload.get(id);
                c.app.default_task.after_upload.set(id, v);
            }
            a.save_config();
        }
        TrayCmd::SetDestination(cat, id) => {
            {
                let mut c = a.config.borrow_mut();
                let d = &mut c.app.default_task.destinations;
                match cat {
                    Category::Image => d.image = id,
                    Category::Text => d.text = id,
                    Category::File => d.file = id,
                    Category::UrlShortener => d.url_shortener = id,
                    Category::UrlSharing => d.url_sharing = id,
                }
            }
            a.save_config();
        }
    }
}

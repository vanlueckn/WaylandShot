//! Screen recording (video / GIF) via wf-recorder, wl-screenrec or gpu-screen-recorder,
//! with a ShareX-like region border and a stop/abort toolbar.

use crate::capture::backend::has_program;
use crate::capture::{Compositor, Rect};
use crate::config::{RecorderBackend, RecordingSettings, TaskSettings};
use anyhow::{Context, Result, bail};
use gtk::prelude::*;
use gtk::{cairo, gdk, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Instant;

pub struct Recording {
    child: Child,
    /// File the recorder writes to.
    raw_path: PathBuf,
    /// Final output (GIF path for GIF recordings).
    pub final_path: PathBuf,
    pub gif: bool,
    pub settings: TaskSettings,
    pub started: Instant,
    windows: Vec<gtk::Window>,
    timer: Option<glib::SourceId>,
    /// Portal recordings capture a whole monitor: (region relative to it, monitor size) to crop.
    crop: Option<((i32, i32, i32, i32), (i32, i32))>,
}

fn resolve_backend(b: RecorderBackend) -> Result<RecorderBackend> {
    let comp = Compositor::detect();
    Ok(match b {
        RecorderBackend::Auto => {
            if comp.supports_wlr_screencopy() && has_program("wl-screenrec") {
                RecorderBackend::WlScreenrec
            } else if comp.supports_wlr_screencopy() && has_program("wf-recorder") {
                RecorderBackend::WfRecorder
            } else if has_program("gpu-screen-recorder") {
                RecorderBackend::GpuScreenRecorder
            } else {
                bail!(
                    "No screen recorder found. Install wf-recorder, wl-screenrec or gpu-screen-recorder."
                )
            }
        }
        other => other,
    })
}

/// Arguments for the recorder process (pure, unit-tested).
pub fn build_command(
    backend: RecorderBackend,
    s: &RecordingSettings,
    rect: Rect,
    output: Option<&str>,
    path: &str,
    portal: bool,
) -> (String, Vec<String>) {
    let mut a: Vec<String> = Vec::new();
    match backend {
        RecorderBackend::WfRecorder | RecorderBackend::Auto => {
            match output {
                Some(o) => a.extend(["-o".into(), o.into()]),
                None => a.extend(["-g".into(), rect.geometry()]),
            }
            a.extend([
                "-f".into(),
                path.into(),
                "-r".into(),
                s.fps.to_string(),
                "-y".into(),
            ]);
            if !s.codec.is_empty() {
                a.extend(["-c".into(), s.codec.clone()]);
            }
            if s.record_audio {
                a.push("-a".into());
            }
            ("wf-recorder".into(), a)
        }
        RecorderBackend::WlScreenrec => {
            match output {
                Some(o) => a.extend(["-o".into(), o.into()]),
                None => a.extend(["-g".into(), rect.geometry()]),
            }
            a.extend([
                "-f".into(),
                path.into(),
                "--max-fps".into(),
                s.fps.to_string(),
            ]);
            if s.record_audio {
                a.push("--audio".into());
            }
            ("wl-screenrec".into(), a)
        }
        RecorderBackend::GpuScreenRecorder => {
            if portal {
                a.extend(["-w".into(), "portal".into()]);
            } else if let Some(o) = output {
                a.extend(["-w".into(), o.into()]);
            } else {
                a.extend([
                    "-w".into(),
                    "region".into(),
                    "-region".into(),
                    format!("{}x{}+{}+{}", rect.w, rect.h, rect.x, rect.y),
                ]);
            }
            a.extend(["-f".into(), s.fps.to_string(), "-o".into(), path.into()]);
            a.extend([
                "-cursor".into(),
                if s.show_cursor {
                    "yes".into()
                } else {
                    "no".into()
                },
            ]);
            if s.record_audio {
                a.extend(["-a".into(), "default_output".into()]);
            }
            ("gpu-screen-recorder".into(), a)
        }
    }
}

impl Recording {
    pub fn start(
        app: &adw::Application,
        rect: Rect,
        output: Option<String>,
        gif: bool,
        settings: TaskSettings,
        final_path: PathBuf,
    ) -> Result<Recording> {
        let s = &settings.recording;
        let backend = resolve_backend(s.backend)?;
        let ext = if s.video_extension.is_empty() {
            "mp4"
        } else {
            s.video_extension.as_str()
        };
        let raw_path = if gif {
            std::env::temp_dir().join(format!("waylandshot-rec-{}.mp4", rand::random::<u32>()))
        } else {
            final_path.with_extension(ext)
        };
        for dir in [raw_path.parent(), final_path.parent()]
            .into_iter()
            .flatten()
        {
            std::fs::create_dir_all(dir)?;
        }
        let portal = !Compositor::detect().supports_wlr_screencopy();
        let mut rs = s.clone();
        if gif {
            rs.record_audio = false;
            rs.fps = rs.fps.min(30);
        }
        let (prog, args) = build_command(
            backend,
            &rs,
            rect,
            output.as_deref(),
            &raw_path.to_string_lossy(),
            portal,
        );
        log::info!(
            "Starting recorder for {rect:?} (crop: {}): {prog} {}",
            portal && output.is_none(),
            args.join(" ")
        );
        let child = Command::new(&prog)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("starting {prog}"))?;
        let mut rec = Recording {
            child,
            raw_path,
            final_path: if gif {
                final_path.with_extension("gif")
            } else {
                final_path.with_extension(ext)
            },
            gif,
            settings,
            started: Instant::now(),
            windows: Vec::new(),
            timer: None,
            crop: None,
        };
        if portal
            && output.is_none()
            && let Some(mon) = monitor_for(rect)
            && rect != mon
        {
            rec.crop = Some((
                (rect.x - mon.x, rect.y - mon.y, rect.w, rect.h),
                (mon.w, mon.h),
            ));
        }
        if output.is_none() && !portal {
            rec.windows.push(border_window(app, rect));
        }
        let (toolbar, time_label) = toolbar_window(app, rect);
        rec.windows.push(toolbar);
        let started = rec.started;
        let max = rec.settings.recording.max_duration_secs;
        rec.timer = Some(glib::timeout_add_local(
            std::time::Duration::from_millis(500),
            move || {
                let secs = started.elapsed().as_secs();
                time_label.set_text(&format!("{:02}:{:02}", secs / 60, secs % 60));
                if max > 0 && secs >= max as u64 {
                    crate::app::app().stop_recording(false);
                    return glib::ControlFlow::Break;
                }
                glib::ControlFlow::Continue
            },
        ));
        Ok(rec)
    }

    /// Stop the recorder gracefully (SIGINT so the container is finalised) and wait for it.
    /// Returns the final file, or None when aborted.
    pub async fn stop(mut self, abort: bool) -> Result<Option<PathBuf>> {
        if let Some(t) = self.timer.take() {
            t.remove();
        }
        for w in self.windows.drain(..) {
            w.close();
        }
        unsafe {
            libc::kill(self.child.id() as i32, libc::SIGINT);
        }
        let mut child = self.child;
        let status = crate::task::blocking(move || {
            let out = child.wait();
            let mut err = String::new();
            if let Some(mut e) = child.stderr.take() {
                use std::io::Read;
                let _ = e.read_to_string(&mut err);
            }
            (out, err)
        })
        .await;
        if abort {
            let _ = std::fs::remove_file(&self.raw_path);
            return Ok(None);
        }
        if !self.raw_path.exists() {
            bail!(
                "Recording failed: {}",
                status.1.lines().last().unwrap_or("no output file")
            );
        }
        if let Some((region, monitor)) = self.crop {
            let raw = self.raw_path.clone();
            crate::task::blocking(move || {
                crate::tools::video::crop_video_in_place(&raw, region, monitor)
            })
            .await
            .with_context(|| {
                format!(
                    "Cropping the recording to the selected region failed; the full-screen recording is kept at {}",
                    self.raw_path.display()
                )
            })?;
        }
        if self.gif {
            let (input, output) = (self.raw_path.clone(), self.final_path.clone());
            let (fps, width) = (
                self.settings.recording.gif_fps,
                self.settings.recording.gif_width,
            );
            if let Some(dir) = output.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let raw = input.clone();
            crate::task::blocking(move || {
                crate::tools::video::gif_from_video(&input, &output, fps, width)
            })
            .await
            .with_context(|| {
                format!(
                    "GIF conversion failed; the raw recording is kept at {}",
                    raw.display()
                )
            })?;
            let _ = std::fs::remove_file(&self.raw_path);
        }
        Ok(Some(self.final_path))
    }
}

/// Red dashed border around the recorded region; click-through.
fn border_window(app: &adw::Application, rect: Rect) -> gtk::Window {
    let win = overlay_window(app, "waylandshot-recording-border");
    let area = gtk::DrawingArea::new();
    area.set_draw_func(move |_, cr, _, _| {
        // Window covers the whole monitor of the region: draw in monitor-local coordinates.
        let mon = monitor_for(rect);
        let (ox, oy) = mon.map(|m| (m.x, m.y)).unwrap_or((0, 0));
        cr.set_source_rgba(0.9, 0.1, 0.1, 0.9);
        cr.set_line_width(2.0);
        cr.set_dash(&[6.0, 4.0], 0.0);
        cr.rectangle(
            (rect.x - ox) as f64 - 2.0,
            (rect.y - oy) as f64 - 2.0,
            rect.w as f64 + 4.0,
            rect.h as f64 + 4.0,
        );
        cr.stroke().ok();
    });
    win.set_child(Some(&area));
    if let Some(m) = gdk_monitor_for(rect) {
        if gtk4_layer_shell::is_supported() {
            win.set_monitor(Some(&m));
        } else {
            win.fullscreen_on_monitor(&m);
        }
    }
    win.connect_realize(|w| {
        // Empty input region → all clicks pass through.
        if let Some(surface) = w.surface() {
            surface.set_input_region(Some(&cairo::Region::create()));
        }
    });
    win.present();
    win
}

fn overlay_window(app: &adw::Application, namespace: &str) -> gtk::Window {
    let win = gtk::Window::builder()
        .application(app)
        .decorated(false)
        .build();
    win.add_css_class("ws-overlay");
    if !gtk4_layer_shell::is_supported() {
        win.set_title(Some("WaylandShot recording"));
        win.set_focusable(false);
        return win;
    }
    win.init_layer_shell();
    win.set_layer(Layer::Overlay);
    for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
        win.set_anchor(edge, true);
    }
    win.set_exclusive_zone(-1);
    win.set_keyboard_mode(KeyboardMode::None);
    win.set_namespace(Some(namespace));
    win
}

fn gdk_monitor_for(rect: Rect) -> Option<gdk::Monitor> {
    let display = gdk::Display::default()?;
    let monitors = display.monitors();
    (0..monitors.n_items())
        .filter_map(|i| monitors.item(i).and_downcast::<gdk::Monitor>())
        .find(|m| {
            let g = m.geometry();
            Rect::new(g.x(), g.y(), g.width(), g.height())
                .contains(rect.x as f64 + 1.0, rect.y as f64 + 1.0)
        })
}

fn monitor_for(rect: Rect) -> Option<Rect> {
    gdk_monitor_for(rect).map(|m| {
        let g = m.geometry();
        Rect::new(g.x(), g.y(), g.width(), g.height())
    })
}

/// Small toolbar with elapsed time and Stop / Abort, placed above (or inside) the region.
fn toolbar_window(app: &adw::Application, rect: Rect) -> (gtk::Window, gtk::Label) {
    let win = gtk::Window::builder()
        .application(app)
        .decorated(false)
        .build();
    if gtk4_layer_shell::is_supported() {
        win.init_layer_shell();
        win.set_layer(Layer::Overlay);
        win.set_namespace(Some("waylandshot-recording-toolbar"));
        win.set_keyboard_mode(KeyboardMode::None);
        win.set_anchor(Edge::Top, true);
        win.set_anchor(Edge::Left, true);
        let mon = monitor_for(rect).unwrap_or_default();
        if let Some(m) = gdk_monitor_for(rect) {
            win.set_monitor(Some(&m));
        }
        let local_y = rect.y - mon.y;
        let y = if local_y > 48 {
            local_y - 44
        } else {
            (local_y + rect.h + 6).min(mon.h - 44).max(0)
        };
        win.set_margin(Edge::Top, y);
        win.set_margin(Edge::Left, (rect.x - mon.x).max(0));
    } else {
        // No layer-shell (GNOME): a small regular window; the compositor places it.
        win.set_title(Some("WaylandShot recording"));
        win.set_resizable(false);
    }

    let bx = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    bx.set_margin_start(8);
    bx.set_margin_end(8);
    bx.set_margin_top(4);
    bx.set_margin_bottom(4);
    let dot = gtk::Label::new(Some("●"));
    dot.add_css_class("error");
    let time = gtk::Label::new(Some("00:00"));
    time.add_css_class("monospace");
    let stop = gtk::Button::with_label("Stop");
    stop.add_css_class("suggested-action");
    stop.connect_clicked(|_| crate::app::app().stop_recording(false));
    let abort = gtk::Button::with_label("Abort");
    abort.add_css_class("destructive-action");
    abort.connect_clicked(|_| crate::app::app().stop_recording(true));
    bx.append(&dot);
    bx.append(&time);
    bx.append(&stop);
    bx.append(&abort);
    win.set_child(Some(&bx));
    win.present();
    (win, time)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wf_recorder_args() {
        let s = RecordingSettings {
            fps: 30,
            codec: "libx264".into(),
            record_audio: true,
            ..Default::default()
        };
        let (p, a) = build_command(
            RecorderBackend::WfRecorder,
            &s,
            Rect::new(10, 20, 300, 200),
            None,
            "/tmp/x.mp4",
            false,
        );
        assert_eq!(p, "wf-recorder");
        assert_eq!(a[..2], ["-g".to_string(), "10,20 300x200".to_string()]);
        assert!(a.contains(&"-a".to_string()));
    }

    #[test]
    fn gsr_region_args() {
        let s = RecordingSettings::default();
        let (p, a) = build_command(
            RecorderBackend::GpuScreenRecorder,
            &s,
            Rect::new(1, 2, 3, 4),
            None,
            "o.mp4",
            false,
        );
        assert_eq!(p, "gpu-screen-recorder");
        assert!(a.contains(&"3x4+1+2".to_string()));
    }
}

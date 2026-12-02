//! Pixel capture backends.

use super::Rect;
use crate::config::settings::CaptureBackend;
use anyhow::{Context, Result, anyhow, bail};
use image::RgbaImage;
use std::process::Command;
use std::sync::RwLock;

pub enum Target {
    All,
    Region(Rect),
    Output(String),
    ActiveWindow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Grim,
    Portal,
    Spectacle,
    GnomeScreenshot,
}

static CONFIGURED: RwLock<CaptureBackend> = RwLock::new(CaptureBackend::Auto);

pub fn configure(b: CaptureBackend) {
    *CONFIGURED.write().unwrap() = b;
}

pub fn has_program(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|p| p.join(name).is_file()))
        .unwrap_or(false)
}

impl Backend {
    pub fn current() -> Backend {
        match *CONFIGURED.read().unwrap() {
            CaptureBackend::Grim => Backend::Grim,
            CaptureBackend::Portal => Backend::Portal,
            CaptureBackend::Spectacle => Backend::Spectacle,
            CaptureBackend::GnomeScreenshot => Backend::GnomeScreenshot,
            CaptureBackend::Auto => Self::detect(),
        }
    }

    /// wlroots-based compositors support wlr-screencopy (grim); KWin and Mutter do not.
    pub fn detect() -> Backend {
        let comp = super::Compositor::detect();
        if comp.supports_wlr_screencopy() && has_program("grim") {
            Backend::Grim
        } else {
            Backend::Portal
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Backend::Grim => "grim (wlr-screencopy)",
            Backend::Portal => "XDG desktop portal",
            Backend::Spectacle => "Spectacle",
            Backend::GnomeScreenshot => "gnome-screenshot",
        }
    }

    pub fn supports_region(self) -> bool {
        matches!(self, Backend::Grim)
    }

    pub fn capture(self, target: Target, cursor: bool) -> Result<RgbaImage> {
        match self {
            Backend::Grim => grim(target, cursor),
            Backend::Portal => match target {
                Target::All => portal(),
                Target::ActiveWindow => {
                    let gnome = super::Compositor::detect() == super::Compositor::Gnome;
                    if gnome {
                        // GNOME ≥ 41 only allows its own UI to capture single windows; older
                        // versions still accept gnome-screenshot. Otherwise the interactive
                        // portal opens GNOME's screenshot UI, where the window can be picked.
                        if has_program("gnome-screenshot")
                            && let Ok(img) = gnome_screenshot(target, cursor)
                        {
                            return Ok(img);
                        }
                        portal_request(true)
                    } else if has_program("spectacle") {
                        spectacle(target, cursor)
                    } else if has_program("gnome-screenshot") {
                        gnome_screenshot(target, cursor)
                    } else {
                        bail!("The portal cannot capture a single window non-interactively")
                    }
                }
                _ => portal(),
            },
            Backend::Spectacle => spectacle(target, cursor),
            Backend::GnomeScreenshot => gnome_screenshot(target, cursor),
        }
    }
}

/// Capture programs normally finish in well under a second; a compositor that never delivers
/// a frame (e.g. an output that is not being repainted) must not hang the capture forever.
const CAPTURE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

fn run_capture(mut cmd: Command) -> Result<Vec<u8>> {
    use std::io::Read;
    use std::process::Stdio;
    let prog = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("failed to run {prog} (is it installed?)"))?;
    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let out_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let err_reader = std::thread::spawn(move || {
        let mut buf = String::new();
        let _ = stderr.read_to_string(&mut buf);
        buf
    });
    let deadline = std::time::Instant::now() + CAPTURE_TIMEOUT;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!(
                "{prog} did not finish within {}s (the compositor did not deliver a frame)",
                CAPTURE_TIMEOUT.as_secs()
            );
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    let stdout = out_reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    if !status.success() {
        bail!("{prog} failed: {}", stderr.trim());
    }
    Ok(stdout)
}

fn grim(target: Target, cursor: bool) -> Result<RgbaImage> {
    let mut cmd = Command::new("grim");
    cmd.args(["-t", "ppm"]);
    if cursor {
        cmd.arg("-c");
    }
    match target {
        Target::All => {}
        Target::Region(r) => {
            cmd.args(["-g", &r.geometry()]);
        }
        Target::Output(name) => {
            cmd.args(["-o", &name]);
        }
        Target::ActiveWindow => bail!("grim cannot capture windows directly"),
    }
    cmd.arg("-");
    let data = run_capture(cmd)?;
    Ok(image::load_from_memory_with_format(&data, image::ImageFormat::Pnm)?.to_rgba8())
}

fn temp_png() -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "waylandshot-{}-{}.png",
        std::process::id(),
        rand::random::<u32>()
    ))
}

fn load_and_remove(path: &std::path::Path) -> Result<RgbaImage> {
    let img = image::open(path)
        .with_context(|| format!("loading {}", path.display()))?
        .to_rgba8();
    let _ = std::fs::remove_file(path);
    Ok(img)
}

fn spectacle(target: Target, cursor: bool) -> Result<RgbaImage> {
    let path = temp_png();
    let mut cmd = Command::new("spectacle");
    cmd.args(["-b", "-n", "-o"]).arg(&path);
    cmd.arg(match target {
        Target::ActiveWindow => "-a",
        Target::Output(_) => "-m",
        _ => "-f",
    });
    if cursor {
        cmd.arg("-p");
    }
    run_capture(cmd)?;
    load_and_remove(&path)
}

fn gnome_screenshot(target: Target, cursor: bool) -> Result<RgbaImage> {
    let path = temp_png();
    let mut cmd = Command::new("gnome-screenshot");
    cmd.arg("-f").arg(&path);
    if matches!(target, Target::ActiveWindow) {
        cmd.arg("-w");
    }
    if cursor {
        cmd.arg("-p");
    }
    run_capture(cmd)?;
    load_and_remove(&path)
}

/// Non-interactive screenshot through `org.freedesktop.portal.Screenshot`. KDE and GNOME
/// grant this to applications after a one-time permission prompt.
fn portal() -> Result<RgbaImage> {
    portal_request(false)
}

/// Screenshot portal request; `interactive` shows the desktop's own screenshot UI.
fn portal_request(interactive: bool) -> Result<RgbaImage> {
    let uri = async_io::block_on(async {
        let response = ashpd::desktop::screenshot::Screenshot::request()
            .interactive(interactive)
            .modal(false)
            .send()
            .await?
            .response()?;
        Ok::<_, ashpd::Error>(response.uri().to_string())
    })
    .map_err(|e| anyhow!("Screenshot portal failed: {e}"))?;
    let url = url::Url::parse(&uri)?;
    let path = url
        .to_file_path()
        .map_err(|_| anyhow!("portal returned a non-file URI: {uri}"))?;
    load_and_remove(&path)
}

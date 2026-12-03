//! Video converter and video thumbnailer built on the `ffmpeg` / `ffprobe` command-line tools.

#![allow(dead_code)]

use super::effects::{TooLarge, blend_over, check_pixel_budget, render_text};
use adw::prelude::*;
use anyhow::{Context, bail};
use gtk::{gio, glib};
use image::{Rgba, RgbaImage};
use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

// ───────────────────────────── converter: argument building ─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoFormat {
    Mp4H264,
    Mp4H265,
    WebmVp9,
    WebmAv1,
    Gif,
    Mp3,
    Ogg,
}

impl VideoFormat {
    pub const ALL: [VideoFormat; 7] = [
        VideoFormat::Mp4H264,
        VideoFormat::Mp4H265,
        VideoFormat::WebmVp9,
        VideoFormat::WebmAv1,
        VideoFormat::Gif,
        VideoFormat::Mp3,
        VideoFormat::Ogg,
    ];

    pub fn label(self) -> &'static str {
        match self {
            VideoFormat::Mp4H264 => "MP4 (H.264 / x264)",
            VideoFormat::Mp4H265 => "MP4 (H.265 / x265)",
            VideoFormat::WebmVp9 => "WebM (VP9)",
            VideoFormat::WebmAv1 => "WebM (AV1)",
            VideoFormat::Gif => "GIF",
            VideoFormat::Mp3 => "MP3 (audio only)",
            VideoFormat::Ogg => "OGG Vorbis (audio only)",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            VideoFormat::Mp4H264 | VideoFormat::Mp4H265 => "mp4",
            VideoFormat::WebmVp9 | VideoFormat::WebmAv1 => "webm",
            VideoFormat::Gif => "gif",
            VideoFormat::Mp3 => "mp3",
            VideoFormat::Ogg => "ogg",
        }
    }

    pub fn is_audio(self) -> bool {
        matches!(self, VideoFormat::Mp3 | VideoFormat::Ogg)
    }

    /// Default CRF (quality) for the video codecs; lower is better.
    pub fn default_crf(self) -> u32 {
        match self {
            VideoFormat::Mp4H264 => 23,
            VideoFormat::Mp4H265 => 28,
            VideoFormat::WebmVp9 => 32,
            VideoFormat::WebmAv1 => 35,
            _ => 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConvertOptions {
    pub format: VideoFormat,
    /// 0 = codec default.
    pub crf: u32,
    /// 0 = keep source frame rate.
    pub fps: u32,
    /// Output width, height follows aspect (0 = keep).
    pub width: u32,
    /// Keep the audio track (video formats except GIF).
    pub audio: bool,
    /// Audio bitrate in kbit/s.
    pub audio_bitrate: u32,
}

impl Default for ConvertOptions {
    fn default() -> Self {
        Self {
            format: VideoFormat::Mp4H264,
            crf: 0,
            fps: 0,
            width: 0,
            audio: true,
            audio_bitrate: 160,
        }
    }
}

fn s(v: impl ToString) -> String {
    v.to_string()
}

/// A path as an unambiguous ffmpeg / ffprobe URL: absolute and with the `file:` protocol, so
/// names starting with `-` are not parsed as options and prefixes such as `concat:` or
/// `http:` are not taken as protocols.
pub fn media_url(p: &Path) -> String {
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    format!("file:{}", abs.to_string_lossy())
}

/// `fps=..,scale=..` filter chain prefix (may be empty).
fn base_filters(fps: u32, width: u32, even: bool, lanczos: bool) -> Vec<String> {
    let mut f = Vec::new();
    if fps > 0 {
        f.push(format!("fps={fps}"));
    }
    if width > 0 {
        let h = if even { -2 } else { -1 };
        f.push(if lanczos {
            // GIF paths: only ever shrink to the target width, never upscale small recordings.
            format!("scale=min(iw\\,{width}):{h}:flags=lanczos")
        } else {
            format!("scale={width}:{h}")
        });
    }
    f
}

/// Full ffmpeg argument list (without the program name) for a conversion with progress on stdout.
pub fn convert_args(input: &Path, output: &Path, o: &ConvertOptions) -> Vec<String> {
    let mut a = vec![
        s("-hide_banner"),
        s("-nostdin"),
        s("-y"),
        s("-i"),
        media_url(input),
    ];
    let crf = if o.crf == 0 {
        o.format.default_crf()
    } else {
        o.crf
    };
    let video_filters = |a: &mut Vec<String>| {
        let f = base_filters(o.fps, o.width, true, false);
        if !f.is_empty() {
            a.extend([s("-vf"), f.join(",")]);
        }
    };
    let audio = |a: &mut Vec<String>, codec: &str| {
        if o.audio {
            a.extend([
                s("-c:a"),
                s(codec),
                s("-b:a"),
                format!("{}k", o.audio_bitrate.max(8)),
            ]);
        } else {
            a.push(s("-an"));
        }
    };
    match o.format {
        VideoFormat::Mp4H264 => {
            video_filters(&mut a);
            a.extend([
                s("-c:v"),
                s("libx264"),
                s("-preset"),
                s("medium"),
                s("-crf"),
                s(crf),
                s("-pix_fmt"),
                s("yuv420p"),
            ]);
            audio(&mut a, "aac");
            a.extend([s("-movflags"), s("+faststart")]);
        }
        VideoFormat::Mp4H265 => {
            video_filters(&mut a);
            a.extend([
                s("-c:v"),
                s("libx265"),
                s("-preset"),
                s("medium"),
                s("-crf"),
                s(crf),
                s("-pix_fmt"),
                s("yuv420p"),
                s("-tag:v"),
                s("hvc1"),
            ]);
            audio(&mut a, "aac");
            a.extend([s("-movflags"), s("+faststart")]);
        }
        VideoFormat::WebmVp9 => {
            video_filters(&mut a);
            a.extend([
                s("-c:v"),
                s("libvpx-vp9"),
                s("-crf"),
                s(crf),
                s("-b:v"),
                s("0"),
                s("-row-mt"),
                s("1"),
                s("-deadline"),
                s("good"),
                s("-cpu-used"),
                s("2"),
            ]);
            audio(&mut a, "libopus");
        }
        VideoFormat::WebmAv1 => {
            video_filters(&mut a);
            a.extend([
                s("-c:v"),
                s("libsvtav1"),
                s("-crf"),
                s(crf),
                s("-preset"),
                s("8"),
                s("-pix_fmt"),
                s("yuv420p"),
            ]);
            audio(&mut a, "libopus");
        }
        VideoFormat::Gif => {
            let mut f = base_filters(o.fps, o.width, false, true);
            f.push(s("split[s0][s1];[s0]palettegen=stats_mode=diff[p];[s1][p]paletteuse=dither=sierra2_4a"));
            a.extend([s("-vf"), f.join(","), s("-loop"), s("0")]);
        }
        VideoFormat::Mp3 => {
            a.extend([
                s("-vn"),
                s("-c:a"),
                s("libmp3lame"),
                s("-b:a"),
                format!("{}k", o.audio_bitrate.max(8)),
            ]);
        }
        VideoFormat::Ogg => {
            a.extend([
                s("-vn"),
                s("-c:a"),
                s("libvorbis"),
                s("-b:a"),
                format!("{}k", o.audio_bitrate.max(8)),
            ]);
        }
    }
    a.extend([
        s("-progress"),
        s("pipe:1"),
        s("-nostats"),
        media_url(output),
    ]);
    a
}

/// First pass of a two-pass GIF: generate a palette PNG.
pub fn gif_palette_args(input: &Path, palette: &Path, fps: u32, width: u32) -> Vec<String> {
    let mut f = base_filters(fps, width, false, true);
    f.push(s("palettegen=stats_mode=diff"));
    vec![
        s("-hide_banner"),
        s("-nostdin"),
        s("-y"),
        s("-i"),
        media_url(input),
        s("-vf"),
        f.join(","),
        media_url(palette),
    ]
}

/// Second pass of a two-pass GIF: encode using the palette.
pub fn gif_encode_args(
    input: &Path,
    palette: &Path,
    output: &Path,
    fps: u32,
    width: u32,
) -> Vec<String> {
    let f = base_filters(fps, width, false, true);
    let chain = if f.is_empty() {
        s("[0:v][1:v]paletteuse=dither=sierra2_4a")
    } else {
        format!(
            "[0:v]{}[x];[x][1:v]paletteuse=dither=sierra2_4a",
            f.join(",")
        )
    };
    vec![
        s("-hide_banner"),
        s("-nostdin"),
        s("-y"),
        s("-i"),
        media_url(input),
        s("-i"),
        media_url(palette),
        s("-lavfi"),
        chain,
        s("-loop"),
        s("0"),
        media_url(output),
    ]
}

/// Convert a video to an optimised GIF (palettegen / paletteuse two-pass).
/// `fps` / `width` of 0 keep the source values.
pub fn gif_from_video(input: &Path, output: &Path, fps: u32, width: u32) -> anyhow::Result<()> {
    let palette = std::env::temp_dir().join(format!(
        "waylandshot-palette-{}-{}.png",
        std::process::id(),
        rand::random::<u32>()
    ));
    let r = run_simple(&gif_palette_args(input, &palette, fps, width))
        .and_then(|_| run_simple(&gif_encode_args(input, &palette, output, fps, width)));
    let _ = std::fs::remove_file(&palette);
    r
}

/// `crop` filter that cuts `region` (logical, relative to the recorded monitor of logical size
/// `monitor`) out of a video of `video` pixels. Even sizes, clamped to the frame.
pub fn crop_filter(region: (i32, i32, i32, i32), monitor: (i32, i32), video: (u32, u32)) -> String {
    let sx = video.0 as f64 / monitor.0.max(1) as f64;
    let sy = video.1 as f64 / monitor.1.max(1) as f64;
    // `max(0)`: frames below 2 px must not make the clamp range invalid (it panics)
    let x = ((region.0 as f64 * sx).round() as i64).clamp(0, (video.0 as i64 - 2).max(0));
    let y = ((region.1 as f64 * sy).round() as i64).clamp(0, (video.1 as i64 - 2).max(0));
    let w = ((region.2 as f64 * sx).round() as i64)
        .min(video.0 as i64 - x)
        .max(2)
        / 2
        * 2;
    let h = ((region.3 as f64 * sy).round() as i64)
        .min(video.1 as i64 - y)
        .max(2)
        / 2
        * 2;
    format!("crop={w}:{h}:{x}:{y}")
}

/// Video stream size via ffprobe.
pub fn probe_size(path: &Path) -> anyhow::Result<(u32, u32)> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=p=0",
            "-i",
        ])
        .arg(media_url(path))
        .output()
        .context("cannot run ffprobe (is ffmpeg installed?)")?;
    let txt = String::from_utf8_lossy(&out.stdout);
    let mut it = txt.trim().split(',').map(|v| v.trim().parse::<u32>());
    match (it.next(), it.next()) {
        (Some(Ok(w)), Some(Ok(h))) => Ok((w, h)),
        _ => bail!(
            "no video size: {}",
            tail(&String::from_utf8_lossy(&out.stderr), 300)
        ),
    }
}

/// Crop a recording in place (re-encodes video, copies audio).
pub fn crop_video_in_place(
    path: &Path,
    region: (i32, i32, i32, i32),
    monitor: (i32, i32),
) -> anyhow::Result<()> {
    let size = probe_size(path)?;
    if size.0 < 2 || size.1 < 2 {
        bail!("video too small to crop ({} × {})", size.0, size.1);
    }
    let filter = crop_filter(region, monitor, size);
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("mp4");
    let tmp = path.with_extension(format!("crop.{ext}"));
    let r = run_simple(&[
        s("-y"),
        s("-v"),
        s("error"),
        s("-i"),
        media_url(path),
        s("-vf"),
        filter,
        s("-c:a"),
        s("copy"),
        media_url(&tmp),
    ]);
    if let Err(e) = r {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn run_simple(args: &[String]) -> anyhow::Result<()> {
    let out = Command::new("ffmpeg")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .context("cannot run ffmpeg (is it installed?)")?;
    if !out.status.success() {
        bail!(
            "ffmpeg failed: {}",
            tail(&String::from_utf8_lossy(&out.stderr), 600)
        );
    }
    Ok(())
}

fn tail(s: &str, n: usize) -> String {
    let s = s.trim();
    match s.char_indices().rev().nth(n) {
        Some((i, _)) => format!("…{}", &s[i..]),
        None => s.to_string(),
    }
}

// ───────────────────────────── running ffmpeg with progress ─────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub enum Progress {
    /// Output time reached, in seconds.
    Time(f64),
    End,
}

/// Parse one `-progress` key=value line.
pub fn parse_progress_line(line: &str) -> Option<Progress> {
    let (k, v) = line.trim().split_once('=')?;
    match k {
        "out_time_us" | "out_time_ms" => v
            .parse::<i64>()
            .ok()
            .filter(|t| *t >= 0)
            .map(|t| Progress::Time(t as f64 / 1e6)),
        "progress" if v == "end" => Some(Progress::End),
        _ => None,
    }
}

/// Media duration in seconds via ffprobe.
pub fn probe_duration(path: &Path) -> anyhow::Result<f64> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
            "-i",
        ])
        .arg(media_url(path))
        .output()
        .context("cannot run ffprobe (is ffmpeg installed?)")?;
    let txt = String::from_utf8_lossy(&out.stdout);
    txt.trim().parse::<f64>().with_context(|| {
        format!(
            "no duration: {}",
            tail(&String::from_utf8_lossy(&out.stderr), 300)
        )
    })
}

/// Run ffmpeg with `args` (which must include `-progress pipe:1`), reporting a fraction
/// 0..1 based on `duration`. Stops (and kills ffmpeg) when `cancel` is set.
pub fn run_with_progress(
    args: &[String],
    duration: f64,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(f64),
) -> anyhow::Result<()> {
    let mut child = Command::new("ffmpeg")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("cannot run ffmpeg (is it installed?)")?;
    let mut stderr = child.stderr.take().unwrap();
    let err_thread = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });
    let stdout = BufReader::new(child.stdout.take().unwrap());
    for line in stdout.lines() {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("cancelled");
        }
        match line.ok().as_deref().and_then(parse_progress_line) {
            Some(Progress::Time(t)) if duration > 0.0 => {
                on_progress((t / duration).clamp(0.0, 1.0))
            }
            Some(Progress::End) => on_progress(1.0),
            _ => {}
        }
    }
    let status = child.wait()?;
    let err = err_thread.join().unwrap_or_default();
    if cancel.load(Ordering::Relaxed) {
        bail!("cancelled");
    }
    if !status.success() {
        bail!("ffmpeg failed: {}", tail(&err, 600));
    }
    Ok(())
}

// ───────────────────────────── video thumbnails ─────────────────────────────

/// `count` timestamps evenly spread over `duration` (excluding the very start and end).
pub fn thumbnail_times(duration: f64, count: u32) -> Vec<f64> {
    (0..count)
        .map(|i| duration * (i as f64 + 1.0) / (count as f64 + 1.0))
        .collect()
}

/// ffmpeg args to grab one frame at `t` seconds, scaled to `width` (0 = original).
pub fn frame_args(input: &Path, t: f64, width: u32, output: &Path) -> Vec<String> {
    let mut a = vec![
        s("-hide_banner"),
        s("-nostdin"),
        s("-y"),
        s("-ss"),
        format!("{t:.3}"),
        s("-i"),
        media_url(input),
        s("-frames:v"),
        s("1"),
    ];
    if width > 0 {
        a.extend([s("-vf"), format!("scale={width}:-2")]);
    }
    a.push(media_url(output));
    a
}

/// `H:MM:SS` for ≥ 1 h, otherwise `MM:SS`.
pub fn format_timestamp(secs: f64) -> String {
    let t = secs.max(0.0) as u64;
    let (h, m, s) = (t / 3600, (t / 60) % 60, t % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Contact sheet canvas size in u64 (cannot overflow).
fn sheet_size(
    n: usize,
    columns: u32,
    frame: (u32, u32),
    spacing: u32,
    header_h: u32,
) -> (u64, u64) {
    let cols = columns.max(1).min(n.max(1) as u32) as u64;
    let rows = (n as u64).div_ceil(cols).max(1);
    let spacing = spacing as u64;
    (
        cols * frame.0 as u64 + (cols + 1) * spacing,
        header_h as u64 + rows * frame.1 as u64 + (rows + 1) * spacing,
    )
}

/// Canvas size and top-left frame positions of a contact sheet (values saturate at
/// `u32::MAX`; [`try_contact_sheet`] refuses such sizes).
pub fn sheet_layout(
    n: usize,
    columns: u32,
    frame: (u32, u32),
    spacing: u32,
    header_h: u32,
) -> ((u32, u32), Vec<(u32, u32)>) {
    let sat = |v: u64| v.min(u32::MAX as u64) as u32;
    let cols = columns.max(1).min(n.max(1) as u32) as u64;
    let (w, h) = sheet_size(n, columns, frame, spacing, header_h);
    let pos = (0..n as u64)
        .map(|i| {
            (
                sat(spacing as u64 + (i % cols) * (frame.0 as u64 + spacing as u64)),
                sat(header_h as u64
                    + spacing as u64
                    + (i / cols) * (frame.1 as u64 + spacing as u64)),
            )
        })
        .collect();
    ((sat(w), sat(h)), pos)
}

/// Build a contact sheet from frames with timestamps; `header` is drawn on top if given.
/// Returns a 1×1 image when the sheet would exceed the pixel budget (see
/// [`try_contact_sheet`]).
pub fn contact_sheet(
    frames: &[(RgbaImage, f64)],
    columns: u32,
    spacing: u32,
    header: Option<&str>,
) -> RgbaImage {
    try_contact_sheet(frames, columns, spacing, header)
        .unwrap_or_else(|_| RgbaImage::from_pixel(1, 1, Rgba([24, 24, 27, 255])))
}

/// Like [`contact_sheet`], failing when the sheet would exceed
/// [`super::effects::MAX_PIXELS`].
pub fn try_contact_sheet(
    frames: &[(RgbaImage, f64)],
    columns: u32,
    spacing: u32,
    header: Option<&str>,
) -> Result<RgbaImage, TooLarge> {
    let fw = frames.iter().map(|f| f.0.width()).max().unwrap_or(1);
    let fh = frames.iter().map(|f| f.0.height()).max().unwrap_or(1);
    let head =
        header.and_then(|t| render_text(t, "Sans", 15.0, [235, 235, 235, 255], [0, 0, 0, 0], 4, 0));
    let header_h = head
        .as_ref()
        .map(|h| h.height().saturating_add(spacing))
        .unwrap_or(0);
    let (sw, sh) = sheet_size(frames.len(), columns, (fw, fh), spacing, header_h);
    check_pixel_budget("Contact sheet", sw, sh)?;
    let ((w, h), pos) = sheet_layout(frames.len(), columns, (fw, fh), spacing, header_h);
    let mut out = RgbaImage::from_pixel(w, h, Rgba([24, 24, 27, 255]));
    if let Some(hd) = head {
        blend_over(&mut out, &hd, spacing as i64, spacing as i64, 1.0);
    }
    for ((img, t), (x, y)) in frames.iter().zip(pos) {
        blend_over(&mut out, img, x as i64, y as i64, 1.0);
        if let Some(label) = render_text(
            &format_timestamp(*t),
            "Sans Bold",
            13.0,
            [255, 255, 255, 255],
            [0, 0, 0, 160],
            4,
            3,
        ) {
            let lx = x as i64 + img.width() as i64 - label.width() as i64 - 4;
            let ly = y as i64 + img.height() as i64 - label.height() as i64 - 4;
            blend_over(&mut out, &label, lx, ly, 1.0);
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq)]
pub struct VideoThumbOptions {
    pub count: u32,
    /// Frame width (0 = original).
    pub width: u32,
    pub combine: bool,
    pub columns: u32,
    /// Keep the individual frame files when combining.
    pub keep_frames: bool,
    pub output_dir: PathBuf,
}

/// Every file [`make_video_thumbnails`] writes (frames first, then the sheet if combining),
/// including frames that are deleted again afterwards.
pub fn video_thumbnail_outputs(input: &Path, o: &VideoThumbOptions) -> Vec<PathBuf> {
    let stem = input.file_stem().unwrap_or_default().to_string_lossy();
    let mut v: Vec<PathBuf> = (1..=o.count.max(1))
        .map(|i| o.output_dir.join(format!("{stem}_{i:02}.png")))
        .collect();
    if o.combine {
        v.push(o.output_dir.join(format!("{stem}_sheet.png")));
    }
    v
}

/// Extract `count` frames (and optionally a contact sheet). Returns written files.
/// Existing files with the same names are overwritten; see [`video_thumbnail_outputs`].
pub fn make_video_thumbnails(
    input: &Path,
    o: &VideoThumbOptions,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(f64),
) -> anyhow::Result<Vec<PathBuf>> {
    let duration = probe_duration(input)?;
    std::fs::create_dir_all(&o.output_dir)?;
    let times = thumbnail_times(duration, o.count.max(1));
    let outputs = video_thumbnail_outputs(input, o);
    let mut files = Vec::new();
    for (i, t) in times.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            bail!("cancelled");
        }
        let p = outputs[i].clone();
        run_simple(&frame_args(input, *t, o.width, &p))?;
        files.push(p);
        on_progress((i + 1) as f64 / (times.len() + o.combine as usize) as f64);
    }
    if o.combine {
        let frames: Vec<(RgbaImage, f64)> = files
            .iter()
            .zip(&times)
            .filter_map(|(p, t)| image::open(p).ok().map(|i| (i.to_rgba8(), *t)))
            .collect();
        let name = input.file_name().unwrap_or_default().to_string_lossy();
        let header = format!(
            "{name}  ·  {}  ·  {} frames",
            format_timestamp(duration),
            frames.len()
        );
        let sheet = try_contact_sheet(&frames, o.columns, 8, Some(&header))?;
        let sp = outputs[times.len()].clone();
        sheet.save(&sp)?;
        if !o.keep_frames {
            for f in files.drain(..) {
                let _ = std::fs::remove_file(f);
            }
        }
        files.push(sp);
        on_progress(1.0);
    }
    Ok(files)
}

// ───────────────────────────── UI ─────────────────────────────

enum Msg {
    Progress(f64),
    Done(Result<Vec<PathBuf>, String>),
}

/// Shared window scaffolding: input row, options group, progress, start/cancel.
struct Shell {
    /// Weak: the window keeps the shell alive, not the other way round.
    window: glib::WeakRef<adw::ApplicationWindow>,
    input: adw::EntryRow,
    group: adw::PreferencesGroup,
    progress: gtk::ProgressBar,
    status: gtk::Label,
    start: gtk::Button,
    cancel: gtk::Button,
    /// Cancel flag of the running job, if any.
    job: RefCell<Option<Arc<AtomicBool>>>,
    /// Set while a job runs; shared with the input's change handler.
    busy: Rc<Cell<bool>>,
    /// ffmpeg is on PATH.
    ffmpeg: bool,
}

impl Shell {
    /// Start is usable when ffmpeg exists, an input is set and no job is running.
    fn update_start(&self) {
        self.start
            .set_sensitive(self.ffmpeg && !self.busy.get() && !self.input.text().trim().is_empty());
    }
}

impl Shell {
    fn cancel_job(&self) {
        if let Some(c) = self.job.borrow().as_ref() {
            c.store(true, Ordering::Relaxed);
        }
    }
}

fn shell(
    app: &impl IsA<gtk::Application>,
    title: &str,
    start_label: &str,
) -> (Shell, adw::ApplicationWindow) {
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title(title)
        .default_width(560)
        .default_height(600)
        .build();
    let input = adw::EntryRow::builder().title("Input file").build();
    let browse = gtk::Button::builder()
        .icon_name("document-open-symbolic")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    input.add_suffix(&browse);
    let group = adw::PreferencesGroup::new();
    group.add(&input);
    // Only shown once a job runs; idle "0 %" bars read as stuck work.
    let progress = gtk::ProgressBar::builder()
        .show_text(true)
        .visible(false)
        .build();
    let status = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .selectable(true)
        .css_classes(["dim-label"])
        .build();
    let start = gtk::Button::builder()
        .label(start_label)
        .css_classes(["suggested-action"])
        .sensitive(false)
        .build();
    let cancel = gtk::Button::builder()
        .label("Cancel")
        .visible(false)
        .build();
    let busy = Rc::new(Cell::new(false));
    let ffmpeg = which("ffmpeg").is_some();
    input.connect_changed(glib::clone!(
        #[weak]
        start,
        #[strong]
        busy,
        move |e| start.set_sensitive(ffmpeg && !busy.get() && !e.text().trim().is_empty())
    ));
    let header = adw::HeaderBar::new();
    header.pack_end(&start);
    header.pack_start(&cancel);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.append(&group);
    content.append(&progress);
    content.append(&status);
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&header);
    tv.set_content(Some(
        &gtk::ScrolledWindow::builder().child(&content).build(),
    ));
    window.set_content(Some(&tv));
    browse.connect_clicked(glib::clone!(
        #[weak]
        window,
        #[weak]
        input,
        move |_| {
            gtk::FileDialog::builder()
                .title("Choose video")
                .build()
                .open(Some(&window), gio::Cancellable::NONE, move |r| {
                    if let Some(p) = r.ok().and_then(|f| f.path()) {
                        input.set_text(&p.to_string_lossy());
                    }
                });
        }
    ));
    if !ffmpeg {
        status.set_text("ffmpeg was not found in PATH. Install ffmpeg to use this tool.");
    }
    let sh = Shell {
        window: window.downgrade(),
        input,
        group,
        progress,
        status,
        start,
        cancel,
        job: RefCell::new(None),
        busy,
        ffmpeg,
    };
    (sh, window)
}

/// Keep `sh` alive with its window and cancel a running job when the window closes.
fn attach_shell(win: &adw::ApplicationWindow, sh: Rc<Shell>) {
    let w = Rc::downgrade(&sh);
    win.connect_close_request(move |_| {
        if let Some(sh) = w.upgrade() {
            sh.cancel_job();
        }
        glib::Propagation::Proceed
    });
    win.connect_destroy(move |_| sh.cancel_job());
}

fn which(bin: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|p| {
        std::env::split_paths(&p)
            .map(|d| d.join(bin))
            .find(|p| p.is_file())
    })
}

fn spin_row(title: &str, subtitle: &str, min: f64, max: f64, v: f64) -> adw::SpinRow {
    let r = adw::SpinRow::builder()
        .title(title)
        .adjustment(&gtk::Adjustment::new(v, min, max, 1.0, 10.0, 0.0))
        .build();
    if !subtitle.is_empty() {
        r.set_subtitle(subtitle);
    }
    r.set_value(v);
    r
}

/// Run `go` right away when none of `paths` exists, otherwise only after the user agreed to
/// overwrite them.
fn confirm_overwrite(sh: &Shell, paths: &[PathBuf], go: impl FnOnce() + 'static) {
    let existing: Vec<&PathBuf> = paths.iter().filter(|p| p.exists()).collect();
    let Some(first) = existing.first() else {
        go();
        return;
    };
    let body = if existing.len() == 1 {
        format!("{} already exists.", first.display())
    } else {
        format!(
            "{} files already exist, for example {}.",
            existing.len(),
            first.display()
        )
    };
    let dlg = adw::AlertDialog::new(Some("Overwrite existing files?"), Some(&body));
    dlg.add_responses(&[("cancel", "Cancel"), ("overwrite", "Overwrite")]);
    dlg.set_response_appearance("overwrite", adw::ResponseAppearance::Destructive);
    dlg.set_default_response(Some("cancel"));
    dlg.set_close_response("cancel");
    let go = RefCell::new(Some(go));
    dlg.connect_response(None, move |_, r| {
        if r == "overwrite"
            && let Some(go) = go.borrow_mut().take()
        {
            go();
        }
    });
    dlg.present(sh.window.upgrade().as_ref());
}

/// Run `job` on a worker thread and drive the shell's progress / buttons.
fn run_job(
    sh: &Rc<Shell>,
    job: impl FnOnce(&AtomicBool, &dyn Fn(f64)) -> anyhow::Result<Vec<PathBuf>> + Send + 'static,
    done_msg: impl Fn(&[PathBuf]) -> String + 'static,
) {
    let cancel = Arc::new(AtomicBool::new(false));
    *sh.job.borrow_mut() = Some(cancel.clone());
    let (tx, rx) = async_channel::unbounded::<Msg>();
    sh.busy.set(true);
    sh.update_start();
    sh.cancel.set_visible(true);
    sh.progress.set_fraction(0.0);
    sh.progress.set_visible(true);
    sh.status.set_text("Working…");
    let c2 = cancel.clone();
    let handler = sh
        .cancel
        .connect_clicked(move |_| c2.store(true, Ordering::Relaxed));
    let c3 = cancel.clone();
    std::thread::spawn(move || {
        let tx2 = tx.clone();
        let r = job(&c3, &move |f| {
            let _ = tx2.send_blocking(Msg::Progress(f));
        });
        let _ = tx.send_blocking(Msg::Done(r.map_err(|e| e.to_string())));
    });
    let (cancel_btn, progress, status) =
        (sh.cancel.clone(), sh.progress.clone(), sh.status.clone());
    let w = Rc::downgrade(sh);
    glib::spawn_future_local(async move {
        while let Ok(m) = rx.recv().await {
            match m {
                Msg::Progress(f) => progress.set_fraction(f),
                Msg::Done(r) => {
                    match r {
                        Ok(files) => {
                            progress.set_fraction(1.0);
                            let msg = done_msg(&files);
                            status.set_text(&msg);
                            super::host::with(|h| (h.notify)("WaylandShot", &msg));
                        }
                        Err(e) => {
                            // A bar frozen at a partial value would look like stuck work.
                            progress.set_visible(false);
                            status.set_text(&format!("Failed: {e}"));
                        }
                    }
                    break;
                }
            }
        }
        cancel_btn.disconnect(handler);
        cancel_btn.set_visible(false);
        if let Some(sh) = w.upgrade() {
            sh.job.borrow_mut().take();
            sh.busy.set(false);
            sh.update_start();
        }
    });
}

/// Default output path for converting `input` to `f`.
fn default_output(input: &Path, f: VideoFormat) -> PathBuf {
    let mut out = input.with_extension(f.extension());
    if out == input {
        let stem = input.file_stem().unwrap_or_default().to_string_lossy();
        out = input.with_file_name(format!("{stem}-converted.{}", f.extension()));
    }
    out
}

/// Open the video converter window.
pub fn open_video_converter(app: &impl IsA<gtk::Application>, file: Option<PathBuf>) {
    let (sh, win) = shell(app, "Video converter", "Convert");
    let labels: Vec<&str> = VideoFormat::ALL.iter().map(|f| f.label()).collect();
    let format = adw::ComboRow::builder()
        .title("Output format")
        .model(&gtk::StringList::new(&labels))
        .build();
    let crf = spin_row("Quality (CRF)", "Lower is better quality", 0.0, 63.0, 0.0);
    super::zero_means(&crf, "Codec default");
    let fps = spin_row("Frame rate", "", 0.0, 240.0, 0.0);
    super::zero_means(&fps, "Keep");
    let width = spin_row("Width", "Height follows the aspect ratio", 0.0, 7680.0, 0.0);
    super::zero_means(&width, "Keep");
    let audio = adw::SwitchRow::builder()
        .title("Keep audio")
        .active(true)
        .build();
    let bitrate = spin_row("Audio bitrate (kbit/s)", "", 32.0, 512.0, 160.0);
    let output = adw::EntryRow::builder().title("Output file").build();
    for r in [
        format.upcast_ref::<gtk::Widget>(),
        crf.upcast_ref(),
        fps.upcast_ref(),
        width.upcast_ref(),
        audio.upcast_ref(),
        bitrate.upcast_ref(),
        output.upcast_ref(),
    ] {
        sh.group.add(r);
    }

    // The output path follows input / format until the user types their own.
    let output_edited = Rc::new(Cell::new(false));
    let filling = Rc::new(Cell::new(false));
    output.connect_changed(glib::clone!(
        #[strong]
        output_edited,
        #[strong]
        filling,
        move |e| {
            if !filling.get() {
                output_edited.set(!e.text().trim().is_empty());
            }
        }
    ));
    let update_output = Rc::new(glib::clone!(
        #[weak]
        format,
        #[weak]
        output,
        #[weak(rename_to = input)]
        sh.input,
        #[weak]
        crf,
        #[weak]
        fps,
        #[weak]
        width,
        #[weak]
        audio,
        #[weak]
        bitrate,
        move || {
            let f = VideoFormat::ALL[(format.selected() as usize).min(6)];
            let video = !f.is_audio();
            crf.set_visible(video && f != VideoFormat::Gif);
            fps.set_visible(video);
            width.set_visible(video);
            audio.set_visible(video && f != VideoFormat::Gif);
            bitrate.set_visible(f.is_audio() || (audio.is_active() && f != VideoFormat::Gif));
            let inp = PathBuf::from(input.text().trim());
            if inp.as_os_str().is_empty() || output_edited.get() {
                return;
            }
            filling.set(true);
            output.set_text(&default_output(&inp, f).to_string_lossy());
            filling.set(false);
        }
    ));
    let u = update_output.clone();
    format.connect_selected_notify(move |_| u());
    let u = update_output.clone();
    sh.input.connect_changed(move |_| u());
    let u = update_output.clone();
    audio.connect_active_notify(move |_| u());
    if let Some(f) = file {
        sh.input.set_text(&f.to_string_lossy());
    }
    update_output();

    let sh = Rc::new(sh);
    sh.start.connect_clicked(glib::clone!(
        #[weak]
        sh,
        move |_| {
            let input = PathBuf::from(sh.input.text().trim());
            let out = PathBuf::from(output.text().trim());
            if !input.is_file() || out.as_os_str().is_empty() {
                sh.status
                    .set_text("Choose an existing input file and an output path.");
                return;
            }
            if super::thumbnailer::is_same_file(&input, &out) {
                sh.status
                    .set_text("The output file must be different from the input file.");
                return;
            }
            let opts = ConvertOptions {
                format: VideoFormat::ALL[(format.selected() as usize).min(6)],
                crf: crf.value() as u32,
                fps: fps.value() as u32,
                width: width.value() as u32,
                audio: audio.is_active(),
                audio_bitrate: bitrate.value() as u32,
            };
            let w = Rc::downgrade(&sh);
            let targets = [out.clone()];
            confirm_overwrite(&sh, &targets, move || {
                let Some(sh) = w.upgrade() else { return };
                run_job(
                    &sh,
                    move |cancel, progress| {
                        let duration = probe_duration(&input).unwrap_or(0.0);
                        run_with_progress(
                            &convert_args(&input, &out, &opts),
                            duration,
                            cancel,
                            progress,
                        )?;
                        Ok(vec![out])
                    },
                    |f| {
                        format!(
                            "Saved {}",
                            f.first()
                                .map(|p| p.display().to_string())
                                .unwrap_or_default()
                        )
                    },
                );
            });
        }
    ));
    attach_shell(&win, sh);
    win.present();
}

/// Open the video thumbnailer window.
pub fn open_video_thumbnailer(app: &impl IsA<gtk::Application>, file: Option<PathBuf>) {
    let (sh, win) = shell(app, "Video thumbnailer", "Create");
    let count = spin_row("Screenshots", "Taken at even intervals", 1.0, 200.0, 9.0);
    let width = spin_row("Frame width", "", 0.0, 7680.0, 480.0);
    super::zero_means(&width, "Original");
    let combine = adw::SwitchRow::builder()
        .title("Combine into contact sheet")
        .subtitle("With timestamps")
        .active(true)
        .build();
    let columns = spin_row("Columns", "", 1.0, 20.0, 3.0);
    let keep = adw::SwitchRow::builder()
        .title("Keep individual frames")
        .build();
    let outdir = adw::EntryRow::builder().title("Output folder").build();
    let browse = gtk::Button::builder()
        .icon_name("folder-open-symbolic")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    outdir.add_suffix(&browse);
    for r in [
        count.upcast_ref::<gtk::Widget>(),
        width.upcast_ref(),
        combine.upcast_ref(),
        columns.upcast_ref(),
        keep.upcast_ref(),
        outdir.upcast_ref(),
    ] {
        sh.group.add(r);
    }
    combine
        .bind_property("active", &columns, "visible")
        .sync_create()
        .build();
    combine
        .bind_property("active", &keep, "visible")
        .sync_create()
        .build();
    sh.input.connect_changed(glib::clone!(
        #[weak]
        outdir,
        move |e| {
            let p = PathBuf::from(e.text().trim());
            if let Some(parent) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
                let stem = p.file_stem().unwrap_or_default().to_string_lossy();
                outdir.set_text(&parent.join(format!("{stem}_thumbnails")).to_string_lossy());
            }
        }
    ));
    browse.connect_clicked(glib::clone!(
        #[weak]
        win,
        #[weak]
        outdir,
        move |_| {
            gtk::FileDialog::builder()
                .title("Output folder")
                .build()
                .select_folder(Some(&win), gio::Cancellable::NONE, move |r| {
                    if let Some(p) = r.ok().and_then(|f| f.path()) {
                        outdir.set_text(&p.to_string_lossy());
                    }
                });
        }
    ));
    if let Some(f) = file {
        sh.input.set_text(&f.to_string_lossy());
    }
    let sh = Rc::new(sh);
    sh.start.connect_clicked(glib::clone!(
        #[weak]
        sh,
        move |_| {
            let input = PathBuf::from(sh.input.text().trim());
            if !input.is_file() {
                sh.status.set_text("Choose an existing input file.");
                return;
            }
            let opts = VideoThumbOptions {
                count: count.value() as u32,
                width: width.value() as u32,
                combine: combine.is_active(),
                columns: columns.value() as u32,
                keep_frames: keep.is_active(),
                output_dir: PathBuf::from(outdir.text().trim()),
            };
            let outputs = video_thumbnail_outputs(&input, &opts);
            let w = Rc::downgrade(&sh);
            confirm_overwrite(&sh, &outputs, move || {
                let Some(sh) = w.upgrade() else { return };
                run_job(
                    &sh,
                    move |cancel, progress| make_video_thumbnails(&input, &opts, cancel, progress),
                    |f| {
                        format!(
                            "Created {} file(s) in {}",
                            f.len(),
                            f.first()
                                .and_then(|p| p.parent())
                                .map(|p| p.display().to_string())
                                .unwrap_or_default()
                        )
                    },
                );
            });
        }
    ));
    attach_shell(&win, sh);
    win.present();
}

#[cfg(test)]
mod tests {
    #[test]
    fn crop_filter_scales_and_clamps() {
        assert_eq!(
            crop_filter((100, 50, 401, 301), (1600, 900), (1600, 900)),
            "crop=400:300:100:50"
        );
        // HiDPI: video has twice the logical size.
        assert_eq!(
            crop_filter((100, 50, 400, 300), (1600, 900), (3200, 1800)),
            "crop=800:600:200:100"
        );
        // Region sticking out of the frame is clamped.
        assert_eq!(
            crop_filter((1500, 800, 400, 300), (1600, 900), (1600, 900)),
            "crop=100:100:1500:800"
        );
    }

    use super::*;

    fn joined(a: &[String]) -> String {
        a.join(" ")
    }

    #[test]
    fn x264_args() {
        let o = ConvertOptions {
            fps: 30,
            width: 1280,
            ..Default::default()
        };
        let a = convert_args(Path::new("/v/in.mkv"), Path::new("/v/out.mp4"), &o);
        let j = joined(&a);
        assert!(j.starts_with("-hide_banner -nostdin -y -i file:/v/in.mkv"));
        assert!(j.contains("-vf fps=30,scale=1280:-2"));
        assert!(j.contains("-c:v libx264") && j.contains("-crf 23"));
        assert!(j.contains("-c:a aac -b:a 160k"));
        assert!(j.ends_with("-progress pipe:1 -nostats file:/v/out.mp4"));
    }

    #[test]
    fn media_urls_are_absolute_files() {
        assert_eq!(media_url(Path::new("/a/b.mp4")), "file:/a/b.mp4");
        let cwd = std::env::current_dir().unwrap();
        // option-like and protocol-like relative names stay plain files
        assert_eq!(
            media_url(Path::new("-y.mp4")),
            format!("file:{}", cwd.join("-y.mp4").display())
        );
        assert_eq!(
            media_url(Path::new("concat:a.mp4|b.mp4")),
            format!("file:{}", cwd.join("concat:a.mp4|b.mp4").display())
        );
    }

    #[test]
    fn crop_filter_tiny_video_does_not_panic() {
        assert_eq!(
            crop_filter((0, 0, 10, 10), (10, 10), (1, 1)),
            "crop=2:2:0:0"
        );
        assert_eq!(
            crop_filter((5, 5, 10, 10), (10, 10), (0, 0)),
            "crop=2:2:0:0"
        );
    }

    #[test]
    fn thumbnail_output_names() {
        let o = VideoThumbOptions {
            count: 2,
            width: 0,
            combine: true,
            columns: 2,
            keep_frames: false,
            output_dir: PathBuf::from("/out"),
        };
        assert_eq!(
            video_thumbnail_outputs(Path::new("/v/clip.mp4"), &o),
            vec![
                PathBuf::from("/out/clip_01.png"),
                PathBuf::from("/out/clip_02.png"),
                PathBuf::from("/out/clip_sheet.png"),
            ]
        );
    }

    #[test]
    fn contact_sheet_budget() {
        // 200 frames of 7680 px in 20 columns would be gigapixels
        assert!(sheet_size(200, 20, (7680, 4320), 8, 0).0 > u32::MAX as u64 / 100_000);
        let ((w, _), _) = sheet_layout(200, 20, (u32::MAX / 2, 10), 8, 0);
        assert_eq!(w, u32::MAX);
        let (w, h) = sheet_size(200, 20, (7680, 4320), 8, 0);
        assert!(check_pixel_budget("sheet", w, h).is_err());
        let small = [(RgbaImage::new(4, 4), 0.0), (RgbaImage::new(4, 4), 1.0)];
        assert!(try_contact_sheet(&small, 2, 1, None).is_ok());
    }

    #[test]
    fn other_formats() {
        let mk = |format, audio| {
            convert_args(
                Path::new("i"),
                Path::new("o"),
                &ConvertOptions {
                    format,
                    audio,
                    crf: 30,
                    ..Default::default()
                },
            )
        };
        let j = joined(&mk(VideoFormat::WebmVp9, false));
        assert!(j.contains("libvpx-vp9 -crf 30 -b:v 0") && j.contains("-an") && !j.contains("-vf"));
        assert!(joined(&mk(VideoFormat::WebmAv1, true)).contains("-c:a libopus"));
        assert!(joined(&mk(VideoFormat::Mp4H265, true)).contains("libx265"));
        let g = joined(&mk(VideoFormat::Gif, true));
        assert!(g.contains("palettegen") && g.contains("paletteuse") && !g.contains("-c:a"));
        let m = joined(&mk(VideoFormat::Mp3, true));
        assert!(m.contains("-vn -c:a libmp3lame -b:a 160k"));
        assert!(joined(&mk(VideoFormat::Ogg, true)).contains("libvorbis"));
    }

    #[test]
    fn gif_two_pass_args() {
        let p = joined(&gif_palette_args(
            Path::new("/t/a.mp4"),
            Path::new("/t/p.png"),
            15,
            640,
        ));
        assert_eq!(
            p,
            "-hide_banner -nostdin -y -i file:/t/a.mp4 -vf fps=15,scale=min(iw\\,640):-1:flags=lanczos,palettegen=stats_mode=diff file:/t/p.png"
        );
        let e = joined(&gif_encode_args(
            Path::new("/t/a.mp4"),
            Path::new("/t/p.png"),
            Path::new("/t/o.gif"),
            15,
            0,
        ));
        assert!(e.contains(
            "-i file:/t/a.mp4 -i file:/t/p.png -lavfi [0:v]fps=15[x];[x][1:v]paletteuse"
        ));
        let e = joined(&gif_encode_args(
            Path::new("/t/a.mp4"),
            Path::new("/t/p.png"),
            Path::new("/t/o.gif"),
            0,
            0,
        ));
        assert!(e.contains("-lavfi [0:v][1:v]paletteuse"));
    }

    #[test]
    fn progress_parsing() {
        assert_eq!(
            parse_progress_line("out_time_us=1500000"),
            Some(Progress::Time(1.5))
        );
        assert_eq!(parse_progress_line("out_time_us=N/A"), None);
        assert_eq!(parse_progress_line("progress=end"), Some(Progress::End));
        assert_eq!(parse_progress_line("progress=continue"), None);
        assert_eq!(parse_progress_line("frame=12"), None);
    }

    #[test]
    fn thumbs_math() {
        assert_eq!(thumbnail_times(100.0, 4), vec![20.0, 40.0, 60.0, 80.0]);
        assert_eq!(format_timestamp(65.9), "01:05");
        assert_eq!(format_timestamp(3725.0), "1:02:05");
        let ((w, h), pos) = sheet_layout(5, 3, (100, 50), 10, 20);
        assert_eq!((w, h), (340, 150));
        assert_eq!(pos[0], (10, 30));
        assert_eq!(pos[4], (120, 90));
        let a = joined(&frame_args(
            Path::new("/t/v.mp4"),
            12.5,
            320,
            Path::new("/t/f.png"),
        ));
        assert_eq!(
            a,
            "-hide_banner -nostdin -y -ss 12.500 -i file:/t/v.mp4 -frames:v 1 -vf scale=320:-2 file:/t/f.png"
        );
        let sheet = contact_sheet(
            &[(RgbaImage::new(40, 30), 1.0), (RgbaImage::new(40, 30), 2.0)],
            2,
            4,
            None,
        );
        assert_eq!(sheet.dimensions(), (92, 38));
    }

    /// End-to-end with a synthetic clip (skipped when ffmpeg is missing).
    #[test]
    fn ffmpeg_end_to_end() {
        if which("ffmpeg").is_none() || which("ffprobe").is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("ws-video-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let clip = dir.join("clip.mp4");
        run_simple(&[
            s("-y"),
            s("-f"),
            s("lavfi"),
            s("-i"),
            s("testsrc=duration=2:size=160x120:rate=10"),
            s("-pix_fmt"),
            s("yuv420p"),
            clip.to_string_lossy().into_owned(),
        ])
        .unwrap();
        assert!((probe_duration(&clip).unwrap() - 2.0).abs() < 0.2);
        let gif = dir.join("o.gif");
        gif_from_video(&clip, &gif, 5, 80).unwrap();
        assert_eq!(image::open(&gif).unwrap().width(), 80);
        let webm = dir.join("o.webm");
        let mut last = 0.0;
        let opts = ConvertOptions {
            format: VideoFormat::WebmVp9,
            audio: false,
            ..Default::default()
        };
        run_with_progress(
            &convert_args(&clip, &webm, &opts),
            2.0,
            &AtomicBool::new(false),
            |f| last = f,
        )
        .unwrap();
        assert!(webm.is_file() && last > 0.9);
        let o = VideoThumbOptions {
            count: 3,
            width: 80,
            combine: true,
            columns: 3,
            keep_frames: false,
            output_dir: dir.join("th"),
        };
        let files = make_video_thumbnails(&clip, &o, &AtomicBool::new(false), |_| {}).unwrap();
        assert_eq!(files.len(), 1);
        assert!(image::open(&files[0]).unwrap().width() > 240);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

//! Compositor integration: window lists, focused output, cursor position.
//! Hyprland is spoken to natively over its IPC socket; Sway/i3-compatible compositors via
//! `swaymsg`, niri via `niri msg`.

use super::{OutputInfo, Rect};
use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compositor {
    Hyprland,
    Sway,
    Niri,
    Kde,
    Gnome,
    /// Some other wlroots compositor (river, wayfire, labwc, …).
    Wlroots,
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WindowInfo {
    pub title: String,
    /// App id / window class (used for `%pn`).
    pub class: String,
    pub rect: Rect,
    pub pid: i64,
    pub floating: bool,
}

impl Compositor {
    pub fn detect() -> Compositor {
        let env = |k: &str| std::env::var(k).unwrap_or_default();
        if !env("HYPRLAND_INSTANCE_SIGNATURE").is_empty() {
            return Compositor::Hyprland;
        }
        if !env("SWAYSOCK").is_empty() {
            return Compositor::Sway;
        }
        if !env("NIRI_SOCKET").is_empty() {
            return Compositor::Niri;
        }
        let desktop = env("XDG_CURRENT_DESKTOP").to_ascii_lowercase();
        if desktop.contains("kde") {
            Compositor::Kde
        } else if desktop.contains("gnome") || desktop.contains("unity") {
            Compositor::Gnome
        } else if [
            "river", "wayfire", "labwc", "hyprland", "sway", "dwl", "cosmic",
        ]
        .iter()
        .any(|d| desktop.contains(d))
        {
            Compositor::Wlroots
        } else {
            Compositor::Unknown
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Compositor::Hyprland => "Hyprland",
            Compositor::Sway => "Sway",
            Compositor::Niri => "niri",
            Compositor::Kde => "KDE Plasma",
            Compositor::Gnome => "GNOME",
            Compositor::Wlroots => "wlroots",
            Compositor::Unknown => "unknown",
        }
    }

    pub fn supports_wlr_screencopy(self) -> bool {
        matches!(
            self,
            Compositor::Hyprland
                | Compositor::Sway
                | Compositor::Niri
                | Compositor::Wlroots
                | Compositor::Unknown
        )
    }

    pub fn outputs(self) -> Result<Vec<OutputInfo>> {
        match self {
            Compositor::Hyprland => {
                let v = hyprctl("j/monitors")?;
                Ok(v.as_array()
                    .into_iter()
                    .flatten()
                    .filter(|m| !m["disabled"].as_bool().unwrap_or(false))
                    .map(|m| {
                        let scale = m["scale"].as_f64().unwrap_or(1.0);
                        let transform = m["transform"].as_i64().unwrap_or(0);
                        let (pw, ph) = (
                            m["width"].as_f64().unwrap_or(0.0),
                            m["height"].as_f64().unwrap_or(0.0),
                        );
                        let (pw, ph) = if transform % 2 == 1 {
                            (ph, pw)
                        } else {
                            (pw, ph)
                        };
                        OutputInfo {
                            name: m["name"].as_str().unwrap_or_default().into(),
                            description: m["description"].as_str().unwrap_or_default().into(),
                            rect: Rect::new(
                                m["x"].as_i64().unwrap_or(0) as i32,
                                m["y"].as_i64().unwrap_or(0) as i32,
                                (pw / scale).round() as i32,
                                (ph / scale).round() as i32,
                            ),
                            scale,
                        }
                    })
                    .collect())
            }
            Compositor::Sway => {
                let v = swaymsg("get_outputs")?;
                Ok(v.as_array()
                    .into_iter()
                    .flatten()
                    .filter(|o| o["active"].as_bool().unwrap_or(false))
                    .map(|o| OutputInfo {
                        name: o["name"].as_str().unwrap_or_default().into(),
                        description: format!(
                            "{} {}",
                            o["make"].as_str().unwrap_or(""),
                            o["model"].as_str().unwrap_or("")
                        ),
                        rect: json_rect(&o["rect"]),
                        scale: o["scale"].as_f64().unwrap_or(1.0),
                    })
                    .collect())
            }
            Compositor::Niri => Ok(niri_outputs(&niri("outputs")?)),
            _ => bail!("no IPC outputs"),
        }
    }

    pub fn focused_output(self) -> Option<String> {
        match self {
            Compositor::Hyprland => {
                let v = hyprctl("j/monitors").ok()?;
                v.as_array()?
                    .iter()
                    .find(|m| m["focused"].as_bool() == Some(true))
                    .and_then(|m| m["name"].as_str().map(String::from))
            }
            Compositor::Sway => {
                let v = swaymsg("get_outputs").ok()?;
                v.as_array()?
                    .iter()
                    .find(|m| m["focused"].as_bool() == Some(true))
                    .and_then(|m| m["name"].as_str().map(String::from))
            }
            Compositor::Niri => {
                let v = niri("focused-output").ok()?;
                v["name"].as_str().map(String::from)
            }
            _ => None,
        }
    }

    pub fn cursor_position(self) -> Option<(f64, f64)> {
        match self {
            Compositor::Hyprland => {
                let v = hyprctl("j/cursorpos").ok()?;
                Some((v["x"].as_f64()?, v["y"].as_f64()?))
            }
            _ => None,
        }
    }

    pub fn active_window(self) -> Option<WindowInfo> {
        match self {
            Compositor::Hyprland => {
                let v = hyprctl("j/activewindow").ok()?;
                hypr_window(&v)
            }
            Compositor::Sway => {
                let tree = swaymsg("get_tree").ok()?;
                let mut out = Vec::new();
                sway_windows(&tree, &mut out, true);
                out.into_iter().next()
            }
            Compositor::Niri => {
                let outputs = niri_outputs(&niri("outputs").ok()?);
                let workspaces = niri("workspaces").ok()?;
                niri_window(&niri("focused-window").ok()?, &workspaces, &outputs)
            }
            _ => None,
        }
    }

    /// Visible windows, topmost first (for window detection in the region selector).
    pub fn windows(self) -> Vec<WindowInfo> {
        match self {
            Compositor::Hyprland => hypr_visible_windows().unwrap_or_default(),
            Compositor::Sway => {
                let Ok(tree) = swaymsg("get_tree") else {
                    return Vec::new();
                };
                let mut out = Vec::new();
                sway_windows(&tree, &mut out, false);
                // Floating windows are above tiled ones.
                out.sort_by_key(|w| !w.floating);
                out
            }
            Compositor::Niri => {
                let (Ok(outputs), Ok(workspaces), Ok(windows)) =
                    (niri("outputs"), niri("workspaces"), niri("windows"))
                else {
                    return Vec::new();
                };
                niri_visible_windows(&windows, &workspaces, &niri_outputs(&outputs))
            }
            _ => Vec::new(),
        }
    }
}

fn json_rect(v: &Value) -> Rect {
    Rect::new(
        v["x"].as_i64().unwrap_or(0) as i32,
        v["y"].as_i64().unwrap_or(0) as i32,
        v["width"].as_i64().unwrap_or(0) as i32,
        v["height"].as_i64().unwrap_or(0) as i32,
    )
}

// ---------------------------------------------------------------------------------------------
// Hyprland
// ---------------------------------------------------------------------------------------------

fn hypr_socket() -> Result<PathBuf> {
    let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").context("not running under Hyprland")?;
    let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let p = PathBuf::from(&runtime)
        .join("hypr")
        .join(&sig)
        .join(".socket.sock");
    if p.exists() {
        return Ok(p);
    }
    Ok(PathBuf::from("/tmp/hypr").join(sig).join(".socket.sock"))
}

/// Send a raw request ("j/clients", "dispatch …") to Hyprland and return the reply.
pub fn hypr_request(req: &str) -> Result<String> {
    let mut s = UnixStream::connect(hypr_socket()?).context("connecting to Hyprland socket")?;
    s.write_all(req.as_bytes())?;
    let mut out = String::new();
    s.read_to_string(&mut out)?;
    Ok(out)
}

fn hyprctl(req: &str) -> Result<Value> {
    let text = hypr_request(req)?;
    serde_json::from_str(&text).map_err(|e| anyhow!("bad Hyprland reply to {req}: {e}"))
}

fn hypr_window(v: &Value) -> Option<WindowInfo> {
    let at = v["at"].as_array()?;
    let size = v["size"].as_array()?;
    Some(WindowInfo {
        title: v["title"].as_str().unwrap_or_default().into(),
        class: v["class"].as_str().unwrap_or_default().into(),
        rect: Rect::new(
            at.first()?.as_i64()? as i32,
            at.get(1)?.as_i64()? as i32,
            size.first()?.as_i64()? as i32,
            size.get(1)?.as_i64()? as i32,
        ),
        pid: v["pid"].as_i64().unwrap_or(0),
        floating: v["floating"].as_bool().unwrap_or(false),
    })
}

fn hypr_visible_windows() -> Result<Vec<WindowInfo>> {
    let monitors = hyprctl("j/monitors")?;
    let mut active_ws: Vec<i64> = Vec::new();
    for m in monitors.as_array().into_iter().flatten() {
        if let Some(id) = m["activeWorkspace"]["id"].as_i64() {
            active_ws.push(id);
        }
        if let Some(id) = m["specialWorkspace"]["id"].as_i64()
            && id != 0
        {
            active_ws.push(id);
        }
    }
    let clients = hyprctl("j/clients")?;
    let mut list: Vec<(bool, i64, WindowInfo)> = clients
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| {
            c["mapped"].as_bool().unwrap_or(true) && !c["hidden"].as_bool().unwrap_or(false)
        })
        .filter(|c| {
            c["workspace"]["id"]
                .as_i64()
                .is_some_and(|id| active_ws.contains(&id))
        })
        .filter_map(|c| {
            let w = hypr_window(c)?;
            let special = c["workspace"]["id"].as_i64().unwrap_or(0) < 0;
            Some((
                special || c["floating"].as_bool().unwrap_or(false),
                c["focusHistoryID"].as_i64().unwrap_or(99),
                w,
            ))
        })
        .collect();
    // Floating/special first, then by focus history (most recently focused on top).
    list.sort_by_key(|(floating, focus, _)| (!*floating, *focus));
    Ok(list.into_iter().map(|(_, _, w)| w).collect())
}

// ---------------------------------------------------------------------------------------------
// Sway / niri
// ---------------------------------------------------------------------------------------------

fn swaymsg(kind: &str) -> Result<Value> {
    let out = Command::new("swaymsg")
        .args(["-r", "-t", kind])
        .output()
        .context("running swaymsg")?;
    Ok(serde_json::from_slice(&out.stdout)?)
}

fn niri(cmd: &str) -> Result<Value> {
    let out = Command::new("niri")
        .args(["msg", "-j", cmd])
        .output()
        .context("running niri msg")?;
    Ok(serde_json::from_slice(&out.stdout)?)
}

/// niri does not report where tiled windows are on screen, so the focused window is captured by
/// niri itself (`screenshot-window`, which puts a PNG on the clipboard) and read back.
pub fn niri_capture_focused_window(cursor: bool) -> Result<(image::RgbaImage, WindowInfo)> {
    let focused = niri("focused-window")?;
    if focused.is_null() {
        bail!("No focused window");
    }
    let read_clipboard = || -> Option<Vec<u8>> {
        let out = Command::new("wl-paste")
            .args(["--no-newline", "--type", "image/png"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        (out.status.success() && !out.stdout.is_empty()).then_some(out.stdout)
    };
    let before = read_clipboard();
    let status = Command::new("niri")
        .args([
            "msg",
            "action",
            "screenshot-window",
            "--write-to-disk",
            "false",
        ])
        .args(["--show-pointer", if cursor { "true" } else { "false" }])
        .status()
        .context("running niri msg action screenshot-window")?;
    if !status.success() {
        bail!("niri screenshot-window failed");
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let png = loop {
        if let Some(data) = read_clipboard()
            && Some(&data) != before.as_ref()
        {
            break data;
        }
        if std::time::Instant::now() > deadline {
            bail!("niri did not deliver the window screenshot (is wl-clipboard installed?)");
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let img = image::load_from_memory(&png)?.to_rgba8();
    let info = WindowInfo {
        title: focused["title"].as_str().unwrap_or_default().into(),
        class: focused["app_id"].as_str().unwrap_or_default().into(),
        rect: Rect::new(0, 0, img.width() as i32, img.height() as i32),
        pid: focused["pid"].as_i64().unwrap_or(0),
        floating: focused["is_floating"].as_bool().unwrap_or(false),
    };
    Ok((img, info))
}

/// `niri msg -j outputs` (an object keyed by connector name) → enabled outputs.
fn niri_outputs(v: &Value) -> Vec<OutputInfo> {
    let mut out: Vec<OutputInfo> = v
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, o)| {
            let l = o.get("logical").filter(|l| !l.is_null())?;
            Some(OutputInfo {
                name: name.clone(),
                description: format!(
                    "{} {}",
                    o["make"].as_str().unwrap_or(""),
                    o["model"].as_str().unwrap_or("")
                ),
                rect: json_rect(l),
                scale: l["scale"].as_f64().unwrap_or(1.0),
            })
        })
        .collect();
    out.sort_by_key(|o| (o.rect.x, o.rect.y));
    out
}

fn pair(v: &Value) -> Option<(f64, f64)> {
    Some((v.get(0)?.as_f64()?, v.get(1)?.as_f64()?))
}

/// Screen rectangle of a niri window (niri ≥ 25.05 reports `layout` in its IPC). Windows on
/// inactive workspaces or scrolled out of view have no `tile_pos_in_workspace_view`.
fn niri_window(w: &Value, workspaces: &Value, outputs: &[OutputInfo]) -> Option<WindowInfo> {
    let layout = &w["layout"];
    let (tx, ty) = pair(&layout["tile_pos_in_workspace_view"])?;
    let (ox, oy) = pair(&layout["window_offset_in_tile"]).unwrap_or((0.0, 0.0));
    let (ww, wh) = pair(&layout["window_size"])?;
    let ws_id = w["workspace_id"].as_u64()?;
    let ws = workspaces
        .as_array()?
        .iter()
        .find(|ws| ws["id"].as_u64() == Some(ws_id))?;
    let output = outputs
        .iter()
        .find(|o| Some(o.name.as_str()) == ws["output"].as_str())?;
    Some(WindowInfo {
        title: w["title"].as_str().unwrap_or_default().into(),
        class: w["app_id"].as_str().unwrap_or_default().into(),
        rect: Rect::new(
            output.rect.x + (tx + ox).round() as i32,
            output.rect.y + (ty + oy).round() as i32,
            ww.round() as i32,
            wh.round() as i32,
        ),
        pid: w["pid"].as_i64().unwrap_or(0),
        floating: w["is_floating"].as_bool().unwrap_or(false),
    })
}

/// Windows on the active workspace of each output; floating and focused windows first.
fn niri_visible_windows(
    windows: &Value,
    workspaces: &Value,
    outputs: &[OutputInfo],
) -> Vec<WindowInfo> {
    let active: Vec<u64> = workspaces
        .as_array()
        .into_iter()
        .flatten()
        .filter(|ws| ws["is_active"].as_bool() == Some(true))
        .filter_map(|ws| ws["id"].as_u64())
        .collect();
    let mut list: Vec<(bool, WindowInfo)> = windows
        .as_array()
        .into_iter()
        .flatten()
        .filter(|w| {
            w["workspace_id"]
                .as_u64()
                .is_some_and(|id| active.contains(&id))
        })
        .filter_map(|w| {
            let focused = w["is_focused"].as_bool() == Some(true);
            niri_window(w, workspaces, outputs).map(|info| (focused, info))
        })
        .collect();
    list.sort_by_key(|(focused, w)| (!w.floating, !*focused));
    list.into_iter().map(|(_, w)| w).collect()
}

fn sway_windows(node: &Value, out: &mut Vec<WindowInfo>, focused_only: bool) {
    let is_window = node["type"] == "con" || node["type"] == "floating_con";
    if is_window && (node["pid"].is_number()) && node["visible"].as_bool().unwrap_or(false) {
        let rect = json_rect(&node["rect"]);
        let deco = json_rect(&node["deco_rect"]);
        let mut r = rect;
        // Include the title bar like ShareX includes window decorations.
        r.y -= deco.h;
        r.h += deco.h;
        let w = WindowInfo {
            title: node["name"].as_str().unwrap_or_default().into(),
            class: node["app_id"]
                .as_str()
                .or(node["window_properties"]["class"].as_str())
                .unwrap_or_default()
                .into(),
            rect: r,
            pid: node["pid"].as_i64().unwrap_or(0),
            floating: node["type"] == "floating_con",
        };
        if !focused_only || node["focused"].as_bool() == Some(true) {
            out.push(w);
        }
    }
    for key in ["floating_nodes", "nodes"] {
        for child in node[key].as_array().into_iter().flatten() {
            sway_windows(child, out, focused_only);
        }
    }
}

#[cfg(test)]
mod niri_tests {
    use super::*;

    fn sample() -> (Value, Value, Value) {
        let outputs = serde_json::json!({
            "DP-1": {"name": "DP-1", "make": "Dell", "model": "U2720Q",
                     "logical": {"x": 0, "y": 0, "width": 2560, "height": 1440, "scale": 1.5, "transform": "Normal"}},
            "HDMI-A-1": {"name": "HDMI-A-1", "make": "LG", "model": "TV",
                         "logical": {"x": 2560, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "transform": "Normal"}},
            "eDP-1": {"name": "eDP-1", "make": "BOE", "model": "x", "logical": null}
        });
        let workspaces = serde_json::json!([
            {"id": 1, "idx": 1, "output": "DP-1", "is_active": true, "is_focused": false},
            {"id": 2, "idx": 1, "output": "HDMI-A-1", "is_active": true, "is_focused": true},
            {"id": 3, "idx": 2, "output": "HDMI-A-1", "is_active": false, "is_focused": false}
        ]);
        let windows = serde_json::json!([
            {"id": 10, "title": "Editor", "app_id": "code", "pid": 100, "workspace_id": 2,
             "is_focused": true, "is_floating": false,
             "layout": {"pos_in_scrolling_layout": [1, 1], "tile_size": [960.0, 1040.0],
                        "window_size": [956, 1036], "tile_pos_in_workspace_view": [16.0, 20.0],
                        "window_offset_in_tile": [2.0, 2.0]}},
            {"id": 11, "title": "Hidden", "app_id": "x", "pid": 101, "workspace_id": 3,
             "is_focused": false, "is_floating": false,
             "layout": {"window_size": [800, 600], "tile_pos_in_workspace_view": [0.0, 0.0],
                        "window_offset_in_tile": [0.0, 0.0]}},
            {"id": 12, "title": "Off-screen column", "app_id": "y", "pid": 102, "workspace_id": 1,
             "is_focused": false, "is_floating": false,
             "layout": {"window_size": [800, 600], "tile_pos_in_workspace_view": null,
                        "window_offset_in_tile": [0.0, 0.0]}},
            {"id": 13, "title": "Float", "app_id": "pavucontrol", "pid": 103, "workspace_id": 1,
             "is_focused": false, "is_floating": true,
             "layout": {"window_size": [600, 400], "tile_pos_in_workspace_view": [100.5, 200.0],
                        "window_offset_in_tile": [0.0, 0.0]}}
        ]);
        (outputs, workspaces, windows)
    }

    #[test]
    fn outputs_skip_disabled_and_sort() {
        let (o, _, _) = sample();
        let outs = niri_outputs(&o);
        assert_eq!(outs.len(), 2);
        assert_eq!(outs[0].name, "DP-1");
        assert_eq!(outs[0].rect, Rect::new(0, 0, 2560, 1440));
        assert_eq!(outs[0].scale, 1.5);
        assert_eq!(outs[1].rect, Rect::new(2560, 0, 1920, 1080));
    }

    #[test]
    fn focused_window_in_global_coordinates() {
        let (o, ws, w) = sample();
        let outs = niri_outputs(&o);
        let win = niri_window(&w[0], &ws, &outs).unwrap();
        assert_eq!(win.rect, Rect::new(2560 + 18, 22, 956, 1036));
        assert_eq!(win.class, "code");
        assert_eq!(win.pid, 100);
    }

    #[test]
    fn visible_windows_only_active_and_on_screen() {
        let (o, ws, w) = sample();
        let list = niri_visible_windows(&w, &ws, &niri_outputs(&o));
        let titles: Vec<_> = list.iter().map(|w| w.title.as_str()).collect();
        assert_eq!(titles, ["Float", "Editor"]);
        assert_eq!(list[0].rect, Rect::new(101, 200, 600, 400));
    }
}

#[cfg(test)]
mod sway_tests {
    use super::*;

    #[test]
    fn tree_windows_with_title_bar_and_focus() {
        let tree = serde_json::json!({
            "type": "root", "nodes": [{
                "type": "output", "name": "DP-1", "nodes": [{
                    "type": "workspace", "name": "1",
                    "nodes": [
                        {"type": "con", "pid": 1, "visible": true, "focused": true, "name": "term",
                         "app_id": "foot", "rect": {"x": 0, "y": 30, "width": 800, "height": 570},
                         "deco_rect": {"x": 0, "y": 0, "width": 800, "height": 30}, "nodes": []},
                        {"type": "con", "pid": 2, "visible": false, "name": "hidden tab",
                         "app_id": "x", "rect": {"x": 0, "y": 0, "width": 1, "height": 1},
                         "deco_rect": {"x": 0, "y": 0, "width": 0, "height": 0}, "nodes": []}
                    ],
                    "floating_nodes": [
                        {"type": "floating_con", "pid": 3, "visible": true, "name": "xterm",
                         "app_id": null, "window_properties": {"class": "XTerm"},
                         "rect": {"x": 100, "y": 100, "width": 300, "height": 200},
                         "deco_rect": {"x": 0, "y": 0, "width": 300, "height": 0}, "nodes": []}
                    ]
                }]
            }]
        });
        let mut all = Vec::new();
        sway_windows(&tree, &mut all, false);
        assert_eq!(all.len(), 2);
        let term = all.iter().find(|w| w.class == "foot").unwrap();
        assert_eq!(term.rect, Rect::new(0, 0, 800, 600));
        let xterm = all.iter().find(|w| w.class == "XTerm").unwrap();
        assert!(xterm.floating);
        let mut focused = Vec::new();
        sway_windows(&tree, &mut focused, true);
        assert_eq!(focused.len(), 1);
        assert_eq!(focused[0].title, "term");
    }
}

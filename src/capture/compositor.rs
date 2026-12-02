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
        if let Some(id) = m["specialWorkspace"]["id"].as_i64() {
            if id != 0 {
                active_ws.push(id);
            }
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

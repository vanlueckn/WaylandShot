//! Global hotkeys on Wayland.
//!
//! 1. `org.freedesktop.portal.GlobalShortcuts` (KDE Plasma, Hyprland via
//!    xdg-desktop-portal-hyprland, GNOME 48+): every workflow is registered with its preferred
//!    trigger; the desktop lets the user confirm/rebind it.
//! 2. Compositor key bindings that run `waylandshot <job>` (forwarded to the running
//!    instance). `config_snippet()` generates them for Hyprland, Sway and niri.

use crate::config::{HotkeySetting, HotkeysConfig};
use futures_util::StreamExt;
use std::cell::RefCell;

thread_local! {
    /// Incremented on every (re)registration so stale listeners stop.
    static GENERATION: RefCell<u64> = const { RefCell::new(0) };
}

/// The command a compositor binding should run for a workflow.
pub fn command_for(index: usize, h: &HotkeySetting) -> String {
    if h.use_default_settings {
        format!("waylandshot {}", h.job.id())
    } else {
        format!("waylandshot workflow {index}")
    }
}

/// Split "CTRL+SHIFT+Print" into (modifiers, key).
pub fn split_trigger(trigger: &str) -> (Vec<String>, String) {
    let parts: Vec<&str> = trigger
        .split('+')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    match parts.split_last() {
        Some((key, mods)) => (
            mods.iter().map(|m| m.to_ascii_uppercase()).collect(),
            key.to_string(),
        ),
        None => (Vec::new(), String::new()),
    }
}

/// Key binding snippet for a compositor ("hyprland", "sway", "niri").
pub fn config_snippet(compositor: &str, cfg: &HotkeysConfig) -> String {
    let mut out = String::new();
    let comment = match compositor {
        "niri" => "//",
        "hyprland-lua" => "--",
        _ => "#",
    };
    out.push_str(&format!("{comment} WaylandShot key bindings (generated)\n"));
    if compositor == "niri" {
        out.push_str("binds {\n");
    }
    for (i, h) in cfg
        .hotkeys
        .iter()
        .enumerate()
        .filter(|(_, h)| h.enabled && !h.trigger.is_empty())
    {
        let (mods, key) = split_trigger(&h.trigger);
        let cmd = command_for(i, h);
        let line = match compositor {
            "hyprland" => format!("bind = {}, {key}, exec, {cmd}", mods.join(" ")),
            "hyprland-lua" => {
                let combo = mods
                    .iter()
                    .cloned()
                    .chain(std::iter::once(key.clone()))
                    .collect::<Vec<_>>()
                    .join(" + ");
                format!(
                    "hl.bind({}, hl.dsp.exec_cmd({}))",
                    lua_string(&combo),
                    lua_string(&cmd)
                )
            }
            "sway" | "i3" => {
                let m: Vec<String> = mods
                    .iter()
                    .map(|m| match m.as_str() {
                        "CTRL" | "CONTROL" => "Ctrl".into(),
                        "SHIFT" => "Shift".into(),
                        "ALT" => "Mod1".into(),
                        "SUPER" | "LOGO" | "META" | "WIN" => "Mod4".into(),
                        o => o.to_string(),
                    })
                    .collect();
                let combo = m
                    .into_iter()
                    .chain(std::iter::once(key.clone()))
                    .collect::<Vec<_>>()
                    .join("+");
                format!("bindsym {combo} exec {cmd}")
            }
            "niri" => {
                let m: Vec<String> = mods
                    .iter()
                    .map(|m| match m.as_str() {
                        "CTRL" | "CONTROL" => "Ctrl".into(),
                        "SHIFT" => "Shift".into(),
                        "ALT" => "Alt".into(),
                        "SUPER" | "LOGO" | "META" | "WIN" => "Mod".into(),
                        o => o.to_string(),
                    })
                    .collect();
                let combo = m
                    .into_iter()
                    .chain(std::iter::once(key.clone()))
                    .collect::<Vec<_>>()
                    .join("+");
                let args = cmd
                    .split(' ')
                    .map(|a| format!("\"{a}\""))
                    .collect::<Vec<_>>()
                    .join(" ");
                format!("    {combo} {{ spawn {args}; }}")
            }
            _ => format!("{} → {cmd}", h.trigger),
        };
        out.push_str(&format!("{line}  {comment} {}\n", h.display_name()));
    }
    if compositor == "niri" {
        out.push_str("}\n");
    }
    out
}

fn lua_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Whether Hyprland is configured with Lua (`hyprland.lua`, Hyprland ≥ 0.55) instead of hyprlang.
pub fn hyprland_uses_lua() -> bool {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".config")));
    base.is_some_and(|b| b.join("hypr/hyprland.lua").exists())
}

/// Register all enabled workflows with the GlobalShortcuts portal and dispatch activations.
pub fn register_portal(cfg: &HotkeysConfig) {
    let generation = GENERATION.with(|g| {
        *g.borrow_mut() += 1;
        *g.borrow()
    });
    if cfg.disabled {
        return;
    }
    let shortcuts: Vec<(usize, String, String, String)> = cfg
        .hotkeys
        .iter()
        .enumerate()
        .filter(|(_, h)| h.enabled)
        .map(|(i, h)| (i, h.shortcut_id(i), h.display_name(), h.trigger.clone()))
        .collect();
    if shortcuts.is_empty() {
        return;
    }
    crate::task::glib_spawn(async move {
        if let Err(e) = portal_session(generation, shortcuts).await {
            log::warn!(
                "GlobalShortcuts portal unavailable: {e}. Bind keys in your compositor config instead (waylandshot hotkeys --print)."
            );
        }
    });
}

async fn portal_session(
    generation: u64,
    shortcuts: Vec<(usize, String, String, String)>,
) -> ashpd::Result<()> {
    use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
    // Non-sandboxed apps must tell the portal who they are.
    if let Ok(id) = crate::config::APP_ID.parse()
        && let Err(e) = ashpd::register_host_app(id).await
    {
        // The portal only accepts ids with an installed .desktop file (see install.sh).
        log::warn!(
            "Could not register app id {} with the portal (is {0}.desktop installed?): {e}",
            crate::config::APP_ID
        );
    }
    let proxy = GlobalShortcuts::new().await?;
    let session = proxy.create_session(Default::default()).await?;
    let new: Vec<NewShortcut> = shortcuts
        .iter()
        .map(|(_, id, desc, trigger)| {
            let t = if trigger.is_empty() {
                None
            } else {
                Some(trigger.as_str())
            };
            NewShortcut::new(id.clone(), desc.clone()).preferred_trigger(t)
        })
        .collect();
    let bound = proxy
        .bind_shortcuts(&session, &new, None, Default::default())
        .await?
        .response()?;
    log::info!(
        "Registered {} global shortcuts via portal",
        bound.shortcuts().len()
    );
    let mut activated = proxy.receive_activated().await?;
    while let Some(ev) = activated.next().await {
        if GENERATION.with(|g| *g.borrow()) != generation {
            break;
        }
        let a = crate::app::app();
        if a.config.borrow().hotkeys.disabled {
            continue;
        }
        if let Some((idx, ..)) = shortcuts.iter().find(|(_, id, ..)| id == ev.shortcut_id()) {
            a.run_workflow(*idx);
        }
    }
    let _ = session.close().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Job;

    #[test]
    fn snippets() {
        let cfg = HotkeysConfig {
            hotkeys: vec![HotkeySetting::new(Job::RectangleRegion, "CTRL+SHIFT+Print")],
            disabled: false,
        };
        let h = config_snippet("hyprland", &cfg);
        assert!(
            h.contains("bind = CTRL SHIFT, Print, exec, waylandshot region"),
            "{h}"
        );
        let s = config_snippet("sway", &cfg);
        assert!(
            s.contains("bindsym Ctrl+Shift+Print exec waylandshot region"),
            "{s}"
        );
        let n = config_snippet("niri", &cfg);
        assert!(
            n.contains("Ctrl+Shift+Print { spawn \"waylandshot\" \"region\"; }"),
            "{n}"
        );
        let l = config_snippet("hyprland-lua", &cfg);
        assert!(
            l.contains(r#"hl.bind("CTRL + SHIFT + Print", hl.dsp.exec_cmd("waylandshot region"))"#),
            "{l}"
        );
    }
}

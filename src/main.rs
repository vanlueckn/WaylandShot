//! WaylandShot – a ShareX-style screenshot, screen recording and file sharing tool for Wayland.

mod app;
mod capture;
mod clipboard;
mod config;
mod editor;
mod history;
mod hotkeys;
mod imgutil;
mod jobs;
mod namepattern;
mod notify;
mod overlay;
mod recorder;
mod scrolling;
mod task;
mod tools;
mod tray;
mod ui;
mod upload;

use config::Job;

fn print_help() {
    println!(
        "WaylandShot {} – screen capture & sharing for Wayland (ShareX-style)\n",
        env!("CARGO_PKG_VERSION")
    );
    println!("Usage: waylandshot [COMMAND] [ARGS]\n");
    println!("Without a command the main window opens (and the app keeps running in the tray).");
    println!("Commands are forwarded to the running instance, so they can be bound to keys.\n");
    println!("General:");
    println!("  --background            start in the tray without opening a window");
    println!("  upload <files…>         upload files / folders");
    println!("  text <text>             upload text");
    println!("  shorten <url>           shorten a URL");
    println!("  import <file.sxcu…>     import ShareX custom uploaders");
    println!("  workflow <index|name>   run a configured workflow (hotkey)");
    println!(
        "  hotkeys --print <hyprland|hyprland-lua|sway|i3|niri>  print compositor key bindings"
    );
    println!("  --quit                  exit the running instance");
    let mut cat = "";
    for j in Job::ALL {
        if j.category() != cat {
            cat = j.category();
            println!("\n{cat}:");
        }
        println!("  {:<26}{}", j.id(), j.label());
    }
}

fn main() -> std::process::ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--help" | "-h" | "help") => {
            print_help();
            return std::process::ExitCode::SUCCESS;
        }
        Some("--version" | "-V") => {
            println!("waylandshot {}", env!("CARGO_PKG_VERSION"));
            return std::process::ExitCode::SUCCESS;
        }
        Some("hotkeys") => {
            let cfg = config::Config::load();
            let comp = args
                .iter()
                .skip(2)
                .find(|a| !a.starts_with('-'))
                .cloned()
                .unwrap_or_else(|| {
                    match capture::Compositor::detect() {
                        capture::Compositor::Sway => "sway",
                        capture::Compositor::Niri => "niri",
                        _ if hotkeys::hyprland_uses_lua() => "hyprland-lua",
                        _ => "hyprland",
                    }
                    .to_string()
                });
            print!("{}", hotkeys::config_snippet(&comp, &cfg.hotkeys));
            return std::process::ExitCode::SUCCESS;
        }
        _ => {}
    }
    let code = app::run();
    if code == gtk::glib::ExitCode::SUCCESS {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}

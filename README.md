# WaylandShot

A ShareX-style screenshot, screen recording and upload tool for Wayland desktops
(Hyprland, Sway, niri, KDE Plasma, GNOME and other wlroots compositors), written in Rust
with GTK 4 and libadwaita.

WaylandShot follows ShareX's workflow model: **capture → after-capture tasks → upload →
after-upload tasks**. Every step is configurable per workflow, and the upload settings and
custom uploaders (`.sxcu`) work like ShareX's.

## Features

### Capture
- Region (with window snapping, magnifier, crosshair, size info), light region, last region
- Fullscreen, active monitor, monitor picker, active window, window picker
- Screen recording (video and GIF) through `wf-recorder`, `wl-screenrec` or `gpu-screen-recorder`,
  with an on-screen border and stop/abort toolbar
- Scrolling capture (stitching, optional automatic scrolling with `ydotool` or `wlrctl`)
- Auto capture (repeat on a timer), capture delay, cursor capture
- Backends: `grim` (wlr-screencopy), the XDG Screenshot portal (KDE, GNOME, …), Spectacle,
  gnome-screenshot. The backend is picked automatically, or you can set one.

### After capture
Quick task menu, "after capture" window, image effects and watermarks (presets), image editor
(annotations: shapes, arrows, text, step numbers, blur/pixelate/highlight, crop and more),
copy image, pin to screen, print, save (to file / with dialog / thumbnail), custom actions
(external programs), copy file or path, show in file manager, QR scan, OCR, before-upload
window, upload, delete file.

### After upload
URL shortening, URL sharing, copy URL (custom clipboard format), open URL, QR code, after-upload
window, notification with click-to-open, history.

### Tools
Color picker and screen color picker (HEX, RGB(A), HSB, HSL, CMYK, decimal), image editor,
image viewer, image combiner, image splitter, image thumbnailer, video converter, video
thumbnailer, ruler, OCR, QR code generator/decoder, hash checker, directory indexer, clipboard
viewer, monitor test, history and image history.

### Upload destinations
| Category | Services |
| --- | --- |
| Image | Imgur, Chevereto, vgy.me, ImgBB, Google Photos, Flickr, plus every file host below |
| Text | Pastebin, Paste.ee, GitHub Gist, Hastebin, OneTimeSecret, dpaste.org |
| File | Catbox, Litterbox, Uguu, Pomf-compatible hosts, 0x0.st, Pixeldrain, Gofile, SendSpace, Plik, Streamable, Pushbullet, Jira, YouTube, generic PUT hosts (transfer.sh, …) |
| Storage | Amazon S3 and S3-compatible, Google Cloud Storage, Azure Blob Storage, Backblaze B2, FTP/FTPS/SFTP, WebDAV, Seafile, shared folder, email (SMTP) |
| Cloud drives | Dropbox, Google Drive, OneDrive, Box, Nextcloud/ownCloud, MEGA, Put.io |
| URL shorteners | bit.ly, is.gd, v.gd, TinyURL, YOURLS, Polr, Kutt, Zero Width Shortener |
| URL sharing | Email, X (Twitter), Facebook, Reddit, Pinterest, Tumblr, LinkedIn, Bluesky, Mastodon, Pushbullet, Google image search, Bing visual search |
| Custom | ShareX custom uploaders (`.sxcu`) |

**Custom uploaders** use the ShareX format. That covers the
`{json:…}`, `{xml:…}`, `{regex:…}`, `{header:…}`, `{response}`, `{filename}`, `{input}`,
`{random:…}`, `{select:…}`, `{inputbox:…}`, `{base64:…}` and `{outputurl}` syntax. The old
`$json:…$` syntax and its request and response types are migrated automatically. The supported
body types are none, multipart form data, form URL-encoded, JSON, XML and binary. You can
import custom uploaders from a file, the clipboard or a URL. Opening a `.sxcu` file in your file
manager also imports it.

OAuth services (Imgur, Dropbox, Google, OneDrive, Box, …) log in through your browser, using a
loopback redirect with PKCE.

### Workflows and hotkeys
Every ShareX hotkey action is available as a **workflow**. A workflow has its own task settings
and can be run from the tray, the main window or a hotkey. Wayland does not let apps grab keys,
so WaylandShot offers two ways to bind them:

1. **GlobalShortcuts portal** (KDE, GNOME, Hyprland with `xdg-desktop-portal-hyprland`): turned
   on by default. Change the keys in your desktop's shortcut settings. The portal only accepts
   installed apps: run `./install.sh` so that `io.github.vanlueckn.WaylandShot.desktop` is installed and
   `waylandshot` is on your `PATH`. KDE asks you once to confirm the shortcuts.
2. **Compositor bindings**: every action is a CLI command that is forwarded to the running
   instance. To get ready-made bindings:

   ```sh
   waylandshot hotkeys --print hyprland   # or: hyprland-lua, sway, niri
   ```

   Without an argument WaylandShot detects your compositor. On Hyprland ≥ 0.55 with a
   `hyprland.lua` config it prints Lua bindings, for example
   `hl.bind("CTRL + Print", hl.dsp.exec_cmd("waylandshot region"))`.

   Example for Hyprland (hyprlang config):

   ```
   bind = , Print, exec, waylandshot fullscreen
   bind = CTRL, Print, exec, waylandshot region
   bind = SHIFT, Print, exec, waylandshot record
   ```

   On KDE you can also add the commands as custom shortcuts in *System Settings → Shortcuts*.

Run `waylandshot --help` to list every action.

## Installation

### Packages

| Where | How |
| --- | --- |
| Arch Linux (AUR) | `yay -S waylandshot` (builds from source) or `yay -S waylandshot-bin` |
| Omarchy | `sudo pacman -S waylandshot`, once the package is in the Omarchy repository |
| Flatpak | `flatpak install flathub io.github.vanlueckn.WaylandShot`, once it is on Flathub; every [GitHub release](https://github.com/vanlueckn/WaylandShot/releases) also has a `.flatpak` bundle |
| crates.io | `cargo install waylandshot` (needs the build dependencies below; the desktop file and icon come from `install.sh`) |
| GitHub releases | `waylandshot-x86_64-linux.tar.gz`: unpack it and run `./install.sh` |

The Flatpak bundles grim, wl-clipboard, wf-recorder and ffmpeg. OCR (tesseract), automatic
scrolling (ydotool, wlrctl) and the Sway and niri IPC are not available inside the sandbox.

### Dependencies
Build: Rust (edition 2024), GTK ≥ 4.14, libadwaita ≥ 1.6, gtk4-layer-shell, libssh2, OpenSSL,
pkg-config, clang and mold.

Arch Linux:
```sh
sudo pacman -S --needed rust clang mold cargo-nextest gtk4 libadwaita gtk4-layer-shell libssh2 openssl pkgconf
```

Runtime (optional, used when available):

| Program | Used for |
| --- | --- |
| `grim` | Screen capture on wlroots compositors (Hyprland, Sway, niri, …) |
| `xdg-desktop-portal` + your desktop's backend | Capture on KDE/GNOME, global shortcuts |
| `wf-recorder`, `wl-screenrec` or `gpu-screen-recorder` | Screen recording |
| `ffmpeg`, `ffprobe` | GIF recording, video converter and thumbnailer |
| `tesseract` (+ language data) | OCR |
| `ydotool` or `wlrctl` | Automatic scrolling in scrolling capture |
| `wl-clipboard` | Clipboard fallback when no window is open |
| `pw-play` or `canberra-gtk-play` | Capture sound |
| A StatusNotifier host (Waybar tray, KDE, …) | Tray icon |

### Build and install
```sh
mise install            # installs mbx (Mister Boxington); `cargo` then runs through it
cargo build --profile dist
./install.sh            # installs into ~/.local; use `sudo ./install.sh /usr/local` for a system-wide install
```

Release archives contain the binary, `install.sh` and the desktop, icon, AppStream and MIME
files. Unpack one and run `./install.sh`.

## Releases

Releases are automated with [release-plz](https://release-plz.dev). Commit messages follow
[Conventional Commits](https://www.conventionalcommits.org) (`feat:`, `fix:`, `perf:`, `docs:`,
`chore(deps):`, …). On every push to `main`, release-plz opens or updates a release PR with the
next version and the CHANGELOG. Merging that PR tags `vX.Y.Z` and runs
`.github/workflows/release.yml`, which:

1. creates the GitHub release and publishes the crate to crates.io,
2. attaches the x86_64 tarball and the Flatpak bundle,
3. updates the AUR packages `waylandshot` and `waylandshot-bin`,
4. opens a pull request on the Flathub repository.

Omarchy watches the GitHub releases itself (`packaging/omarchy/README.md`). The first release,
or a release without a release PR, is started from the Actions tab: *Release → Run workflow →
release_now*. Secrets used by the workflow are listed at the top of `release.yml`; each step is
skipped while its secret is missing.

## Development

The build uses **mbx** (Mister Boxington) for shared build caching, **mold** as the linker
(set in `.cargo/config.toml`) and **cargo-nextest** for tests:

```sh
mise run lint   # cargo fmt --check + clippy -D warnings
mise run test   # cargo nextest run
cargo run       # or: cargo run -- region
```

CI (`.github/workflows/ci.yml`) runs fmt, clippy and nextest in an Arch Linux container, using
the same tools. It caches the mbx store and pacman packages, and builds release archives with the
`dist` profile (fat LTO).

Configuration lives in `~/.config/waylandshot/`: `settings.json`, `hotkeys.json`,
`uploaders.json` (service settings and custom uploaders) and `history.jsonl`. Set
`WAYLANDSHOT_CONFIG_DIR` to use a different directory.

## License
MIT

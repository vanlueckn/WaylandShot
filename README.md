<div align="center">

<img src="data/io.github.vanlueckn.WaylandShot.svg" width="96" alt="WaylandShot icon">

# WaylandShot

**Screenshots, screen recordings and uploads for Wayland, the ShareX way.**

[![CI](https://github.com/vanlueckn/WaylandShot/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/vanlueckn/WaylandShot/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/vanlueckn/WaylandShot?sort=semver)](https://github.com/vanlueckn/WaylandShot/releases)
[![crates.io](https://img.shields.io/crates/v/waylandshot)](https://crates.io/crates/waylandshot)
[![AUR](https://img.shields.io/aur/version/waylandshot)](https://aur.archlinux.org/packages/waylandshot)
[![License: MIT](https://img.shields.io/github/license/vanlueckn/WaylandShot)](LICENSE)
[![GTK 4 + libadwaita](https://img.shields.io/badge/GTK_4-libadwaita-4a86cf?logo=gnome&logoColor=white)](https://gnome.pages.gitlab.gnome.org/libadwaita/)
[![Rust](https://img.shields.io/badge/Rust-2024-dea584?logo=rust&logoColor=white)](https://www.rust-lang.org)

[![ko-fi](https://ko-fi.com/img/githubbutton_sm.svg)](https://ko-fi.com/U7U1HZV2R)

</div>

WaylandShot captures, annotates, records and uploads, on Hyprland, Sway, niri, KDE Plasma, GNOME
and other Wayland desktops. It follows ShareX's workflow model:

**capture → after-capture tasks → upload → after-upload tasks**

Every step is configurable per workflow. Custom uploaders use ShareX's `.sxcu` format, so the
ones you already have keep working.

<p align="center">
  <img src="docs/screenshots/main-window.png" width="49%" alt="Main window">
  <img src="docs/screenshots/editor.png" width="49%" alt="Image editor">
</p>

## Highlights

- **Every kind of capture**: region with window snapping and magnifier, window, monitor,
  fullscreen, scrolling capture, auto capture, and screen recording as video or GIF.
- **Image editor**: arrows, shapes, text, step numbers, blur, pixelate, highlight, crop and more.
- **60+ destinations**: image, text and file hosts, S3 and other storage, cloud drives, URL
  shorteners, plus your own ShareX custom uploaders. Uploads work out of the box with Catbox and
  dpaste.org, no account needed.
- **Workflows on hotkeys**: through the GlobalShortcuts portal or your compositor's key bindings.
- **Tools**: color picker, ruler, OCR, QR codes, image combiner, splitter and thumbnailer, video
  converter, hash checker, directory indexer, clipboard viewer.

## Installation

| Where | How |
| --- | --- |
| Arch Linux (AUR) | `yay -S waylandshot` (builds from source) or `yay -S waylandshot-bin` |
| Omarchy | `sudo pacman -S waylandshot`, once the package is in the Omarchy repository |
| Flatpak | `flatpak install flathub io.github.vanlueckn.WaylandShot`, once it is on Flathub. Every [GitHub release](https://github.com/vanlueckn/WaylandShot/releases) also has a `.flatpak` bundle. |
| Fedora (COPR) | `sudo dnf copr enable vanlueckn/waylandshot && sudo dnf install waylandshot`, once the COPR project is set up |
| openSUSE (OBS) | `opi waylandshot`, or add the repository from [build.opensuse.org](https://build.opensuse.org/package/show/home:vanlueckn/waylandshot), once the OBS project is set up |
| Nix | `nix run https://github.com/vanlueckn/WaylandShot/archive/main.tar.gz` (a flake; the `github:` shorthand does not work because the repository uses SHA-256 object names). `nix-env -iA nixpkgs.waylandshot` or `pkgs.waylandshot`, once it is in nixpkgs. |
| crates.io | `cargo install waylandshot` (needs the [build dependencies](#building-from-source)). This installs the binary only; for the desktop file and icon, which the GlobalShortcuts portal needs, use a release tarball or [build from source](#building-from-source). |
| GitHub releases | Download `waylandshot-x86_64-linux.tar.gz`, unpack it and run `./install.sh` |

The Flatpak bundles grim, wl-clipboard, wf-recorder and ffmpeg. OCR (tesseract), automatic
scrolling (ydotool, wlrctl) and the Sway and niri IPC are not available inside the sandbox.

<details>
<summary><b>Optional runtime programs</b>: used when they are installed</summary>

| Program | Used for |
| --- | --- |
| `grim` | Screen capture on wlroots compositors (Hyprland, Sway, niri, …) |
| `xdg-desktop-portal` + your desktop's backend | Capture on KDE and GNOME, global shortcuts |
| `wf-recorder`, `wl-screenrec` or `gpu-screen-recorder` | Screen recording |
| `ffmpeg`, `ffprobe` | GIF recording, video converter and thumbnailer |
| `tesseract` (+ language data) | OCR |
| `ydotool` or `wlrctl` | Automatic scrolling in scrolling capture |
| `wl-clipboard` | Clipboard fallback when no window is open |
| `pw-play` or `canberra-gtk-play` | Capture sound |
| A StatusNotifier host (Waybar tray, KDE, …) | Tray icon |

</details>

## Quick start

1. Start WaylandShot from your app launcher, or run `waylandshot`. It stays in the tray when you
   close the window.
2. Bind your keys (see [Hotkeys](#workflows-and-hotkeys)), for example on Hyprland:

   ```
   bind = , Print, exec, waylandshot fullscreen
   bind = CTRL, Print, exec, waylandshot region
   bind = SHIFT, Print, exec, waylandshot record
   ```

3. Capture a region: drag to select, click a window to take the whole window, press Esc to
   cancel.
4. Choose what happens next under **After capture tasks** and **After upload tasks** in the
   sidebar: save, copy, annotate, upload, shorten the link, and more.

Run `waylandshot --help` to list every action.

## Features

### Capture
- Region (window snapping, magnifier, crosshair, size info), light region, last region
- Fullscreen, active monitor, monitor picker, active window, window picker
- Screen recording (video and GIF) through `wf-recorder`, `wl-screenrec` or
  `gpu-screen-recorder`, with an on-screen border and a stop/abort toolbar
- Scrolling capture: stitches the frames, and can scroll by itself with `ydotool` or `wlrctl`
- Auto capture (repeat on a timer), capture delay, cursor capture
- Backends:
  - `grim` (wlr-screencopy)
  - the XDG Screenshot portal (KDE, GNOME, …)
  - Spectacle
  - gnome-screenshot

  WaylandShot picks one automatically, or you set it yourself.

### After capture
- **Quick actions:**
  - quick task menu (number keys pick an entry)
  - "after capture" window
- **Edit:**
  - image effects and watermarks, saved as presets
  - image editor
- **Use the image:**
  - copy image
  - pin to screen
  - print
- **Save:**
  - save to file, with a dialog, or as a thumbnail
  - copy the file or its path
  - show in the file manager
- **Extract:**
  - custom actions (external programs)
  - QR scan
  - OCR
- **Upload:**
  - before-upload window
  - upload
  - delete the file

### After upload
- Shorten or share the URL
- Copy the URL (with a custom clipboard format) or open it
- QR code and after-upload window
- Notification you can click to open
- History

### Tools
- **Color:** color picker and screen color picker (HEX, RGB(A), HSB, HSL, CMYK, decimal)
- **Images:** image editor, image viewer, image combiner, image splitter, image thumbnailer
- **Video:** video converter, video thumbnailer
- **Screen:** ruler, monitor test
- **Text and data:** OCR, QR code generator and decoder, hash checker, directory indexer,
  clipboard viewer
- **History:** history and image history

### Upload destinations

<details>
<summary><b>All supported services</b></summary>

| Category | Services |
| --- | --- |
| Image | Imgur, Chevereto, vgy.me, ImgBB, Google Photos, Flickr, plus every file host below |
| Text | Pastebin, Paste.ee, GitHub Gist, Hastebin, OneTimeSecret, dpaste.org |
| File | Catbox, Litterbox, Uguu, Pomf-compatible hosts, 0x0.st, Pixeldrain, Gofile, SendSpace, Plik, Streamable, Pushbullet, Jira, YouTube, generic PUT hosts (transfer.sh, …) |
| Storage | Amazon S3 and S3-compatible, Google Cloud Storage, Azure Blob Storage, Backblaze B2, FTP/FTPS/SFTP, WebDAV, Seafile, shared folder, email (SMTP) |
| Cloud drives | Dropbox, Google Drive, OneDrive, Box, Nextcloud/ownCloud, MEGA, Put.io |
| URL shorteners | bit.ly, is.gd, v.gd, TinyURL, YOURLS, Polr, Kutt, Zero Width Shortener |
| URL sharing | Email, X (Twitter), Facebook, Reddit, Pinterest, Tumblr, LinkedIn, Bluesky, Mastodon, Pushbullet, Google Lens, Bing visual search |
| Custom | ShareX custom uploaders (`.sxcu`) |

</details>

**Custom uploaders** use the ShareX format.
- **Syntax:** `{json:…}`, `{xml:…}`, `{regex:…}`, `{header:…}`, `{response}`, `{filename}`,
  `{input}`, `{random:…}`, `{select:…}`, `{inputbox:…}`, `{base64:…}` and `{outputurl}`. The old
  `$json:…$` syntax and its request and response types are migrated automatically.
- **Body types:** none, multipart form data, form URL-encoded, JSON, XML and binary.
- **Import:** from a file, the clipboard or a URL. Opening a `.sxcu` file in your file manager
  imports it too.

OAuth services (Imgur, Dropbox, Google, OneDrive, Box, …) log in through your browser, using a
loopback redirect with PKCE.

### Workflows and hotkeys

Every ShareX hotkey action is available as a **workflow**. A workflow has its own task settings
and can be run from the tray, the main window or a hotkey. Wayland does not let apps grab keys,
so there are two ways to bind them:

1. **GlobalShortcuts portal** (KDE, GNOME, Hyprland with `xdg-desktop-portal-hyprland`): turned
   on by default. Change the keys in your desktop's shortcut settings. The portal only accepts
   installed apps, so run `./install.sh` first: it installs
   `io.github.vanlueckn.WaylandShot.desktop` and copies `waylandshot` to `~/.local/bin`, which
   must be on your `PATH`. KDE asks once to confirm the shortcuts.
2. **Compositor bindings**: every action is a CLI command that is forwarded to the running
   instance. To get ready-made bindings, run:

   ```sh
   waylandshot hotkeys --print hyprland   # or: hyprland-lua, sway, niri
   ```

   Without an argument it detects your compositor. On Hyprland ≥ 0.55 with a `hyprland.lua`
   config it prints Lua bindings such as
   `hl.bind("CTRL + Print", hl.dsp.exec_cmd("waylandshot region"))`. On KDE you can also add
   the commands as custom shortcuts in *System Settings → Shortcuts*.

## Configuration

Settings live in `~/.config/waylandshot/`:

| File | Contents |
| --- | --- |
| `settings.json` | Application settings and the default task settings |
| `hotkeys.json` | Workflows and their triggers |
| `uploaders.json` | Service settings and custom uploaders |
| `history.jsonl` | Upload and capture history |

Set `WAYLANDSHOT_CONFIG_DIR` to use a different directory.

## Building from source

You need:
- Rust (edition 2024)
- GTK ≥ 4.14, libadwaita ≥ 1.6, gtk4-layer-shell
- libssh2, OpenSSL, pkg-config
- clang and mold

On Arch Linux:

```sh
sudo pacman -S --needed rust clang mold cargo-nextest gtk4 libadwaita gtk4-layer-shell libssh2 openssl pkgconf
```

Then build and install:

```sh
mise install            # installs mbx (Mister Boxington); `cargo` then runs through it
cargo build --profile dist
./install.sh            # installs into ~/.local; `sudo ./install.sh /usr/local` installs system-wide
```

Release archives contain the binary, `install.sh` and the desktop, icon, AppStream and MIME
files.

## Development

The build uses:
- **mbx** (Mister Boxington) for shared build caching
- **mold** as the linker, set in `.cargo/config.toml`
- **cargo-nextest** for tests

```sh
mise run lint   # cargo fmt --check + clippy -D warnings
mise run test   # cargo nextest run
cargo run       # or: cargo run -- region
```

CI (`.github/workflows/ci.yml`) runs fmt, clippy, nextest and cargo-deny in an Arch Linux
container with the same tools, and caches the mbx store and the pacman packages. Release
archives are built with the `dist` profile (fat LTO) by `.github/workflows/release.yml`.

<details>
<summary><b>How releases work</b></summary>

Releases are automated with [release-plz](https://release-plz.dev). Commit messages follow
[Conventional Commits](https://www.conventionalcommits.org) (`feat:`, `fix:`, `perf:`, `docs:`,
`chore(deps):`, …).

On every push to `main`, release-plz opens or updates a release PR with the next version and
the CHANGELOG. Merging that PR tags `vX.Y.Z` and runs `.github/workflows/release.yml`, which:

1. creates a draft GitHub release and publishes the crate to crates.io,
2. attaches the x86_64 tarball, the vendored crates and the Flatpak bundle to the draft,
3. publishes the release (the repository uses immutable releases, which accept no assets
   after publishing),
4. updates the AUR packages `waylandshot` and `waylandshot-bin`,
5. opens a pull request on the Flathub repository,
6. builds the RPM on Fedora COPR and the openSUSE Build Service (`packaging/rpm/README.md`).

The release also carries `waylandshot-X.Y.Z-vendor.tar.xz`, every crate in `Cargo.lock`, for
builds without network access. Nixpkgs updates itself (`packaging/nix/README.md`). Omarchy watches the GitHub releases itself (see `packaging/omarchy/README.md`).

To start the first release, or a release without a release PR, go to the Actions tab and run
*Release → Run workflow → release_now*. The secrets the workflow uses are listed at the top of
`release.yml`. Each step is skipped while its secret is missing.

</details>

## Support

If WaylandShot saves you time, you can buy me a coffee on
[Ko-fi](https://ko-fi.com/U7U1HZV2R). You'll also find the link in the app's main menu and in
the About dialog. Bug reports and pull requests are welcome on
[GitHub](https://github.com/vanlueckn/WaylandShot/issues); see
[CONTRIBUTING.md](CONTRIBUTING.md) for the development setup and the commit conventions.

## License

[MIT](LICENSE)

# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.5](https://github.com/vanlueckn/WaylandShot/compare/v0.1.4...v0.1.5) - 2026-12-08

### Bug fixes

- *(recorder)* keep the recording controls out of the video ([#22](https://github.com/vanlueckn/WaylandShot/pull/22))
- *(deps)* update serde_json to 1.0.157 for RUSTSEC-2026-0649, -0650 and -0659 ([#24](https://github.com/vanlueckn/WaylandShot/pull/24))

## [0.1.4](https://github.com/vanlueckn/WaylandShot/compare/v0.1.3...v0.1.4) - 2026-12-03

### Bug fixes

- *(mega)* avoid zero-filled key buffers flagged by CodeQL ([#13](https://github.com/vanlueckn/WaylandShot/pull/13))

### Build and CI

- *(packaging)* add Nix flake and RPM spec for Fedora COPR and openSUSE OBS ([#19](https://github.com/vanlueckn/WaylandShot/pull/19))
- *(packaging)* drop Fedora COPR and give the Nix tests CA certificates ([#20](https://github.com/vanlueckn/WaylandShot/pull/20))

### Documentation

- *(metainfo)* add screenshots for app stores and Flathub ([#18](https://github.com/vanlueckn/WaylandShot/pull/18))

## [0.1.3](https://github.com/vanlueckn/WaylandShot/compare/v0.1.2...v0.1.3) - 2026-12-03

### Other

- Potential fix for code scanning alert no. 1: Cleartext transmission of sensitive information ([#11](https://github.com/vanlueckn/WaylandShot/pull/11))

## [0.1.2](https://github.com/vanlueckn/WaylandShot/compare/v0.1.1...v0.1.2) - 2026-12-03

### Bug fixes

- *(ci)* link OpenSSL statically into the prebuilt binary ([#9](https://github.com/vanlueckn/WaylandShot/pull/9))

## [0.1.1](https://github.com/vanlueckn/WaylandShot/compare/v0.1.0...v0.1.1) - 2026-12-03

### Bug fixes

- *(ci)* attach release assets to a draft before publishing ([#7](https://github.com/vanlueckn/WaylandShot/pull/7))

## [0.1.0] - 2026-12-03

First release.

- Capture: region, window, monitor, fullscreen, scrolling capture, screen recording (video and GIF)
- After-capture and after-upload tasks, workflows, global shortcuts through the portal or compositor bindings
- Image editor, effects and watermarks, pin to screen, image tools, OCR, QR codes, color picker, ruler
- Uploaders for image, text, file, storage and cloud-drive services, URL shorteners and sharing,
  ShareX custom uploaders (`.sxcu`)
- Backends for Hyprland, Sway, niri, KDE Plasma and GNOME

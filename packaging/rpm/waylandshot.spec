# RPM package for Fedora (COPR) and openSUSE (OBS). Builds offline from the release source
# tarball and the vendored crates the release workflow attaches to every GitHub release.
# Version and changelog are set by packaging/rpm/set-version.sh at release time.

%global appid io.github.vanlueckn.WaylandShot
# The binary is stripped by the release profile; there is no debug info to split off.
%global debug_package %{nil}

Name:           waylandshot
Version:        0.1.3
Release:        1%{?dist}
Summary:        ShareX-style screenshot, screen recording and upload tool for Wayland
License:        MIT
URL:            https://github.com/vanlueckn/WaylandShot
Source0:        %{url}/archive/refs/tags/v%{version}.tar.gz#/%{name}-%{version}.tar.gz
Source1:        %{url}/releases/download/v%{version}/%{name}-%{version}-vendor.tar.xz

BuildRequires:  cargo
BuildRequires:  desktop-file-utils
BuildRequires:  gcc
BuildRequires:  hicolor-icon-theme
BuildRequires:  rust >= 1.85
BuildRequires:  shared-mime-info
BuildRequires:  pkgconfig(gtk4) >= 4.14
BuildRequires:  pkgconfig(gtk4-layer-shell-0)
BuildRequires:  pkgconfig(libadwaita-1) >= 1.6
BuildRequires:  pkgconfig(libssh2)
BuildRequires:  pkgconfig(openssl)
BuildRequires:  pkgconfig(zlib)

Requires:       hicolor-icon-theme
Requires:       shared-mime-info

# Runtime programs WaylandShot uses when they are installed. File paths keep the names
# independent of how each distribution packages them.
Recommends:     /usr/bin/grim
Recommends:     /usr/bin/wl-copy
Recommends:     xdg-desktop-portal
Suggests:       /usr/bin/wf-recorder
Suggests:       /usr/bin/wl-screenrec
Suggests:       /usr/bin/ffmpeg
Suggests:       /usr/bin/tesseract
Suggests:       /usr/bin/ydotool
Suggests:       /usr/bin/wlrctl
Suggests:       /usr/bin/pw-play

%description
WaylandShot captures, annotates, records and uploads on Hyprland, Sway, niri, KDE Plasma,
GNOME and other Wayland desktops. It follows ShareX's workflow model: capture, after-capture
tasks, upload, after-upload tasks. Custom uploaders use ShareX's .sxcu format.

%prep
%autosetup -n WaylandShot-%{version} -a1
# The repository links with clang + mold; use the distribution's default linker instead.
sed -i -e '/^linker = "clang"$/d' -e '/fuse-ld=mold/d' .cargo/config.toml
cat >> .cargo/config.toml <<'EOF'

[source.crates-io]
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "vendor"
EOF

%build
export CARGO_HOME="$PWD/.cargo-home"
cargo build --release --frozen

%install
install -Dm755 target/release/%{name} %{buildroot}%{_bindir}/%{name}
install -Dm644 data/%{appid}.desktop -t %{buildroot}%{_datadir}/applications
install -Dm644 data/%{appid}.svg -t %{buildroot}%{_datadir}/icons/hicolor/scalable/apps
install -Dm644 data/%{appid}.metainfo.xml -t %{buildroot}%{_datadir}/metainfo
install -Dm644 data/%{appid}.xml -t %{buildroot}%{_datadir}/mime/packages

# The unit tests run in the repository's CI; running them here would compile everything again.
%check
desktop-file-validate %{buildroot}%{_datadir}/applications/%{appid}.desktop

%files
%license LICENSE
%doc README.md CHANGELOG.md
%{_bindir}/%{name}
%{_datadir}/applications/%{appid}.desktop
%{_datadir}/icons/hicolor/scalable/apps/%{appid}.svg
%{_datadir}/metainfo/%{appid}.metainfo.xml
%{_datadir}/mime/packages/%{appid}.xml

%changelog
* Thu Dec 03 2026 WaylandShot contributors <https://github.com/vanlueckn/WaylandShot> - 0.1.3-1
- Update to 0.1.3, see https://github.com/vanlueckn/WaylandShot/blob/v0.1.3/CHANGELOG.md

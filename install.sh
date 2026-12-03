#!/bin/sh
# Install WaylandShot. Usage: ./install.sh [PREFIX]   (default: ~/.local; use /usr/local as root)
# Run from a source checkout (after `cargo build --profile dist`) or an unpacked release archive.
set -eu
PREFIX="${1:-$HOME/.local}"
here="$(cd "$(dirname "$0")" && pwd)"
bin="$here/waylandshot"
[ -x "$bin" ] || bin="$here/target/dist/waylandshot"
[ -x "$bin" ] || bin="$here/target/release/waylandshot"
[ -x "$bin" ] || { echo "waylandshot binary not found; build it first: cargo build --profile dist" >&2; exit 1; }
data="$here/data"
id=io.github.vanlueckn.WaylandShot

install -Dm755 "$bin" "$PREFIX/bin/waylandshot"
install -Dm644 "$data/$id.desktop" "$PREFIX/share/applications/$id.desktop"
install -Dm644 "$data/$id.svg" "$PREFIX/share/icons/hicolor/scalable/apps/$id.svg"
install -Dm644 "$data/$id.xml" "$PREFIX/share/mime/packages/$id.xml"
install -Dm644 "$data/$id.metainfo.xml" "$PREFIX/share/metainfo/$id.metainfo.xml"

command -v update-mime-database >/dev/null && update-mime-database "$PREFIX/share/mime" || true
command -v update-desktop-database >/dev/null && update-desktop-database "$PREFIX/share/applications" || true
command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -qtf "$PREFIX/share/icons/hicolor" || true
echo "Installed to $PREFIX (make sure $PREFIX/bin is on your PATH)"

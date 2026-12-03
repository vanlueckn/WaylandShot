#!/bin/sh
# Generate packaging/flatpak/cargo-sources.json (vendored crates for the offline Flatpak build)
# from Cargo.lock with flatpak-builder-tools' cargo generator, pinned to a reviewed commit.
# Needs python3 with aiohttp and tomlkit.
set -eu
here="$(cd "$(dirname "$0")" && pwd)"
commit=9d86d336a39b9af38b86f114b6ce5820fe260f91
script="$here/.flatpak-cargo-generator.py"
if [ ! -f "$script" ]; then
  curl -fsSL -o "$script" \
    "https://raw.githubusercontent.com/flatpak/flatpak-builder-tools/$commit/cargo/flatpak-cargo-generator.py"
fi
python3 "$script" "$here/../../Cargo.lock" -o "$here/cargo-sources.json"

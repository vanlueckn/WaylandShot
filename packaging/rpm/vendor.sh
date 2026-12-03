#!/bin/sh
# Create waylandshot-VERSION-vendor.tar.xz (every crate in Cargo.lock, for offline RPM builds)
# in the current directory. Usage: vendor.sh VERSION   (run from anywhere; needs cargo)
set -eu
version="$1"
root="$(cd "$(dirname "$0")/../.." && pwd)"
out="$PWD/waylandshot-$version-vendor.tar.xz"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
cargo vendor --locked --manifest-path "$root/Cargo.toml" "$work/vendor" >/dev/null
tar -C "$work" --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner \
  -cJf "$out" vendor
echo "$out"

#!/bin/sh
# Set the version of waylandshot.spec and replace its changelog with one entry for it.
# Usage: set-version.sh VERSION [YYYY-MM-DD]
set -eu
version="$1"
date="$(LC_ALL=C date -d "${2:-today}" '+%a %b %d %Y')"
spec="$(cd "$(dirname "$0")" && pwd)/waylandshot.spec"
sed -i -e "s/^Version:.*/Version:        $version/" -e "s/^Release:.*/Release:        1%{?dist}/" \
  -e '/^%changelog$/q' "$spec"
cat >> "$spec" <<EOF
* $date WaylandShot contributors <https://github.com/vanlueckn/WaylandShot> - $version-1
- Update to $version, see https://github.com/vanlueckn/WaylandShot/blob/v$version/CHANGELOG.md
EOF

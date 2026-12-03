#!/usr/bin/env python3
"""Add a <release> entry for the version in Cargo.toml to the AppStream metainfo file.
Does nothing when that version is already listed. Usage: update-metainfo.py [YYYY-MM-DD]"""

import datetime
import pathlib
import re
import sys

root = pathlib.Path(__file__).resolve().parent.parent
cargo = (root / "Cargo.toml").read_text(encoding="utf-8")
version = re.search(r'^version = "([^"]+)"', cargo, re.MULTILINE).group(1)
date = sys.argv[1] if len(sys.argv) > 1 else datetime.date.today().isoformat()
path = root / "data" / "io.github.vanlueckn.WaylandShot.metainfo.xml"
text = path.read_text(encoding="utf-8")
if f'<release version="{version}"' in text:
    sys.exit(0)
text = text.replace(
    "  <releases>\n",
    f'  <releases>\n    <release version="{version}" date="{date}" />\n',
    1,
)
path.write_text(text, encoding="utf-8")
print(f"added release {version} ({date})")

#!/usr/bin/env python3
"""Write the Flathub manifest for a release: the app's `type: dir` source becomes the release
tarball. Usage: release-manifest.py <manifest> <output> <tarball-url> <sha256>
"""

import re
import sys

src, out, url, sha = sys.argv[1:5]
text = open(src, encoding="utf-8").read()
pattern = re.compile(
    r"^(?P<indent>[ ]*)- type: dir\n(?P=indent)  path: \.\./\.\.\n(?:(?P=indent)  skip:\n(?:(?P=indent)    - .*\n)*)?",
    re.MULTILINE,
)
match = pattern.search(text)
if not match:
    sys.exit("no `type: dir` source with path ../.. found in " + src)
indent = match.group("indent")
archive = f"{indent}- type: archive\n{indent}  url: {url}\n{indent}  sha256: {sha}\n"
text = text[: match.start()] + archive + text[match.end() :]
# Comments about the CI build do not belong in the Flathub copy.
text = re.sub(r"\A(#.*\n)+", "", text)
open(out, "w", encoding="utf-8").write(text)

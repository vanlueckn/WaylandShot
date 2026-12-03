# Security Policy

Thanks for helping keep WaylandShot and its users safe.

## Supported versions

Security fixes are made on `main` and shipped in the next release. Only the latest release gets fixes, so please check that the problem still occurs there (or on `main`) before reporting.

| Version          | Supported |
| ---------------- | --------- |
| Latest release   | ✅        |
| Older releases   | ❌        |

## Reporting a vulnerability

**Please do not report security problems in public issues, discussions or pull requests.**

Report them privately through GitHub instead:

1. Open the [Security tab](https://github.com/vanlueckn/WaylandShot/security) of this repository.
2. Click **Report a vulnerability** (or go straight to [the private report form](https://github.com/vanlueckn/WaylandShot/security/advisories/new)).

Helpful details to include:

- WaylandShot version and how you installed it (AUR, Flatpak, crates.io, release tarball, built from source)
- Desktop / compositor (Hyprland, Sway, niri, KDE Plasma, GNOME, …) and capture backend, if relevant
- Steps to reproduce, or a proof of concept
- What an attacker could achieve, and under which conditions

## What to expect

WaylandShot is maintained by one person in their spare time, so these are goals rather than guarantees:

- An acknowledgement of your report within **7 days**
- An initial assessment (confirmed, needs more info, or not a vulnerability) within **14 days**
- Regular updates until the issue is fixed

Once a fix is released, a GitHub security advisory is published. You will be credited in it unless you prefer to stay anonymous. Please keep the details private until the advisory is out.

## Scope

Examples of issues that are **in scope**:

- Stored credentials (OAuth tokens, API keys, passwords in `uploaders.json` and other config files) being leaked, logged, written with loose file permissions, or sent to the wrong host
- A crafted `.sxcu` custom uploader (imported from a file, the clipboard or a URL) that can run code, read local files, or exfiltrate credentials or files beyond what it is configured to upload
- Another local user or untrusted process controlling the running instance through the CLI forwarding / IPC mechanism
- Files other than the one the user captured or chose being uploaded
- Flaws in the OAuth login flow (loopback redirect, PKCE)
- Problems in `install.sh`, the Flatpak manifest or the release artifacts
- Vulnerable dependencies that actually affect WaylandShot

Generally **out of scope**:

- The security or privacy practices of third-party upload services themselves
- Custom actions or external programs that the user configured on purpose
- Attacks that require an already compromised user account or root access
- Bugs in external tools such as grim, wf-recorder, ffmpeg or tesseract (please report those upstream)

If you are unsure whether something is in scope, report it privately anyway.

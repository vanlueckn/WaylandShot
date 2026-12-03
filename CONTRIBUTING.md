# Contributing to WaylandShot

Thanks for helping out! Bug reports, ideas and pull requests are all welcome.

## Ground rules

- **English everywhere**: code, comments, UI strings, commit messages, PR titles and
  descriptions, issues and documentation.
- **Conventional Commits** for every commit and every PR title (see
  [below](#commit-messages)). Releases and the CHANGELOG are generated from them, so CI rejects
  anything else.
- Keep pull requests focused: one feature or fix per PR is easier to review and to revert.

## Reporting bugs

Open an [issue](https://github.com/vanlueckn/WaylandShot/issues) and include:

- your desktop and compositor with versions (e.g. Hyprland 0.55, KDE Plasma 6.5),
- how you installed WaylandShot (AUR, Flatpak, release tarball, source) and its version
  (*Main menu → About*),
- the steps to reproduce, what you expected and what happened,
- the log: run `RUST_LOG=waylandshot=debug waylandshot` from a terminal and reproduce.

Remove tokens, passwords and private URLs from logs and from `~/.config/waylandshot/`
files before you attach them.

## Development setup

You need Rust (edition 2024), GTK ≥ 4.14, libadwaita ≥ 1.6, gtk4-layer-shell, libssh2,
OpenSSL, pkg-config, clang and mold. On Arch Linux:

```sh
sudo pacman -S --needed rust clang mold cargo-nextest gtk4 libadwaita gtk4-layer-shell libssh2 openssl pkgconf
```

Then, in your clone:

```sh
mise install     # mbx (build cache), cargo-deny, release-plz
mise run hooks   # enables the commit-msg hook that checks Conventional Commits
cargo run        # or: cargo run -- region
```

With mise, `cargo` runs through **mbx** (Mister Boxington), which caches compiled crates across
checkouts. `.cargo/config.toml` links with **mold**.

## Before you open a pull request

Run the same checks as CI:

```sh
mise run lint    # cargo fmt --check + cargo clippy --all-targets -- -D warnings
mise run test    # cargo nextest run
mise run deny    # cargo-deny: advisories, licenses, sources
RUSTDOCFLAGS=-Dwarnings cargo doc --no-deps
```

Guidelines for the code:

- **Tests**: add or update tests for behaviour you change. Tests that need network access or
  external services are `#[ignore]`d by default.
- **Tools stay self-contained**: everything under `src/tools/` must compile without the app's
  `ui` module. The `examples/tools_*.rs` programs build the tools on their own, and clippy
  checks them with `--all-targets`. Use `tools::host` for app services.
- **UI**: follow the [GNOME HIG](https://developer.gnome.org/hig/) and use libadwaita widgets
  (`AdwPreferencesGroup`, `AdwActionRow`, `AdwStatusPage`, …) rather than custom styling.
  Every window should close with Esc, and actions should be disabled while they can't run.
  Include before/after screenshots in the PR for visible changes.
- **No secrets**: never commit tokens, API keys or personal config files.

## Commit messages

Use [Conventional Commits](https://www.conventionalcommits.org):

```
<type>[(<scope>)][!]: <description>

[optional body]

[optional footer, e.g. BREAKING CHANGE: …]
```

| Type | Use for | CHANGELOG section |
| --- | --- | --- |
| `feat` | a new feature | Features |
| `fix` | a bug fix | Bug fixes |
| `perf` | a performance improvement | Performance |
| `docs` | documentation only | Documentation |
| `refactor` | code changes that neither fix a bug nor add a feature | Refactoring |
| `test` | tests only | Other |
| `build` / `ci` | build system, packaging, CI | Build and CI |
| `chore` | maintenance; `chore(deps)` for dependency updates | Miscellaneous / Dependencies |
| `style` | formatting only | Other |
| `revert` | reverting an earlier commit | Other |

- **Scope** (optional): the area you touched, in lower case, e.g. `editor`, `upload`, `ui`,
  `overlay`, `recorder`, `flatpak`, `aur`.
- **Description**: imperative mood, lower case, no trailing period, the whole subject at most
  100 characters.
- **Breaking changes**: add `!` after the type or scope, and explain in a
  `BREAKING CHANGE:` footer.

Examples:

```
feat(editor): add a highlighter tool
fix(upload): refresh expired Imgur tokens before retrying
docs: explain how to bind hotkeys on niri
feat!: rename the app ID to io.github.vanlueckn.WaylandShot
```

The `commit-msg` hook (`mise run hooks`) checks this locally with
`scripts/check-commit-msg.sh`. The *Conventional Commits* workflow checks it again for every
commit in a pull request and for the PR title.

## Pull requests

- **Title**: a Conventional Commit, because a squash merge turns the title into the commit
  on `main`.
- **Description**: what changed and why, how you tested it, and screenshots for UI changes.
- **CI** must pass: lint and tests, cargo-deny, Conventional Commits, and the Flatpak build
  when packaging files change.
- **Fixing commit messages**: use `git rebase -i` to reword them, then force-push your
  branch.

## Releases

You don't need to bump versions or edit the CHANGELOG. On every push to `main`,
[release-plz](https://release-plz.dev) opens a release PR with the next version and the
CHANGELOG built from the commit messages. Merging it publishes the release (see the README's
*How releases work*).

## License

By contributing, you agree that your contributions are licensed under the [MIT License](LICENSE).

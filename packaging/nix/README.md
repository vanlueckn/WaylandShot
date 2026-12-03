# Nix package

`package.nix` is written in nixpkgs style. The flake in the repository root builds it from
the checkout (`version`, `src` and the crates come from the working tree), so the version and
hashes in `package.nix` only matter for nixpkgs.

## Using the flake

The repository uses SHA-256 git object names, which Nix's `github:` and `git+` fetchers cannot
read. Use the tarball URL instead:

```sh
nix run https://github.com/vanlueckn/WaylandShot/archive/main.tar.gz
nix run https://github.com/vanlueckn/WaylandShot/archive/refs/tags/vX.Y.Z.tar.gz
```

In a flake:

```nix
inputs.waylandshot.url = "https://github.com/vanlueckn/WaylandShot/archive/main.tar.gz";
# then waylandshot.packages.${system}.default, or the overlay waylandshot.overlays.default
```

In a local checkout, build with `nix build path:.` (`nix build .` goes through git and fails
for the same reason).

The package adds grim, wl-clipboard, wf-recorder and ffmpeg to the end of `PATH`. Other
optional programs (tesseract, ydotool, portals) come from the system.

## Submitting to nixpkgs

1. Fork <https://github.com/NixOS/nixpkgs> and add yourself to
   `maintainers/maintainer-list.nix` (a separate commit: `maintainers: add <handle>`).
2. Copy `package.nix` to `pkgs/by-name/wa/waylandshot/package.nix`, set `version` to the
   latest release and put yourself into `meta.maintainers`.
3. Fill in the hashes: `nix-update waylandshot --version X.Y.Z`, or build once with
   `nix-build -A waylandshot` and copy the `got:` hash from each mismatch error into `hash`
   and `cargoHash`.
4. Build and test: `nix-build -A waylandshot && ./result/bin/waylandshot`, and
   `nixpkgs-review wip`.
5. Commit as `waylandshot: init at X.Y.Z` and open the pull request against `master`.

After the merge, the nixpkgs update bot (r-ryantm) opens update PRs for new GitHub releases by
itself.

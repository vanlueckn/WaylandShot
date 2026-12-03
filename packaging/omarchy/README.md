# Omarchy package

Omarchy ships packages from its own repository, [omacom/omarchy-pkgs](https://github.com/omacom/omarchy-pkgs),
built from one recipe per package. The recipe is submitted once by pull request; after that
Omarchy's `sync-upstream` job watches this repository's GitHub releases (see
`waylandshot/.omarchy/package.json`) and updates the version and checksum by itself.

To submit or refresh the recipe after a release:

1. Copy `packaging/aur/waylandshot/PKGBUILD` to `pkgbuilds/waylandshot/PKGBUILD` in a fork of
   omarchy-pkgs, and `waylandshot/.omarchy/package.json` next to it.
2. Run `updpkgsums` in that directory (the AUR template uses `SKIP`).
3. Run `bin/release-owners waylandshot` and the repository's local checks, then open the PR.

# RPM package (Fedora COPR, openSUSE Build Service)

`waylandshot.spec` builds on Fedora and openSUSE. It builds offline from two release assets:
the source tarball and `waylandshot-X.Y.Z-vendor.tar.xz`, which the release workflow creates
with `vendor.sh` and attaches to every GitHub release.

The `Packaging` workflow (`.github/workflows/packaging.yml`) builds and installs the package on
Fedora and openSUSE Tumbleweed for every pull request that touches it. To build it yourself:

```sh
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
packaging/rpm/set-version.sh "$version"
mkdir -p ~/rpmbuild/SOURCES
git archive --prefix="WaylandShot-$version/" HEAD | gzip > ~/rpmbuild/SOURCES/waylandshot-$version.tar.gz
(cd ~/rpmbuild/SOURCES && "$OLDPWD/packaging/rpm/vendor.sh" "$version")
rpmbuild -ba --define "_topdir $HOME/rpmbuild" packaging/rpm/waylandshot.spec
```

## Fedora COPR

One-time setup:

1. Sign in at <https://copr.fedorainfracloud.org> with a Fedora account.
2. Create a project named `waylandshot`. Select the current Fedora releases and Rawhide
   (x86_64 and aarch64). Rust 2024 needs Fedora 42 or newer.
3. Copy the API configuration from <https://copr.fedorainfracloud.org/api/> into the repository
   secret `COPR_CONFIG`. The token expires after 180 days; renew the secret then.
4. For another project name, set the repository variable `COPR_PROJECT`.

From then on the release workflow builds a source RPM for each release and submits it.

Users install with:

```sh
sudo dnf copr enable vanlueckn/waylandshot
sudo dnf install waylandshot
```

## openSUSE Build Service

One-time setup:

1. Create an account at <https://build.opensuse.org>.
2. Create the package `waylandshot` in your home project (`home:<user>`), and add the
   repositories `openSUSE_Tumbleweed` and, if wanted, `openSUSE_Slowroll` and
   `openSUSE_Leap_16.0` (Leap 15 has a GTK that is too old). In `osc`:
   `osc meta pkg -e home:<user> waylandshot`.
3. Set the repository secrets `OBS_USERNAME` and `OBS_PASSWORD`. For a project other than
   `home:<user>`, set the repository variable `OBS_PROJECT`.

From then on the release workflow commits the spec, `_constraints` (the Rust build needs more
memory than OBS gives by default) and both tarballs for each release, and OBS rebuilds.

Users install with `opi waylandshot`, or add the repository shown on the package's page.

Later the package can be submitted to `X11:Wayland` or another devel project and from there to
openSUSE Factory, so it ships with Tumbleweed itself.

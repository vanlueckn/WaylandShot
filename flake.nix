{
  description = "ShareX-style screenshot, screen recording and upload tool for Wayland";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      inherit (nixpkgs) lib;
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = f: lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      # packaging/nix/package.nix builds a tagged release; here it builds this checkout.
      packages = forAllSystems (pkgs: {
        waylandshot = (pkgs.callPackage ./packaging/nix/package.nix { }).overrideAttrs {
          version = (lib.importTOML ./Cargo.toml).package.version;
          src = lib.fileset.toSource {
            root = ./.;
            fileset = lib.fileset.unions [
              ./.cargo
              ./Cargo.toml
              ./Cargo.lock
              ./data
              ./examples
              ./src
            ];
          };
          cargoDeps = pkgs.rustPlatform.importCargoLock { lockFile = ./Cargo.lock; };
        };
        default = self.packages.${pkgs.stdenv.hostPlatform.system}.waylandshot;
      });

      overlays.default = final: _prev: {
        waylandshot = self.packages.${final.stdenv.hostPlatform.system}.waylandshot;
      };

      formatter = forAllSystems (pkgs: pkgs.nixfmt);
    };
}

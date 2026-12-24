{
  description = "Retire Finder and Spotlight on a Mac that has replacements for both";

  # The last nixpkgs release for Intel Macs as well as Apple silicon.
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-26.05-darwin";

  outputs =
    { self, nixpkgs }:
    let
      each =
        f:
        nixpkgs.lib.genAttrs [ "aarch64-darwin" "x86_64-darwin" ] (
          system: f nixpkgs.legacyPackages.${system}
        );
    in
    {
      # nix run github:cognivore/deshitify-mac-scripts -- --help
      packages = each (pkgs: {
        default = pkgs.stdenv.mkDerivation {
          name = "retire-finder";
          src = ./retire-finder.rs;
          dontUnpack = true;
          nativeBuildInputs = [ pkgs.rustc ];
          nativeCheckInputs = [
            pkgs.clippy
            pkgs.rustfmt
          ];
          buildPhase = ''
            rustc --edition 2021 -O -o retire-finder $src
          '';
          doCheck = true;
          checkPhase = ''
            rustfmt --edition 2021 --check $src
            clippy-driver --edition 2021 -D warnings --emit=metadata -o lint.rmeta $src
            rustc --edition 2021 --test -o tests $src && ./tests
          '';
          installPhase = ''
            install -Dm755 -t $out/bin retire-finder
          '';
          meta.mainProgram = "retire-finder";
        };
      });

      checks = each (pkgs: {
        retire-finder = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      });

      devShells = each (pkgs: {
        default = pkgs.mkShell {
          packages = [
            pkgs.cargo
            pkgs.clippy
            pkgs.rust-script
            pkgs.rustc
            pkgs.rustfmt
          ];
        };
      });
    };
}

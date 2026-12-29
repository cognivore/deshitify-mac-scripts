{
  description = "Scripts to turn off unwanted macOS services (Finder, Spotlight, Siri)";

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
      buildScript =
        pkgs: name: src:
        pkgs.stdenv.mkDerivation {
          inherit name src;
          dontUnpack = true;
          nativeBuildInputs = [ pkgs.rustc ];
          nativeCheckInputs = [
            pkgs.clippy
            pkgs.rustfmt
          ];
          buildPhase = ''
            rustc --edition 2021 -O -o ${name} $src
          '';
          doCheck = true;
          checkPhase = ''
            rustfmt --edition 2021 --check $src
            clippy-driver --edition 2021 -D warnings --emit=metadata -o lint.rmeta $src
            rustc --edition 2021 --test -o tests $src && ./tests
          '';
          installPhase = ''
            install -Dm755 -t $out/bin ${name}
          '';
          meta.mainProgram = name;
        };
    in
    {
      # nix run github:cognivore/deshitify-mac-scripts -- --help
      # nix run github:cognivore/deshitify-mac-scripts#retire-siri -- --help
      packages = each (
        pkgs:
        let
          retire-finder = buildScript pkgs "retire-finder" ./retire-finder.rs;
          retire-siri = buildScript pkgs "retire-siri" ./retire-siri.rs;
        in
        {
          inherit retire-finder retire-siri;
          default = retire-finder;
        }
      );

      checks = each (pkgs: {
        retire-finder = self.packages.${pkgs.stdenv.hostPlatform.system}.retire-finder;
        retire-siri = self.packages.${pkgs.stdenv.hostPlatform.system}.retire-siri;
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

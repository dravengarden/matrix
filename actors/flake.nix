{
  description = "Matrix TypeScript development on Apple silicon";

  # Read just the public tool pins. Never evaluate the release flake or
  # resolve the Cargo workspace, even when entering a fresh checkout.
  outputs = { self }:
    let
      lock = builtins.fromJSON (builtins.readFile ../flake.lock);
      pkgs = import (builtins.fetchTree lock.nodes.nixpkgs.locked) {
        system = "aarch64-darwin";
      };
      bunVersion = (import ../nix/bun.nix { inherit pkgs; }).version;
      nodeVersion = (import ../nix/nodejs.nix { inherit pkgs; }).version;
      bun = pkgs.bun.overrideAttrs (_: {
        version = bunVersion;
        src = pkgs.fetchurl {
          url = "https://github.com/oven-sh/bun/releases/download/bun-v${bunVersion}/bun-darwin-aarch64.zip";
          sha256 = "f194c2c97c18cf3b1e55b5be86bcc6f31d8fb614e196da266986df44027e6e67";
        };
      });
      node = pkgs.stdenvNoCC.mkDerivation {
        pname = "nodejs";
        version = nodeVersion;
        src = pkgs.fetchurl {
          url = "https://nodejs.org/dist/v${nodeVersion}/node-v${nodeVersion}-darwin-arm64.tar.xz";
          sha256 = "b44dda7ea8b483f634fc68905757ce3f75f20a52467d748a12dfc364eb605960";
        };
        dontBuild = true;
        dontConfigure = true;
        installPhase = "install -Dm755 bin/node $out/bin/node";
      };
    in {
      devShells.aarch64-darwin.default = pkgs.mkShellNoCC {
        # check.sh uses mapfile -d, timeout, sha256sum, mktemp -p and sed -i.
        packages = with pkgs; [
          bash coreutils diffutils findutils gnused git just
        ] ++ [ bun node ];
        MATRIX_BUN_VERSION = bunVersion;
        MATRIX_NODE_VERSION = nodeVersion;
      };
    };
}

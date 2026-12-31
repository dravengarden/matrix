# The products of the tree in `directory` and their derivations. Revision and
# date are fixed, so two trees compare equal exactly when their builds take the
# same inputs. `side` is "old", or "new" for the tree of a composed commit.
{ directory, side }:
let
  root = builtins.path { path = directory; name = "source"; };
  inherit (builtins.getFlake "path:${builtins.unsafeDiscardStringContext root}") inputs;
  self = { outPath = root; rev = "0000000000000000000000000000000000000000"; lastModified = 1000000000; };
  packages = ((import "${root}/flake.nix").outputs (inputs // { inherit self; })).packages.x86_64-linux;
  # The expressions of the new system take the project as an argument.
  project = { inherit inputs; inherit (self) rev; packages.x86_64-linux = packages; };
  pkgs = import inputs.nixpkgs { system = "x86_64-linux"; overlays = [ inputs.rust-overlay.overlays.default ]; };
  rust = pkgs.rust-bin.fromRustupToolchainFile "${root}/rust-toolchain.toml";
  products = if side == "old"
    # Each product has two names. The other one is the same derivation.
    then builtins.removeAttrs packages (builtins.filter
      (name: packages ? ${builtins.replaceStrings [ "matrix" ] [ "cowboy" ] name} && builtins.match "matrix.*" name != null)
      (builtins.attrNames packages))
    else {
      page = packages.cowboy-web;
      worker = import "${root}/nix/next-machine-copy/worker.nix" { inherit project; };
      machine = import "${root}/nix/next-machine-copy" { inherit project; };
      service = pkgs.callPackage "${root}/next" {
        rustPlatform = pkgs.makeRustPlatform { cargo = rust; rustc = rust; };
      };
    };
  # A product that refuses to build here has no derivation.
  drv = p: let r = builtins.tryEval p.drvPath; in if r.success then builtins.unsafeDiscardStringContext r.value else null;
in builtins.mapAttrs (_: drv) products

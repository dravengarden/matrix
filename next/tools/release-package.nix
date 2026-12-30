let
  root = (builtins.getFlake ("git+file://" + builtins.getEnv "PWD")).outPath;
  inputs = (builtins.getFlake ("git+file://" + builtins.getEnv "PWD")).inputs;
  pkgs = import inputs.nixpkgs {
    system = "x86_64-linux";
    overlays = [ inputs.rust-overlay.overlays.default ];
  };
  rust = pkgs.rust-bin.fromRustupToolchainFile (root + "/rust-toolchain.toml");
  rustPlatform = pkgs.makeRustPlatform { cargo = rust; rustc = rust; };
  package = pkgs.callPackage (root + "/next") { inherit rustPlatform; };
in package

# These are the actual service and installer expressions, with no test overrides.
let
  project = builtins.getFlake ("git+file://" + builtins.getEnv "PWD");
  root = project.outPath;
  pkgs = import project.inputs.nixpkgs {
    system = "x86_64-linux";
    overlays = [ project.inputs.rust-overlay.overlays.default ];
  };
  rust = pkgs.rust-bin.fromRustupToolchainFile (root + "/rust-toolchain.toml");
  rustPlatform = pkgs.makeRustPlatform { cargo = rust; rustc = rust; };
  input = key: builtins.storePath (builtins.getEnv key);
in rec {
  service = pkgs.callPackage (root + "/next") { inherit rustPlatform; };
  workspaceTests = service.overrideAttrs (_: { doCheck = true; });
  installer = pkgs.callPackage (root + "/next/install") {
    package = input "SERVICE";
    page = input "PAGE";
    session = input "SESSION";
  };
}

# The service program and the installation around it, from one commit. `rev` decides everything but the page and the Packs.
{ rev, plain ? false, repo ? "/home/draven/columbus/matrix", service ? null, before ? null, thin ? false, upload ? null, session ? null }:
let
  flake = builtins.getFlake "git+file://${repo}?rev=${rev}&allRefs=1";
  pkgs = import flake.inputs.nixpkgs { system = "x86_64-linux"; overlays = [ flake.inputs.rust-overlay.overlays.default ]; };
  rust = pkgs.rust-bin.fromRustupToolchainFile (flake.outPath + "/rust-toolchain.toml");
  workspace = import (flake.outPath + "/next");
  share = builtins.storePath before + "/share/matrix-next";
  # From this commit on every release admits Claude with its own sign-in. The
  # configuration still decides whether there is such an account.
  opened = pkgs.lib.optionalAttrs (builtins.pathExists (flake.outPath + "/next/plugins/claude-code/account-own.json")) {
    claudeOpen = true;
  };
  # The session Pack of the release before, unless this release brings its own.
  pack = if session == null then share + "/session" else builtins.storePath session;
in {
  # Only the program. service.py runs the tests of the same commit beside it and lets nothing go live without them.
  package = (pkgs.callPackage workspace ({
    rustPlatform = pkgs.makeRustPlatform { cargo = rust; rustc = rust; };
  } // opened // pkgs.lib.optionalAttrs (builtins.functionArgs workspace ? releaseLayer) {
    # Repacking older revisions still uses their original build.
    releaseLayer = !plain;
  })).overrideAttrs { doCheck = false; };
  # The page inside is that of the release before. service.json names the page that is shown. It was checked when it was
  # released, with the rules of its own commit: those of this one can ask for a newer form.
  installation = if thin then pkgs.callPackage (flake.outPath + "/next/install/service-only.nix") (opened // {
    workspace = builtins.storePath service;
    retained = share;
    session = pack;
    pinnedUpload = if upload == null then null else builtins.storePath upload;
  }) else (pkgs.callPackage (flake.outPath + "/next/install") (opened // {
    package = builtins.storePath service; page = share + "/page"; session = pack;
    # The approved provider packs, byte for byte. A new one needs its signature and an update of its own.
    retained = share;
  })).overrideAttrs (old: {
    buildCommand = with pkgs.lib; concatStringsSep "\n" (filter (line: !hasInfix "check-pages.py" line) (splitString "\n" old.buildCommand));
  });
}

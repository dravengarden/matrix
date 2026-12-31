# The service program and the installation around it, from one commit. `rev` decides everything but the page and the Pack.
{ rev, repo ? "/home/draven/columbus/matrix", service ? null, before ? null }:
let
  flake = builtins.getFlake "git+file://${repo}?rev=${rev}&allRefs=1";
  pkgs = import flake.inputs.nixpkgs { system = "x86_64-linux"; overlays = [ flake.inputs.rust-overlay.overlays.default ]; };
  rust = pkgs.rust-bin.fromRustupToolchainFile (flake.outPath + "/rust-toolchain.toml");
  share = builtins.storePath before + "/share/matrix-next";
in {
  # Only the program. service.py runs the tests of the same commit beside it and lets nothing go live without them.
  package = (pkgs.callPackage (flake.outPath + "/next") { rustPlatform = pkgs.makeRustPlatform { cargo = rust; rustc = rust; }; }).overrideAttrs { doCheck = false; };
  # The page inside is that of the release before. service.json names the page that is shown. It was checked when it was
  # released, with the rules of its own commit: those of this one can ask for a newer form.
  installation = (pkgs.callPackage (flake.outPath + "/next/install") {
    package = builtins.storePath service; page = share + "/page"; session = share + "/session";
  }).overrideAttrs (old: {
    buildCommand = with pkgs.lib; concatStringsSep "\n" (filter (line: !hasInfix "check-pages.py" line) (splitString "\n" old.buildCommand));
  });
}

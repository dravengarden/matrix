# Filtered Machine source from 68e580ad7ad79c634f211474a3e522253b27a265.
# This expression is deliberately outside the service and the release matrix.
{ project ? builtins.getFlake (toString ../..) }:
let
  pkgs = project.inputs.nixpkgs.legacyPackages.x86_64-linux;
  bun = import ../bun.nix { inherit pkgs; };
  runtime = pkgs.lib.makeBinPath [ pkgs.openssh pkgs.gh bun pkgs.python3 pkgs.iproute2 ];
  machine = project.packages.x86_64-linux.cowboy-machine;
  select = "--locked --no-default-features --features machine-host -p matrix-machine --bin matrix-machine";
in
machine.overrideAttrs (old: {
  pname = "next-machine-copy-release";
  patches = (old.patches or []) ++ [ ./copy.patch ./questions.patch ];
  patchFlags = [ "-p1" "--fuzz=0" ];
  postPatch = (old.postPatch or "") + ''
    cp ${./isolated.rs} components/machine/src/machine_cli/isolated.rs
  '';
  buildPhase = ''
    runHook preBuild
    cargoWithProfile clippy ${select} -- -D warnings -D clippy::let_underscore_future -A clippy::assert_is_empty
    cargoBuildLog=$(mktemp cargoBuildLogXXXX.json)
    cargoWithProfile build --message-format json-render-diagnostics ${select} >"$cargoBuildLog"
    runHook postBuild
  '';
  postInstall = ''
    mv "$out/bin/matrix-machine" "$out/bin/next-machine-copy"
    wrapProgram "$out/bin/next-machine-copy" --prefix PATH : ${runtime}
  '';
  meta = { mainProgram = "next-machine-copy"; };
})

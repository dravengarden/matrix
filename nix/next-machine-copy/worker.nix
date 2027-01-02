# Select only for new sessions on the isolated Machine.
{ project ? builtins.getFlake ("git+file://" + toString ../..) }:
let
  pkgs = project.inputs.nixpkgs.legacyPackages.x86_64-linux;
  base = project.packages.x86_64-linux.cowboy;
  build = base.overrideAttrs (old: {
    pname = "next-acp-worker";
    patches = (old.patches or []) ++ [ ./worker.patch ./paid.patch ./once.patch ];
    patchFlags = [ "-p1" "--fuzz=0" ];
    postPatch = (old.postPatch or "") + ''
      cp ${./quota.rs} src/acp_quota.rs
    '';
    cargoExtraArgs = "--locked -p cowboy --bin matrix-acp-worker";
    postInstall = "";
    postFixup = ''
      test -x "$out/bin/matrix-acp-worker"
      ln -s matrix-acp-worker "$out/bin/cowboy-acp-worker"
    '';
    meta.mainProgram = "matrix-acp-worker";
  });
  generation = builtins.hashString "sha256"
    (base.workerGeneration + ":" + builtins.hashFile "sha256" ./worker.patch
     + ":" + builtins.hashFile "sha256" ./paid.patch
     + ":" + builtins.hashFile "sha256" ./once.patch
     + ":" + builtins.hashFile "sha256" ./quota.rs);
in pkgs.runCommand "next-worker" {
  passthru.workerGeneration = "worker-" + builtins.substring 0 20 generation;
  meta.mainProgram = "matrix-acp-worker";
} ''
  install -Dm755 ${build}/bin/matrix-acp-worker "$out/bin/matrix-acp-worker"
''

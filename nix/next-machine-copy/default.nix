# Filtered Machine source from 68e580ad7ad79c634f211474a3e522253b27a265.
# This expression is deliberately outside the service and the release matrix.
{ project ? builtins.getFlake ("git+file://" + toString ../..), registeredWorker ? null, checkoutWriter ? false }:
assert registeredWorker == null || (
  builtins.match "[a-zA-Z0-9._-]{1,128}" registeredWorker.generation != null
  && builtins.match "/nix/store/[a-z0-9]{32}-[a-zA-Z0-9+._-]+" (toString registeredWorker.package) != null
);
let
  pkgs = project.inputs.nixpkgs.legacyPackages.x86_64-linux;
  bun = import ../bun.nix { inherit pkgs; };
  runtime = pkgs.lib.makeBinPath [ pkgs.openssh pkgs.gh bun pkgs.python3 pkgs.iproute2 ];
  checkout = import ./checkout.nix { inherit pkgs; };
  readerGit = import ./checkout.nix { inherit pkgs; reader = true; };
  machine = project.packages.x86_64-linux.cowboy-machine;
  # Ship the matching gateway client alongside the resident. Older clients
  # abandon calls.wait after 15 s even when the requested wait is longer.
  select = "--locked --no-default-features --features machine-host -p matrix-machine --bin matrix-machine -p matrix-cli --bin matrix";
in
machine.overrideAttrs (old: {
  pname = "next-machine-copy-release";
  NEXT_CHECKOUT_WRITER_REVISION = if checkoutWriter then project.rev else null;
  patches = (old.patches or []) ++ [ ./copy.patch ./questions.patch ./checkout.patch ./storage.patch ./person-only.patch ./address.patch ]
    ++ pkgs.lib.optional (registeredWorker != null) ./registered.patch;
  patchFlags = [ "-p1" "--fuzz=0" ];
  postPatch = (old.postPatch or "") + ''
    substituteInPlace components/store/src/session_workspace/{git_transport,fork}.rs \
      --replace-fail 'let mut command = Command::new("git");' 'let mut command = Command::new("${checkout}");'
    # Let the process group deadline (45s + 1s to kill) return its reason
    # before the Rust wait expires. Two remote steps still fit in 240s.
    substituteInPlace components/store/src/session_workspace/git_transport.rs \
      --replace-fail 'GIT_TIMEOUT: Duration = Duration::from_secs(30)' 'GIT_TIMEOUT: Duration = Duration::from_secs(50)'
    substituteInPlace components/machine/src/machine_cli/execution/risk_profile.rs \
      components/store/src/managed_calls/snapshot.rs \
      --replace-fail 'Command::new("git")' 'Command::new("${readerGit}")'
    ${pkgs.lib.optionalString (registeredWorker != null) ''
      test -x ${registeredWorker.package}/bin/matrix-acp-worker
      substituteInPlace components/machine/src/machine_broker.rs \
        --replace-fail '@NEXT_GENERATION@' '${registeredWorker.generation}' \
        --replace-fail '@NEXT_WORKER@' '${registeredWorker.package}/bin/matrix-acp-worker'
    ''}
    # The browser on ovh-us runs beside the old Machine. Its host rules have
    # names of their own (next/install/browser-policy.py).
    substituteInPlace components/machine/src/machine_browser/host.rs \
      --replace-fail '_PROFILE: &str = "cowboy-browser-' '_PROFILE: &str = "matrix-next-browser-'
    cat ${./writer.rs} >> src/session_deletion_admission/owner_writer.rs
    substituteInPlace src/session_deletion_admission/owner_writer.rs \
      --replace-fail '    admitted_dataset(Dataset::Deletion, namespace, machine)' \
        '    if option_env!("NEXT_CHECKOUT_WRITER_REVISION").is_some() { checkout_admitted(namespace,machine) } else { admitted_dataset(Dataset::Deletion, namespace, machine) }'
    cat ${./retire.rs} >> components/store/src/session_workspace/reclaim.rs
    cat ${./terminal.rs} >> components/machine/src/machine_broker/deleted_session_cleanup.rs
    cp ${./checkout.rs} components/machine/src/machine_cli/checkout.rs
    cp ${./isolated.rs} components/machine/src/machine_cli/isolated.rs
    cp ${./address.rs} components/machine/src/machine_cli/address.rs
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

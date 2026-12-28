# Filtered Machine source from 68e580ad7ad79c634f211474a3e522253b27a265.
# This expression is deliberately outside the service and the release matrix.
{ project ? builtins.getFlake (toString ../..), registeredWorker ? null }:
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
  terminal = import ./terminal.nix { inherit pkgs; };
  select = "--locked --no-default-features --features machine-host -p matrix-machine --bin matrix-machine";
in
machine.overrideAttrs (old: {
  pname = "next-machine-copy-release";
  patches = (old.patches or []) ++ [ ./copy.patch ./questions.patch ]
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
    substitute ${./terminal.rs} components/machine/src/machine_cli/terminal.rs \
      --replace-fail '@supervisor@' '${terminal}'
    substituteInPlace components/machine/src/machine_cli.rs \
      --replace-fail 'mod isolated;' 'mod isolated; mod terminal;' \
      --replace-fail 'let payload = if adapter == crate::machine_protocol::session_code::ADAPTER {' \
        'if adapter == "owner-terminal" { return terminal::handle(payload).await.map_err(|_| anyhow::anyhow!("terminal unavailable")); }
        let payload = if adapter == crate::machine_protocol::session_code::ADAPTER {'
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

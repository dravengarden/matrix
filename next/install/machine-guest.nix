# Only the Machine user unit and a synthetic resident. No service build.
{ pkgs }:
let
  units = pkgs.callPackage ./machine.nix {
    package = pkgs.writeShellScriptBin "matrix-next-files" "exit 1";
  };
  fake = pkgs.writeShellScriptBin "next-machine-copy" ''
    set -eu
    test -z "''${NEXT_MACHINE_ID-}"
    test "$XDG_RUNTIME_DIR" = /run/user/1100
    test -z "''${NEXT_WORKSPACE_STORAGE_ROOTS-}"
    [[ " $* " == *" --workspace-storage-root=/source=/storage "* ]]
    test "$TMPDIR" = /tmp
    test "$XDG_CACHE_HOME" = /var/tmp
    test "$CARGO_BUILD_JOBS" = 3
    [[ " $* " == *" --max-sessions 4 "* ]]
    [[ " $* " == *" --code-adapter-socket=$XDG_RUNTIME_DIR/matrix-next-01/files.sock"* ]]
    test "$(readlink state/bootstrap/cowboy-code-adapter)" = ${units}/bin/matrix-next-files
    test -d "$XDG_RUNTIME_DIR/matrix-next-01"
    test ! -e "$XDG_RUNTIME_DIR/matrix-next-01/stale"
    touch "$XDG_RUNTIME_DIR/matrix-next-01/stale"
    grep -q '=/source"' config/workspaces.json
    printf '%s\n' "$*" >> state/starts
    for arg in "$@"; do
      case "$arg" in
        --enrollment-token-file=*)
          test ! -e state/machine-id
          test -s "''${arg#*=}"
          echo fixture > state/machine-id
          unlink "''${arg#*=}"
          ;;
      esac
    done
    test -s state/machine-id
    echo ready >> state/ready
    exec sleep infinity
  '';
in pkgs.testers.runNixOSTest {
  name = "matrix-next-machine-reboot";
  nodes.guest = {
    users.users.runner = { isNormalUser = true; uid = 1100; linger = true; };
    virtualisation.memorySize = 1024;
  };
  testScript = ''
    guest.start()
    guest.wait_for_unit("user@1100.service")
    root = "/home/runner/.config/matrix-next-machine"
    ctl = "systemctl --user -M runner@.host"
    unit = "matrix-next-machine.service"
    guest.succeed(f"""
      set -eu
      mkdir -p {root}/{{pins,state,worktrees,config}} /home/runner/.config/systemd/user
      cd {root}
      ln -s ${fake} pins/machine
      cp ${units}/lib/systemd/user/{unit} ../systemd/user/
      echo '{{"machines":{{"fixture":""}},"projects":[{{"machine":"fixture","source_path":"/source"}}]}}' >/tmp/fixture.json
      ${units}/bin/matrix-next-workspaces /tmp/fixture.json fixture config/workspaces.json
      printf '%s\n' NEXT_MACHINE_ID=fixture NEXT_SERVICE_ID=test NEXT_URL=test NEXT_WORKER=${pkgs.coreutils}/bin/true NEXT_GENERATION=test NEXT_MAX_SESSIONS=4 NEXT_TMPDIR=/tmp NEXT_XDG_CACHE_HOME=/var/tmp NEXT_CARGO_BUILD_JOBS=3 NEXT_FILES=${units}/bin/matrix-next-files >config/resident.env
      mkdir -p /source/.git /storage
      echo cowboy-workspace-storage-v1 >/storage/.cowboy-storage
      chown -R runner:users /source /storage
      echo NEXT_WORKSPACE_STORAGE_ROOTS=/source=/storage >>config/resident.env
      echo fixture > config/enroll.once
      chown -R runner:users /home/runner/.config
      {ctl} daemon-reload
      {ctl} enable --now {unit}
    """)

    def ready(count: int, timeout: int = 60) -> None:
        guest.wait_until_succeeds(f"test $(wc -l < {root}/state/ready) = {count}", timeout=timeout)
        guest.succeed(f"{ctl} is-enabled {unit} && {ctl} is-active {unit}")
        guest.succeed(f"cd {root} && test $(grep -c -- --enrollment-token-file state/starts) = 1")
        guest.succeed(f"cd {root} && test ! -e config/enroll.pending && test ! -e config/enroll.once")

    ready(1)
    guest.succeed(f"{ctl} kill --signal=KILL {unit}")
    ready(2)
    before = guest.succeed("cat /proc/sys/kernel/random/boot_id")
    guest.shutdown()
    guest.start()
    guest.wait_for_unit("user@1100.service")
    assert guest.succeed("cat /proc/sys/kernel/random/boot_id") != before
    ready(3)
    # A late mount must recover without reset-failed or a second enrollment.
    guest.succeed(f"{ctl} stop {unit} && mv /storage /late && {ctl} start {unit}")
    guest.wait_until_succeeds("journalctl -b --no-pager | grep -F 'workspace storage unavailable at /storage, retry after mount'")
    guest.succeed(f"test $(wc -l < {root}/state/starts) = 3 && test ! -e /storage")
    guest.succeed("mv /late /storage")
    ready(4, timeout=110)
    guest.succeed(f"{ctl} stop {unit}")
    guest.succeed(f"cd {root} && mv state/machine-id config/enroll.pending && touch config/enroll.once")
    guest.succeed(f"{ctl} start {unit}")
    guest.wait_until_succeeds(f"{ctl} is-failed {unit}")
    guest.succeed(f"test $({ctl} show -p ExecMainStatus --value {unit}) = 78")
    guest.succeed(f"test $(wc -l < {root}/state/starts) = 4")
  '';
}

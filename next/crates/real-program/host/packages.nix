{ repetition ? 1, search ? false, pkgs, host, python, acpWorker, candidate, packages, suite, setup }:
assert builtins.elem suite [ "codex-empty" "codex-empty-hold" "codex-workspace" "codex-projects" "codex-adapter" "codex-use" "codex-fresh" "codex-roots-refusal" "codex-timer" "codex-pressure" "codex-messages" "codex-pacing" "codex-start-loss" "codex-upgrade" "codex-reask" "codex-local-gap" "codex-uncertain" "codex-end" "codex-recovery" "codex-resend" "codex-seventy" "codex-crash" "codex-frames" "codex" "startup" "antigravity" "normal" "refusals" "codex-refusals" "codex-login" "codex-thread" "codex-number" "codex-control" "codex-stop" "codex-drain" "codex-hold" "codex-background" ];
assert acpWorker != null;
let
  worker = pkgs.writeShellScript "guest-acp-worker" ''
    exec ${python}/bin/python3 -u /etc/worker.py ${acpWorker}/bin/matrix-acp-worker ${python}/bin/python3 "$@"
  '';
in
pkgs.testers.runNixOSTest {
  name = "guest-installed-providers";
  nodes.guest = {
    imports = [ host ];
    networking.dhcpcd.denyInterfaces = [ "offline" ];
    virtualisation.vlans = [ ];
    virtualisation.writableStore = true;
    boot.kernelModules = [ "dummy" ];
    environment.systemPackages = [ pkgs.gitMinimal pkgs.iproute2 ];
    environment.etc."floor.sh".source = ./floor.sh;
    virtualisation.diskSize = 6000;
    environment.etc."release-worker".source = "${acpWorker}/bin/matrix-acp-worker";
    environment.etc."installed.py".source = ./installed.py;
    environment.etc."projects.py".source = ./projects.py;
    environment.etc."interrupted.py".source = ./interrupted.py;
    environment.etc."places.py".source = ./places.py;
    environment.etc."conversation.py".source = ./conversation.py;
    environment.etc."cuts.py".source = ./cuts.py;
    environment.etc."resend.py".source = ./resend.py;
    environment.etc."hold.py".source = ./hold.py;
    environment.etc."crash.py".source = ./crash.py;
    environment.etc."recovery.py".source = ./recovery.py;
    environment.etc."seventy.py".source = ./seventy.py;
    environment.etc."background.py".source = ./background.py;
    environment.etc."native.py".source = ./native.py;
    # The adapter relaunches process.execPath. Give the packaged Node
    # its own interpreter in this guest, like the service fixture.
    environment.etc."adapter-node" = pkgs.lib.mkIf (suite == "codex-background") {
      source = pkgs.runCommand "adapter-node" {
        nativeBuildInputs = [ pkgs.patchelf ];
      } ''
        cp ${packages.codex}/runtime/acp_runtime-node/bin "$out"
        chmod +wx "$out"
        patchelf --set-interpreter ${pkgs.stdenv.cc.bintools.dynamicLinker} \
          --set-rpath ${pkgs.lib.makeLibraryPath [ pkgs.stdenv.cc.cc.lib pkgs.glibc ]} "$out"
      '';
    };
    environment.etc."login.py".source = ./login.py;
    environment.etc."refusals.py".source = ./refusals.py;
    environment.etc."worker.py".source = ./worker.py;
    environment.etc."acp.py".source = ./acp.py;
  };
  testScript = ''
    print("Independent boot ${toString repetition}")
    guest.start()
    guest.wait_for_unit("user@1000.service")
    guest.succeed("${setup}", "for dev in /sys/class/net/eth*; do ip link set $(basename $dev) down; done")
    if "${suite}" in ("antigravity", "normal"):
        guest.succeed("bash /etc/floor.sh")
    cuts = "${suite}" in ("codex-stop", "codex-drain")
    if cuts and ${if search then "True" else "False"}:
        guest.succeed("touch /run/search-cuts")
    status, output = guest.execute(
        "set -o pipefail; "
        "runuser -u fixture -- env XDG_RUNTIME_DIR=/run/user/1000 "
        "${pkgs.lib.optionalString (suite == "codex-login") "systemd-run --user --pipe --wait --collect -p Delegate=yes "}"
        "${python}/bin/python3 -u /etc/installed.py "
        "${candidate}/bin/next-machine-copy ${worker} ${suite} ${packages.codex} ${pkgs.lib.optionalString (builtins.elem suite ["antigravity" "normal" "refusals"]) (toString packages.antigravity)}"
        + (" 2>&1 | tee /dev/ttyS0" if cuts else ""),
        timeout=2400)
    if not cuts:
        print(output)
    else:
        # /dev/console can select tty0. Keep a compact, clean summary too.
        for line in output.splitlines():
            if line.startswith(("failed cut", "held unknown", "first visible", "codex-", "AssertionError")):
                print("summary", line[:320])
    guest.succeed("test ! -e /run/user/1000/story/codex/overlap")
    if "${suite}" in ("codex-thread", "codex-number", "codex-control"):
        for frame in guest.succeed("cat /run/user/1000/story/codex/worker-events.jsonl").splitlines():
            print("guest-worker-frame", frame)
    assert status == 0
  '';
}

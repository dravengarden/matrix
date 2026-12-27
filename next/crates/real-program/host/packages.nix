{ pkgs, host, python, acpWorker, candidate, packages, suite, setup }:
assert builtins.elem suite [ "paired-holds" "paired-recovery" "floor-story" "codex" "startup" "antigravity" "normal" "refusals" "codex-refusals" "codex-login" "codex-thread" "codex-number" "codex-control" ];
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
    environment.systemPackages = [ pkgs.iproute2 ];
    environment.etc."paired.py".source = ./paired.py;
    environment.etc."floor_story.py".source = ./floor_story.py;
    environment.etc."floor.sh".source = ./floor.sh;
    virtualisation.diskSize = 6000;
    environment.etc."release-worker".source = "${acpWorker}/bin/matrix-acp-worker";
    environment.etc."installed.py".source = ./installed.py;
    environment.etc."conversation.py".source = ./conversation.py;
    environment.etc."login.py".source = ./login.py;
    environment.etc."refusals.py".source = ./refusals.py;
    environment.etc."worker.py".source = ./worker.py;
    environment.etc."acp.py".source = ./acp.py;
  };
  testScript = if builtins.elem suite ["paired-holds" "paired-recovery"] then ''
    home = "/run/user/1000/story"
    run = ("runuser -u fixture -- env XDG_RUNTIME_DIR=/run/user/1000 "
           "systemd-run --user -p Delegate=yes --unit=paired "
           "${python}/bin/python3 -u /etc/paired.py "
           "${candidate}/bin/next-machine-copy ${worker} floor-story ${packages.codex} ${packages.antigravity} ${suite}")
    for phase in (["cut", "recovered"] if "${suite}" == "paired-recovery" else ["holds"]):
        guest.start()
        guest.wait_for_unit("user@1000.service")
        guest.succeed("touch /run/real-program-guest",
                      "for dev in /sys/class/net/eth*; do ip link set $(basename $dev) down; done",
                      "install -d -o fixture -m700 /var/lib/story " + home,
                      "mount --bind /var/lib/story " + home)
        if phase != "recovered":
            guest.succeed("${setup}", "bash /etc/floor.sh", "cp -L /etc/guest-floor /var/lib/policy")
        else:
            guest.succeed("bash /etc/floor.sh restore",
                          "rm -f " + home + "/antigravity/{broker,usage}")
        guest.succeed(run)
        try:
            guest.wait_until_succeeds("test -f " + home + "/" + phase +
                " || ! systemctl --machine=fixture@.host --user is-active --quiet paired", timeout=180)
            guest.succeed("test -f " + home + "/" + phase)
        finally:
            print(guest.succeed("journalctl -b --no-pager _SYSTEMD_USER_UNIT=paired.service | tail -60"))
        if phase == "cut":
            guest.succeed("sync")
            guest.crash()
  '' else ''
    guest.start()
    guest.wait_for_unit("user@1000.service")
    guest.succeed("${setup}", "for dev in /sys/class/net/eth*; do ip link set $(basename $dev) down; done")
    if "${suite}" in ("antigravity", "normal", "floor-story"):
        guest.succeed("bash /etc/floor.sh")
    if "${suite}" == "floor-story":
        guest.succeed("systemd-run --unit=guest-route ${pkgs.bash}/bin/bash -ec 'until test -f /run/user/1000/story/antigravity/change-route; do ${pkgs.coreutils}/bin/sleep .1; done; ${pkgs.iproute2}/bin/ip addr add 192.0.2.11/32 dev offline; ${pkgs.iproute2}/bin/ip route replace 1.1.1.1/32 dev offline src 192.0.2.11; ${pkgs.iproute2}/bin/ip route get 1.1.1.1; until test -f /run/user/1000/story/antigravity/restore-route; do ${pkgs.coreutils}/bin/sleep .1; done; ${pkgs.iproute2}/bin/ip route replace 1.1.1.1/32 dev offline src 192.0.2.10'")
    status, output = guest.execute(
        "runuser -u fixture -- env XDG_RUNTIME_DIR=/run/user/1000 "
        "${pkgs.lib.optionalString (builtins.elem suite ["codex-login" "floor-story"]) "systemd-run --user --pipe --wait --collect -p Delegate=yes "}"
        "${python}/bin/python3 -u /etc/installed.py "
        "${candidate}/bin/next-machine-copy ${worker} ${suite} ${packages.codex} ${pkgs.lib.optionalString (builtins.elem suite ["antigravity" "normal" "refusals" "floor-story"]) (toString packages.antigravity)}",
        timeout=300)
    print(output)
    if "${suite}" in ("codex-thread", "codex-number", "codex-control"):
        for frame in guest.succeed("cat /run/user/1000/story/codex/worker-events.jsonl").splitlines():
            print("guest-worker-frame", frame)
    assert status == 0
  '';
}

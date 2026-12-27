{ pkgs, host, python, worker, candidate, packages, suite, setup }:
assert builtins.elem suite [ "codex" "antigravity" "normal" "refusals" ];
pkgs.testers.runNixOSTest {
  name = "guest-installed-providers";
  nodes.guest = {
    imports = [ host ];
    networking.dhcpcd.denyInterfaces = [ "offline" ];
    virtualisation.vlans = [ ];
    virtualisation.writableStore = true;
    boot.kernelModules = [ "dummy" ];
    environment.systemPackages = [ pkgs.iproute2 ];
    environment.etc."floor.sh".source = ./floor.sh;
    virtualisation.diskSize = 6000;
    environment.etc."installed.py".source = ./installed.py;
  };
  testScript = ''
    guest.start()
    guest.wait_for_unit("user@1000.service")
    guest.succeed("${setup}", "for dev in /sys/class/net/eth*; do ip link set $(basename $dev) down; done")
    if "${suite}" in ("antigravity", "normal"):
        guest.succeed("bash /etc/floor.sh")
    status, output = guest.execute(
        "runuser -u fixture -- env XDG_RUNTIME_DIR=/run/user/1000 "
        "${python}/bin/python3 -u /etc/installed.py "
        "${candidate}/bin/next-machine-copy ${worker} ${suite} ${packages.codex} ${packages.antigravity}",
        timeout=300)
    print(output)
    assert status == 0
  '';
}

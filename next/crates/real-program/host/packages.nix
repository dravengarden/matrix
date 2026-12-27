{ pkgs, host, python, worker, candidate, packages, suite, setup }:
pkgs.testers.runNixOSTest {
  name = "guest-installed-providers";
  nodes.guest = {
    imports = [ host ];
    virtualisation.diskSize = 6000;
    environment.etc."installed.py".source = ./installed.py;
  };
  testScript = ''
    guest.start()
    guest.wait_for_unit("user@1000.service")
    guest.succeed("${setup}", "ip link set eth0 down")
    status, output = guest.execute(
        "runuser -u fixture -- env XDG_RUNTIME_DIR=/run/user/1000 "
        "${python}/bin/python3 -u /etc/installed.py "
        "${candidate}/bin/next-machine-copy ${worker} ${suite} ${packages.codex} ${packages.antigravity}",
        timeout=300)
    print(output)
    assert status == 0
  '';
}

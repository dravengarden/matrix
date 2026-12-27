{ pkgs, host, python, acpWorker, candidate, packages, suite, setup, executor }:
assert suite == "split";
let
  worker = pkgs.writeShellScript "guest-acp-worker" ''
    exec ${python}/bin/python3 -u /etc/worker.py ${acpWorker}/bin/matrix-acp-worker ${python}/bin/python3 "$@"
  '';
  network = {
    # Only the test VLAN, no user-mode network or default route.
    virtualisation.qemu.networkingOptions = pkgs.lib.mkForce [ ];
    virtualisation.diskSize = 6000;
    virtualisation.writableStore = true;
    environment.systemPackages = [ pkgs.iproute2 pkgs.git ];
    environment.etc."execution.json".source = executor;
  };
in pkgs.testers.runNixOSTest {
  name = "execution-code-reboot";
  nodes.guest = {
    imports = [ host network ];
    networking.firewall.allowedTCPPorts = [ 8100 ];
    environment.etc."release-worker".source = "${acpWorker}/bin/matrix-acp-worker";
    environment.etc."installed.py".source = ./installed.py;
    environment.etc."conversation.py".source = ./conversation.py;
    environment.etc."login.py".source = ./login.py;
    environment.etc."refusals.py".source = ./refusals.py;
    environment.etc."worker.py".source = ./worker.py;
    environment.etc."acp.py".source = ./acp.py;
    environment.etc."split.py".source = ./split.py;
    environment.etc."tool.py".source = ./tool.py;
    environment.etc."reboot.py".source = ./reboot.py;
  };
  nodes.code = {
    imports = [ network ];
    users.users.fixture = { isNormalUser = true; uid = 1000; linger = true; };
    virtualisation.memorySize = 2048;
    systemd.services.line.serviceConfig.ExecStart =
      "${pkgs.socat}/bin/socat TCP4-LISTEN:8101,bind=127.0.0.1,reuseaddr,fork TCP4:guest:8100,nodelay";
  };
  testScript = ''
    start_all()
    home = "/run/user/1000/story/"
    user = "runuser -u fixture -- env XDG_RUNTIME_DIR=/run/user/1000 "
    launch = user + "systemd-run --user --quiet --setenv=PATH=$PATH --unit="

    def ready(node):
        node.wait_for_unit("user@1000.service")
        node.succeed("test -z \"$(ip -4 route show default)\" && test -z \"$(ip -6 route show default)\"")

    def wait(marker):
        guest.wait_until_succeeds("test -f " + home + marker + " || systemctl is-failed user@1000.service || " + user + "systemctl --user is-failed trial.service", timeout=80)
        guest.succeed("test -f " + home + marker)

    def resident(first):
        ready(code)
        code.succeed("systemctl start line")
        code.succeed(launch + "resident ${candidate}/bin/next-machine-copy --no-browser "
                     "--machine-id code --service-id svc-" + "1"*32 +
                     " --socket /run/user/1000/broker --provider-usage-socket /run/user/1000/usage "
                     "--state-dir /var/lib/fixture/state --workspace project=/var/lib/fixture/source "
                     "--spawn-mode systemd-user --desired-generation fixture --worker-command ${pkgs.coreutils}/bin/false "
                     "--execution-config /etc/execution.json --controller-url http://127.0.0.1:8101 --max-sessions 1"
                     + (" --enrollment-token synthetic-code-machine-token" if first else ""))

    def proof():
        return code.succeed("find /var/lib/fixture/state -name proof -type f -exec cat {} +")

    ready(guest)
    ready(code)
    guest.succeed("${setup}")
    code.succeed("install -d -m700 -o fixture /var/lib/fixture{,/source,/state}",
                 user + "git init -q /var/lib/fixture/source",
                 user + "git -C /var/lib/fixture/source -c user.name=fixture -c user.email=test@example.invalid commit -qm initial --allow-empty")
    try:
        guest.succeed(launch + "trial ${python}/bin/python3 -u /etc/reboot.py "
                      "${candidate}/bin/next-machine-copy ${worker} ${suite} ${packages.codex}")
        wait("listener")
        resident(True)
        wait("reboot")
        boot = "cat /proc/sys/kernel/random/boot_id"
        before = code.succeed(boot)
        assert proof() == "once"
        code.succeed("sync")
        code.crash()
        wait("away")
        resident(False)
        assert code.succeed(boot) != before
        wait("done")
        assert proof() == "once"
        print("PASS code VM reboot, one remote write")
    finally:
        print(guest.succeed("journalctl -b --user-unit=trial.service --no-pager -o cat | tail -80 | cut -c1-240"))
        print(code.succeed("journalctl -b _UID=1000 --no-pager -n 15 | cut -c1-200"))
  '';
}

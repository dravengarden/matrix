# The supervisor coordinates fake-worker registration and the fault over
# the VM consoles. Only the two guests' private network carries the link.
{ pkgs, candidate, endpoint, python }:
let
  common = {
    virtualisation.memorySize = 1536;
    virtualisation.cores = 2;
    users.users.fixture = {
      isNormalUser = true;
      uid = 1000;
      linger = true;
    };
    environment.etc."provider.py".source = ./provider.py;
    environment.systemPackages = [ pkgs.iproute2 ];
    boot.kernelModules = [ "sch_netem" ];
  };
in pkgs.testers.runNixOSTest {
  name = "real-program-wide";
  nodes.service = {
    imports = [ common ];
    networking.firewall.allowedTCPPorts = [ 8100 ];
    environment.etc."story.py".source = ./story.py;
    environment.etc."wide.py".source = ./wide.py;
  };
  nodes.peer = {
    imports = [ common ];
    systemd.services.line = {
      serviceConfig.ExecStart = "${pkgs.socat}/bin/socat TCP4-LISTEN:8101,bind=127.0.0.1,reuseaddr,fork TCP4:service:8100";
    };
  };
  testScript = ''
    import hashlib
    import shlex
    import time

    start_all()
    home = "/run/user/1000/story"
    user = "runuser -u fixture -- env XDG_RUNTIME_DIR=/run/user/1000 "
    launch = user + "systemd-run --user --quiet --working-directory=" + home + " --setenv=PATH=$PATH --unit="
    for node in (service, peer):
        node.wait_for_unit("user@1000.service")
        node.succeed("touch /run/real-program-guest")
        node.succeed(user + "mkdir -m700 " + home)
        node.succeed("tc qdisc replace dev eth1 root netem delay 100ms")

    def wait(node, marker, timeout=25):
        node.wait_until_succeeds("test -f " + home + "/" + marker, timeout=timeout)

    def mark(node, marker):
        node.succeed(user + "touch " + home + "/" + marker)

    try:
        service.succeed(launch + "endpoint ${python}/bin/python3 -u /etc/wide.py guest ${endpoint}")
        service.wait_for_open_port(8100)
        peer.succeed(user + "mkdir -m700 " + home + "/workspace " + home + "/state")
        mark(peer, "remote")
        peer.succeed("systemctl start line")
        peer.succeed(launch + "resident ${candidate}/bin/next-machine-copy --no-browser "
                     "--machine-id node --service-id svc-" + "1"*32 +
                     " --socket " + home + "/broker --provider-usage-socket " + home + "/usage "
                     "--state-dir " + home + "/state --workspace fixture=" + home + "/workspace "
                     "--spawn-mode systemd-user --desired-generation fixture "
                     "--worker-command /run/current-system/sw/bin/false "
                     "--controller-url http://127.0.0.1:8101 --max-sessions 1")
        wait(service, "launch")
        spec = service.succeed("cat " + home + "/launch")
        peer.succeed("echo " + shlex.quote(spec) + " >" + home + "/launch")
        ns = hashlib.sha256((home + "/broker").encode()).hexdigest()[:12]
        peer.succeed(launch + "cowboy-worker-" + ns + "-n-test ${python}/bin/python3 -u /etc/provider.py")
        wait(peer, "registered")
        mark(service, "registered")
        wait(service, "adopted")
        mark(peer, "adopted")
        wait(service, "queued-offline")
        peer.succeed("systemctl stop line")
        start = time.monotonic()
        mark(peer, "offline")
        wait(peer, "produced")
        time.sleep(300)
        assert time.monotonic() - start >= 300
        assert peer.succeed("cat " + home + "/calls").splitlines() == ["first"]
        peer.succeed("systemctl start line")
        wait(service, "verified", 95)
        wait(peer, "complete")
        calls = peer.succeed("cat " + home + "/calls").splitlines()
        assert calls == ["first", "approve", "second", "stop"], calls
        print("worker calls after five minutes offline", calls)
        mark(service, "finish")
    finally:
        for node in (service, peer):
            print(node.succeed("journalctl -b _UID=1000 --no-pager -n 22"))
  '';
}

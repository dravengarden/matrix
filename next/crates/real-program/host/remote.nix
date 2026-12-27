{ pkgs, common, host, python, worker, candidate, pack, suite }:
let
  silent = suite == "silent";
  network = {
    environment.systemPackages = [ pkgs.iproute2 ];
    boot.kernelModules = [ "sch_netem" ];
  };
in pkgs.testers.runNixOSTest {
  name = if silent then "real-program-silent" else "real-program-wide";
  nodes.service = {
    imports = [ host network ];
    networking.firewall.allowedTCPPorts = [ 8100 ];
    environment.etc."remote.py".source = ./remote.py;
  };
  nodes.peer = {
    imports = [ common network ];
    systemd.services.line = {
      serviceConfig.ExecStart = "${pkgs.socat}/bin/socat TCP4-LISTEN:8101,bind=127.0.0.1,reuseaddr,fork TCP4:service:8100,nodelay";
    };
  };
  testScript = ''
    import time

    silent = ${if silent then "True" else "False"}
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

    service.succeed("cp -r ${pack} /etc/session-fixture")
    try:
        if silent:
            mark(service, "silent")
        service.succeed(launch + "endpoint ${python}/bin/python3 -u /etc/remote.py")
        wait(service, "listener")
        peer.succeed(user + "mkdir -m700 " + home + "/workspace " + home + "/state")
        mark(peer, "remote")
        peer.succeed("systemctl start line")
        peer.succeed(launch + "resident ${candidate}/bin/next-machine-copy --no-browser "
                     "--machine-id fixture --enrollment-token synthetic-one-use-token --service-id svc-0123456789abcdef0123456789abcdef" +
                     " --socket " + home + "/broker --provider-usage-socket " + home + "/usage "
                     "--state-dir " + home + "/state --workspace-config /etc/matrix-machine/workspaces.json "
                     "--spawn-mode systemd-user --desired-generation fixture "
                     "--worker-command ${worker} "
                     "--controller-url http://127.0.0.1:8101 --max-sessions 1")
        wait(service, "queued-offline")
        if silent:
            for node in (peer, service):
                node.succeed("tc qdisc change dev eth1 root netem delay 100ms loss 100%")
            mark(service, "blackhole")
        else:
            peer.succeed("systemctl stop line")
        start = time.monotonic()
        mark(peer, "offline")
        wait(peer, "produced")
        if silent:
            wait(service, "expired", 35)
            peer.succeed("systemctl is-active line")
        duration = 36 if silent else 300
        time.sleep(max(0, duration - (time.monotonic() - start)))
        assert time.monotonic() - start >= duration
        assert peer.succeed("cut -d' ' -f1 " + home + "/calls").splitlines() == ["start", "first"]
        if silent:
            for node in (service, peer):
                node.succeed("tc qdisc change dev eth1 root netem delay 100ms loss 0%")
        else:
            peer.succeed("systemctl start line")
        wait(service, "verified", 95)
        wait(peer, "complete")
        calls = peer.succeed("cat " + home + "/calls").splitlines()
        assert calls == service.succeed("cat " + home + "/expected").splitlines(), calls
        print("worker calls after", duration, "seconds offline", calls)
        mark(service, "finish")
    finally:
        for node in (service, peer):
            print(node.succeed("journalctl -b _UID=1000 --no-pager -n 22"))
  '';
}

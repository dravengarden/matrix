{ pkgs, common, host, python, worker, candidate, pack, suite, edge }:
let
  name = "svc-11111111111111111111111111111111";
  cert = pkgs.runCommand "disposable-guest-tls" { nativeBuildInputs = [ pkgs.openssl ]; } ''
    mkdir "$out"
    openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 3650 \
      -addext keyUsage=critical,keyCertSign,cRLSign -subj /CN=Guest-CA -keyout ca.key -out "$out/ca.pem"
    openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -subj /CN=${name} \
      -keyout "$out/key.pem" -out leaf.csr
    printf 'subjectAltName=DNS:${name}\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\n' >ext
    openssl x509 -req -in leaf.csr -CA "$out/ca.pem" -CAkey ca.key -days 3650 \
      -extfile ext -out "$out/cert.pem"
  '';
  network = {
    environment.systemPackages = [ pkgs.iproute2 ];
    boot.kernelModules = [ "sch_netem" ];
    security.pki.certificateFiles = [ "${cert}/ca.pem" ];
    networking.hosts."100.64.0.1" = [ name ];
  };
in pkgs.testers.runNixOSTest {
  name = "guest-edge-${suite}";
  nodes.service = {
    imports = [ host network ];
    networking.firewall.allowedTCPPorts = [ 443 ];
    environment.etc."remote.py".source = ./remote.py;
    environment.etc."tls.py".source = ./tls.py;
    users.groups.matrix-next-edge = {};
    users.users.matrix-next-edge = { isSystemUser = true; group = "matrix-next-edge"; };
    systemd.units."matrix-next-edge.service".text = builtins.readFile edge.unit;
    environment.etc."matrix-next/edge.env".text = ''
      NEXT_NAME=${name}
      NEXT_BIND4=100.64.0.1
      NEXT_BIND6=[fd00::1]
      NEXT_UPSTREAM=127.0.0.1:8100
    '';
  };
  nodes.peer.imports = [ common network ];
  testScript = ''
    import time
    case = "${suite}"
    assert case in ("tls", "worker", "power", "wide", "silent")
    loss = case in ("power", "worker")
    start_all()
    home = "/run/user/1000/story"
    user = "runuser -u fixture -- env XDG_RUNTIME_DIR=/run/user/1000 "
    launch = user + "systemd-run --user --quiet --working-directory=" + home + " --setenv=PATH=$PATH --unit="

    def wait(node, marker, timeout=30):
        node.wait_until_succeeds("test -f " + home + "/" + marker, timeout=timeout)

    def mark(node, marker):
        node.succeed(user + "touch " + home + "/" + marker)

    def prepare(node, address):
        node.wait_for_unit("user@1000.service")
        node.succeed("touch /run/real-program-guest")
        node.succeed(user + "mkdir -m700 " + home)
        node.succeed("ip addr add " + address + "/24 dev eth1")
        node.succeed("tc qdisc replace dev eth1 root netem delay 100ms")

    def resident(first):
        prepare(peer, "100.64.0.2")
        peer.succeed("install -d -m700 -o fixture /var/lib/story && mount --bind /var/lib/story " + home)
        peer.succeed("rm -f " + home + "/broker " + home + "/usage")
        peer.succeed(user + "mkdir -p -m700 " + home + "/workspace " + home + "/state")
        mark(peer, "remote")
        if loss:
            mark(peer, "loss")
        peer.succeed(launch + "resident ${candidate}/bin/next-machine-copy --no-browser "
                     "--machine-id fixture --service-id ${name} "
                     "--socket " + home + "/broker --provider-usage-socket " + home + "/usage "
                     "--state-dir " + home + "/state --workspace fixture=" + home + "/workspace "
                     "--spawn-mode systemd-user --desired-generation fixture "
                     "--worker-command ${worker} --controller-url https://${name} --max-sessions 1"
                     + (" --enrollment-token synthetic-one-use-token" if first else ""))

    prepare(service, "100.64.0.1")
    service.succeed("ip -6 addr add fd00::1/64 dev eth1 nodad")
    service.succeed("cp -r ${pack} /etc/session-fixture")
    service.succeed("mkdir -p /opt/matrix-next/current/host /etc/matrix-next/tls",
                    "ln -s ${edge.caddy} /opt/matrix-next/current/edge",
                    "cp ${edge.config} /opt/matrix-next/current/host/Caddyfile",
                    "install -m600 ${cert}/{key,cert}.pem /etc/matrix-next/tls/")
    try:
        if case == "silent":
            mark(service, "silent")
        service.succeed("systemctl start matrix-next-edge")
        service.succeed(launch + "endpoint ${python}/bin/python3 -u /etc/tls.py " + case)
        wait(service, "listener")
        resident(True)
        if loss:
            wait(service,"busy")
            peer.succeed("sync")
            assert peer.succeed("cut -d' ' -f1 " + home + "/calls").splitlines() == ["start","first"]
            if case == "power":
                peer.crash()
                mark(service,"killed")
                wait(service,"away",45)
                resident(False)
            else:
                peer.succeed("pid=$(cat " + home + "/pid); grep -aq /etc/provider.py /proc/$pid/cmdline && kill -KILL $pid")
                mark(service,"killed")
        else:
            wait(service,"queued-offline")
            if case == "silent":
                for node in (peer,service):
                    node.succeed("tc qdisc change dev eth1 root netem delay 100ms loss 100%")
                mark(service,"blackhole")
            elif case == "wide":
                service.succeed("systemctl stop matrix-next-edge")
            start = time.monotonic()
            mark(peer,"offline")
            wait(peer,"produced")
            if case == "silent":
                wait(service,"expired",35)
                service.succeed("systemctl is-active matrix-next-edge")
            if case != "tls":
                duration = 36 if case == "silent" else 300
                time.sleep(max(0, duration - (time.monotonic() - start)))
                assert time.monotonic() - start >= duration
                assert peer.succeed("cut -d' ' -f1 " + home + "/calls").splitlines() == ["start","first"]
                if case == "silent":
                    for node in (service,peer):
                        node.succeed("tc qdisc change dev eth1 root netem delay 100ms loss 0%")
                else:
                    service.succeed("systemctl start matrix-next-edge")
        if loss:
            service.wait_until_succeeds("test -f " + home + "/verified || test -f " + home + "/closed", timeout=40)
        else:
            wait(service,"verified",95 if case in ("wide","silent") else 40)
        if loss:
            peer.succeed("test ! -e " + home + "/overlap")
        else:
            wait(peer,"complete")
        calls = peer.succeed("cat " + home + "/calls").splitlines()
        assert calls == service.succeed("cat " + home + "/expected").splitlines(), calls
        if loss:
            print("worker log after loss", calls)
            service.succeed("test -f " + home + "/verified")
            peer.succeed("kill -0 $(cat " + home + "/pid)")
        print("TLS verified",case,calls)
        mark(service,"finish")
    finally:
        print(service.succeed("journalctl -b -u matrix-next-edge --no-pager -n 8"))
        for node in (service,peer):
            if node.booted:
                print(node.succeed("journalctl -b _UID=1000 --no-pager -n 22"))
  '';
}

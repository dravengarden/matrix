{ pkgs, common, host, python, worker, candidate, pack, suite, edge, acpWorker, packages }:
let
  real = packages != null;
  command = if real then pkgs.writeShellScript "guest-worker" ''
    exec ${python}/bin/python3 -u /etc/worker.py ${acpWorker}/bin/matrix-acp-worker ${python}/bin/python3 "$@"
  '' else worker;
  name = "service.invalid";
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
    environment.etc = pkgs.lib.optionalAttrs real {
      "installed.py".source = ./installed.py;
      "worker.py".source = ./worker.py;
      "acp.py".source = ./acp.py;
      "guest.py".source = ./guest.py;
      "codex.py".source = ./codex.py;
      "release-worker".source = "${acpWorker}/bin/matrix-acp-worker";
      "codex-package".source = packages.codex;
    };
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
  nodes.peer.imports = [ common network (pkgs.lib.optionalAttrs real {
    environment.etc."story.py".source = ../story.py;
  }) ];
  testScript = ''
    import time
    case = "${suite}"
    real = ${if real then "True" else "False"}
    assert case in ("tls", "worker", "power", "wide", "silent", "restart")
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
        if real:
            node.succeed("ip link set eth0 down")
        node.wait_for_unit("user@1000.service")
        node.succeed("touch /run/real-program-guest")
        node.succeed(user + "mkdir -m700 " + home)
        node.succeed("ip addr add " + address + "/24 dev eth1")
        node.succeed("tc qdisc replace dev eth1 root netem delay 100ms")

    def resident(first):
        prepare(peer, "100.64.0.2")
        peer.succeed("install -d -m700 -o fixture /var/lib/story && mount --bind /var/lib/story " + home)
        if real:
            peer.succeed(user + "mkdir -p " + home + "/codex")
            if first:
                peer.succeed(user + "${python}/bin/python3 /etc/codex.py stage")
                mark(peer, "codex/remote")
                if loss:
                    mark(peer, "codex/no-question")
            else:
                peer.succeed("rm -f " + home + "/codex/broker " + home + "/codex/usage")
        peer.succeed("rm -f " + home + "/broker " + home + "/usage")
        peer.succeed(user + "mkdir -p -m700 " + home + "/workspace " + home + "/state")
        mark(peer, "remote")
        if loss:
            mark(peer, "loss")
        start_resident("resident", first)

    def start_resident(unit, first):
        root = home + "/codex" if real else home
        peer.succeed(launch + unit + " ${candidate}/bin/next-machine-copy --no-browser "
                     "--machine-id fixture --service-id svc-0123456789abcdef0123456789abcdef "
                     "--socket " + root + "/broker --provider-usage-socket " + root + "/usage "
                     "--state-dir " + root + "/state --workspace-config /etc/matrix-machine/workspaces.json "
                     "--spawn-mode systemd-user --desired-generation fixture "
                     "--worker-command ${command} --controller-url https://${name} --max-sessions 1"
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
        script = "codex" if real else "tls"
        service.succeed(launch + "endpoint ${python}/bin/python3 -u /etc/" + script + ".py " + case)
        wait(service, "listener")
        resident(True)
        identity = home + ("/codex" if real else "") + "/state/machine-id"
        peer.wait_until_succeeds("test -s " + identity, timeout=30)
        assert peer.succeed("cat " + identity).strip() == "fixture"
        print("Machine persisted its enrollment through https://${name}", case)
        if loss:
            wait(service,"busy")
            peer.succeed("sync")
            if real:
                assert peer.succeed("tail -1 " + home + "/codex/provider-calls").strip() == "first"
            else:
                assert peer.succeed("cut -d' ' -f1 " + home + "/calls").splitlines() == ["start","first"]
            if case == "power":
                peer.crash()
                mark(service,"killed")
                wait(service,"away",45)
                resident(False)
            elif real:
                peer.succeed("pid=$(cat " + home + "/codex/worker-pids); test /etc/release-worker -ef /proc/$pid/exe && kill -KILL $pid")
                mark(service,"killed")
            else:
                peer.succeed("pid=$(cat " + home + "/pid); grep -aq /etc/provider.py /proc/$pid/cmdline && kill -KILL $pid")
                mark(service,"killed")
        else:
            wait(service,"queued-offline")
            if case == "restart":
                peer.succeed(user + "systemctl --user kill -s KILL resident")
                wait(service,"away")
            if case == "silent":
                for node in (peer,service):
                    node.succeed("tc qdisc change dev eth1 root netem delay 100ms loss 100%")
                mark(service,"blackhole")
            elif case == "wide":
                service.succeed("systemctl stop matrix-next-edge")
            start = time.monotonic()
            if real:
                mark(peer, "codex/queued")
                wait(peer, "codex/produced")
            else:
                mark(peer,"offline")
                wait(peer,"produced")
            if case == "silent":
                wait(service,"expired",35)
                service.succeed("systemctl is-active matrix-next-edge")
            if case == "restart":
                peer.succeed(user + "systemctl --user is-failed resident")
                peer.succeed(user + "rm -f " + home + "/codex/broker " + home + "/codex/usage")
                # The transient unit retains the first launch's one-use token.
                # Reuse only the enrolled state and leave the worker running.
                start_resident("resident-restarted", False)
            elif case != "tls":
                duration = 36 if case == "silent" else 300
                time.sleep(max(0, duration - (time.monotonic() - start)))
                assert time.monotonic() - start >= duration
                if real:
                    assert peer.succeed("tail -1 " + home + "/codex/provider-calls").strip() == "first"
                else:
                    assert peer.succeed("cut -d' ' -f1 " + home + "/calls").splitlines() == ["start","first"]
                if case == "silent":
                    for node in (service,peer):
                        node.succeed("tc qdisc change dev eth1 root netem delay 100ms loss 0%")
                else:
                    service.succeed("systemctl start matrix-next-edge")
        if real:
            wait(service, "verified", 115)
            calls = peer.succeed("cat " + home + "/codex/provider-calls").splitlines()
            peer.succeed("test ! -e " + home + "/codex/overlap")
            pids = peer.succeed("cat " + home + "/codex/worker-pids").splitlines()
            expected = ["initialize","initialize","session/new","first"]
            if loss:
                expected.extend(["initialize","initialize","session/load"])
                assert len(pids) == 2
            else:
                expected.extend(["approve","second","stop"])
                assert len(pids) == 1
            assert calls == expected or (not loss and calls == expected + ["cancel-after-finish"]), calls
            peer.succeed("test /etc/release-worker -ef /proc/" + pids[-1] + "/exe")
            print("real worker TLS verified", case, calls)
        else:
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
        if real and peer.booted:
            print("ACP calls at teardown", peer.execute("cat " + home + "/codex/provider-calls")[1].splitlines())
        print(service.succeed("journalctl -b -u matrix-next-edge --no-pager -n 8"))
        for node in (service,peer):
            if node.booted:
                print(node.succeed("journalctl -b _UID=1000 --no-pager -n 22"))
  '';
}

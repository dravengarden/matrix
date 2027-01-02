# A node from its first installation to its removal, with the real lines to a
# main on another host and a restored ledger there in between.
#   nix-build next/place/node-guest.nix --argstr nixpkgs PATH --argstr service STORE_PATH \
#     --argstr state DIR --argstr session DIR --argstr page DIR
# SERVICE is the release build. DIR of `state` is a ledger of tests/slow-line with its
# settings, `session` its session Pack.
{
  nixpkgs,
  service,
  state,
  session,
  page,
}:
let
  pkgs = import nixpkgs { system = "x86_64-linux"; };
  lib = pkgs.lib;
  name = "service.invalid";
  binary = builtins.storePath service;
  place = builtins.path { path = ./.; name = "place"; };
  app = builtins.path { path = page; name = "place-app"; };
  made = builtins.path { path = state; name = "place-state"; };
  pack = builtins.path { path = session; name = "place-session"; };
  tls = pkgs.runCommand "place-tls" { nativeBuildInputs = [ pkgs.openssl ]; } ''
    mkdir $out; cd $out
    openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 3650 -subj /CN=${name} \
      -addext subjectAltName=DNS:${name} -keyout key.pem -out cert.pem
  '';
  keys = pkgs.runCommand "place-keys" { nativeBuildInputs = [ pkgs.openssh ]; } ''
    mkdir $out; cd $out
    for key in host user; do ssh-keygen -q -t ed25519 -N "" -f $key; done
  '';
  # The parts of the release that the settings name lie in the store, as in a
  # real one. What the service writes is beside them.
  release = pkgs.runCommand "place-release" { } ''
    mkdir $out
    cd ${made}; cp -r grant manifest.json program.json release.json replay samples provider session $out/
    cp -r ${pack} $out/pack
  '';
  settings = pkgs.writers.writePython3 "settings" { flakeIgnore = [ "E501" ]; } ''
    import json
    import sys
    was = open("${made}/made-at").read().strip()
    text = open("${made}/settings.json").read()
    session = [p["directory"] for p in json.loads(text)["plugins"] if p["directory"].endswith("/session")][0]
    text = text.replace(session, "${release}/pack")
    for part in ("ledger", "backups", "witness", "auth"):
        text = text.replace(f"{was}/{part}", f"/var/lib/main/{part}")
    text = text.replace(f"{was}/client", "/var/lib/main/signin-key.json").replace(f"{was}/page", "${app}").replace(was, "${release}")
    it = json.loads(text)
    it.update(listen="127.0.0.1:8081", role={"main": {"nodes": True}})
    json.dump(it, sys.stdout, indent=1)
  '';
  edge = pkgs.writeText "Caddyfile" ''
    {
      admin off
      auto_https disable_redirects
    }
    https://${name} {
      tls ${tls}/cert.pem ${tls}/key.pem
      reverse_proxy 127.0.0.1:8081
    }
  '';
  both = {
    networking.firewall.enable = false;
    networking.hosts."100.64.0.9" = [ name ];
    security.pki.certificateFiles = [ "${tls}/cert.pem" ];
    environment.systemPackages = [ pkgs.curl pkgs.python3 pkgs.rsync pkgs.sqlite ];
  };
in
pkgs.testers.runNixOSTest {
  name = "matrix-place-node";
  nodes.place = {
    imports = [ both ];
    virtualisation = { memorySize = 2048; cores = 2; diskSize = 8000; };
    networking.interfaces.eth1.ipv4.addresses = lib.mkForce [ { address = "100.64.0.9"; prefixLength = 10; } ];
    virtualisation.additionalPaths = [ pkgs.caddy place keys tls binary release app ];
    systemd.tmpfiles.rules = [
      "L+ /usr/bin/python3 - - - - ${pkgs.python3}/bin/python3"
      "L+ /usr/bin/ssh - - - - ${pkgs.openssh}/bin/ssh"
      "L+ /usr/bin/nc - - - - ${pkgs.netcat-openbsd}/bin/nc"
    ];
    systemd.services = {
      door-a = { wantedBy = [ "multi-user.target" ]; serviceConfig.ExecStart = "${pkgs.microsocks}/bin/microsocks -i 127.0.0.1 -p 7601"; };
      door-b = { wantedBy = [ "multi-user.target" ]; serviceConfig.ExecStart = "${pkgs.microsocks}/bin/microsocks -i 127.0.0.1 -p 7602"; };
    };
  };
  nodes.main = {
    imports = [ both ];
    virtualisation = { memorySize = 2048; cores = 2; diskSize = 8000; };
    networking.interfaces.eth1.ipv4.addresses = lib.mkForce [ { address = "100.64.0.2"; prefixLength = 10; } ];
    virtualisation.additionalPaths = [ place keys made binary release app ];
    systemd.tmpfiles.rules = [ "L+ /usr/sbin/nologin - - - - ${pkgs.shadow}/bin/nologin" ];
    services.openssh = { enable = true; extraConfig = "Include /etc/ssh/sshd_config.d/*.conf"; };
    systemd.services.sshd = { aliases = [ "ssh.service" ]; serviceConfig.ExecReload = lib.mkForce "${pkgs.coreutils}/bin/kill -HUP $MAINPID"; };
    systemd.services.edge = {
      wantedBy = [ "multi-user.target" ];
      serviceConfig.ExecStart = "${pkgs.caddy}/bin/caddy run --adapter caddyfile --config ${edge}";
      environment.XDG_DATA_HOME = "/run";
    };
    systemd.services.main.serviceConfig = { ExecStart = "${binary}/bin/service --config /var/lib/main/settings.json"; UMask = "0077"; };
  };
  testScript = ''
    import hashlib
    import json

    start_all()
    place.wait_for_unit("multi-user.target")
    main.wait_for_unit("edge.service")
    person = (
        "umask 077; mkdir -p /var/lib/main/auth/persons; python3 -c 'import hashlib,json,time;"
        "open(\"/var/lib/main/auth/persons/\"+hashlib.sha256(b\"synthetic\").hexdigest(),\"w\").write(json.dumps("
        "{\"issuer\":\"https://issuer.test/oauth2/v4\",\"subject\":\"person\",\"expires\":int(time.time())+43000}))'"
    )
    main.succeed(
        "umask 077; cp -r --no-preserve=mode ${made} /var/lib/main; mv /var/lib/main/client /var/lib/main/signin-key.json",
        "${settings} > /var/lib/main/settings.json",
        "find /var/lib/main -type d -exec chmod 700 {} +; find /var/lib/main -type f -exec chmod 600 {} +",
        person,
        "systemctl start main",
        "install -m 600 ${keys}/host /etc/ssh/ssh_host_ed25519_key; install -m 644 ${keys}/host.pub /etc/ssh/ssh_host_ed25519_key.pub",
        "systemctl restart sshd",
        "umask 077; mkdir -p /etc/matrix-place /etc/ssh/sshd_config.d; cat ${keys}/user.pub > /etc/matrix-place/link.pub",
        "bash ${place}/install host",
        "ip addr add 100.64.0.3/32 dev eth1", "ip route replace 100.64.0.9/32 dev eth1 src 100.64.0.3",
    )
    place.succeed(
        "cp -a $(readlink -f /etc/systemd/system) /root/units && rm /etc/systemd/system"
        " && chmod u+w /root/units && mv /root/units /etc/systemd/system",
        "mkdir -p /opt",
        "umask 077; mkdir -p /etc/matrix-place/tls",
        "umask 077; sed 's/^PLACE_BIND=.*/PLACE_BIND=100.64.0.9/; s/next.stormbird.xyz/${name}/' ${place}/gateway.env.example > /etc/matrix-place/gateway.env",
        "umask 077; printf 'HOST=100.64.0.2\\nEDGE=100.64.0.2:443\\n' > /etc/matrix-place/link.env",
        "umask 077; cat ${keys}/user > /etc/matrix-place/link.key",
        "umask 077; (printf 'matrix-service '; cat ${keys}/host.pub) > /etc/matrix-place/known_hosts",
        "umask 077; cat ${tls}/cert.pem > /etc/matrix-place/tls/cert.pem; cat ${tls}/key.pem > /etc/matrix-place/tls/key.pem",
        "mkdir /etc/systemd/system/matrix-place-gateway.service.d",
        "printf '[Service]\\nEnvironment=PATH=/run/current-system/sw/bin\\n' > /etc/systemd/system/matrix-place-gateway.service.d/path.conf",
        "nix-store --generate-binary-cache-key vm /root/sign.key /root/sign.pub",
        "nix --extra-experimental-features nix-command store sign -r -k /root/sign.key ${pkgs.caddy} ${binary}",
    )
    signed = "NIX_CONFIG=\"$(printf 'experimental-features = nix-command\\ntrusted-public-keys = %s' \"$(cat /root/sign.pub)\")\" bash"
    head = "-H 'Origin: https://${name}' -H 'Cookie: __Host-session=synthetic' -H 'Content-Type: application/json'"
    body = json.dumps({"tag": "history", "session": "n-t0000000"})
    node = "matrix-place-node"


    def told(at="https://${name}"):
        """What a page gets, and whether a node said it."""
        main.succeed(f"curl -sS -m 20 -i {head} -H 'Host: ${name}' -d '{body}' {at}/v1/commands > /run/told")
        # The console of the test now and then changes a byte on its way here.
        for _ in range(5):
            text = main.succeed("cat /run/told")
            if hashlib.sha256(text.encode()).hexdigest() == main.succeed("sha256sum /run/told").split()[0]:
                break
        else:
            raise AssertionError("the answer does not come out of the guest")
        front, _, rest = text.replace("\r", "").partition("\n\n")
        assert " 200" in front.splitlines()[0], text[:400]
        answer = json.loads(rest)

        def bare(value):
            if isinstance(value, dict):
                return {key: bare(one) for key, one in value.items() if key != "order"}
            return [bare(one) for one in value] if isinstance(value, list) else value
        return bare(answer), "matrix-age" in front.lower()


    def same(by_node):
        here, node_said = told()
        there = told("http://127.0.0.1:8081")[0]
        if here != there:
            one, two = json.dumps(here), json.dumps(there)
            at = next((n for n, (a, b) in enumerate(zip(one, two)) if a != b), min(len(one), len(two)))
            raise AssertionError(f"another answer than the main's at {at}: {one[at - 80:at + 80]!r}, {two[at - 80:at + 80]!r}")
        assert node_said == by_node, f"from a node: {node_said}"


    def key(name):
        token = main.succeed(f"${binary}/bin/service credentials /var/lib/main/settings.json issue node {name}").strip()
        place.succeed(f"umask 077; printf %s '{token}' > /etc/matrix-place/node.key")


    def copied():
        place.wait_until_succeeds("curl -sf -m 3 -H 'Host: ${name}' http://127.0.0.1:7604/healthz | grep -q '\"copy\":true'", timeout=120)


    with subtest("the gateway alone, then a node behind it"):
        main.wait_until_succeeds("curl -sf -m 3 -H 'Host: ${name}' http://127.0.0.1:8081/healthz", timeout=60)
        print(place.succeed(f"{signed} ${place}/install gateway ${pkgs.caddy} 2>&1"))
        main.wait_until_succeeds("curl -sf -m 5 https://${name}/ >/dev/null", timeout=60)
        same(False)
        # It says what is missing and leaves nothing behind.
        assert "missing: /etc/matrix-place/main.json" in place.fail(f"{signed} ${place}/install node ${binary} ${app} 2>&1")
        place.succeed("test ! -e /etc/systemd/system/matrix-place-node.service")
        files = {name: main.succeed(f"cat /var/lib/main/{name}") for name in ("settings.json", "signin-key.json")}
        for name, to in (("settings.json", "main.json"), ("signin-key.json", "signin-key.json")):
            place.succeed(f"umask 077; cat > /etc/matrix-place/{to} <<'FILE'\n{files[name]}\nFILE")
        key("gz")
        print(place.succeed(f"{signed} ${place}/install node ${binary} ${app} 2>&1"))
        copied()
        same(False)
        place.succeed("sed -i 's/^#PLACE_/PLACE_/' /etc/matrix-place/gateway.env",
                      "systemctl restart matrix-place-prefer matrix-place-gateway")
        main.wait_until_succeeds("curl -sf -m 5 https://${name}/ >/dev/null", timeout=60)
        same(True)
        # The collector of the store takes nothing that the node needs.
        place.succeed("for path in $(grep -o '/nix/store/[^/\"]*' /etc/matrix-place/node.json | sort -u) ${binary}; do"
                      " test -n \"$(nix-store -q --roots $path | grep matrix-place-node)\" || exit 1; done")
        print(place.succeed(f"systemctl show -P MemoryPeak {node}; du -sh /var/lib/matrix-place-node/ledger"))

    with subtest("without any way to the main it answers, also after a restart"):
        before = told()[0]
        place.succeed("systemctl stop door-a door-b")
        place.sleep(12)
        assert told() == (before, True)
        place.succeed(f"systemctl restart {node}")
        place.wait_until_succeeds("curl -sf -m 3 -H 'Host: ${name}' http://127.0.0.1:7604/healthz", timeout=30)
        place.sleep(3)
        assert told() == (before, True)
        place.succeed("systemctl start door-a door-b")

    with subtest("the process of the node is down: every answer the long way, and a change goes once"):
        # The lines need some seconds to come back.
        place.wait_until_succeeds("curl -sf -m 3 http://127.0.0.1:7603/healthz", timeout=60)
        # The gateway looks at both every 2 s.
        place.sleep(5)
        place.succeed(f"systemctl stop {node}")
        same(False)
        for path in ("/", "/v1/me", "/assets/"):
            code = main.succeed(f"curl -sS -m 20 -o /dev/null -w '%{{http_code}}' {head} https://${name}{path}")
            assert code == main.succeed(f"curl -sS -m 20 -o /dev/null -w '%{{http_code}}' {head} -H 'Host: ${name}' http://127.0.0.1:8081{path}"), f"{path}: {code}"
        change = json.dumps({"tag": "rename", "session": "n-t0000000", "operation": "r-1", "title": "By the long way"})
        print(main.succeed(f"curl -sS -m 20 {head} -d '{change}' https://${name}/v1/commands"))
        assert "By the long way" in json.dumps(told()[0])
        # Without a way either, a phone is refused and takes the other address.
        place.succeed("systemctl stop door-a door-b")
        main.wait_until_succeeds("code=0; curl -s -m 3 https://${name}/ || code=$?; test $code = 7", timeout=40)
        place.succeed("systemctl start door-a door-b")
        main.wait_until_succeeds("curl -sf -m 5 https://${name}/ >/dev/null", timeout=40)
        place.succeed(f"systemctl start {node}")
        copied()
        place.sleep(8)
        same(True)
        assert "By the long way" in json.dumps(told()[0])

    with subtest("a ledger restored on the main: the node leaves its copy and takes that one"):
        main.succeed("systemctl kill -s USR1 main")
        main.wait_until_succeeds("ls /var/lib/main/backups | grep -q checked2-", timeout=60)
        change = json.dumps({"tag": "rename", "session": "n-t0000000", "operation": "r-2", "title": "Lost title"})
        main.succeed(f"curl -sS -m 20 {head} -d '{change}' https://${name}/v1/commands",
                     "sqlite3 /var/lib/main/ledger/ledger.sqlite 'CREATE TABLE filler(x); INSERT INTO filler VALUES(randomblob(4000000));'")
        place.wait_until_succeeds("test $(stat -c %s /var/lib/matrix-place-node/ledger/ledger.sqlite) -ge 4000000", timeout=30)
        place.sleep(8)
        assert "Lost title" in json.dumps(told()[0])
        main.succeed(
            "systemctl stop main",
            "cd /var/lib/main; mkdir lost; mv ledger auth witness* lost/; mkdir -m 700 ledger auth",
            "cd /var/lib/main; install -m 600 \"$(ls -t backups/*checked2-* | head -1)\" ledger/ledger.sqlite",
        )
        starts = int(place.succeed(f"systemctl show -P NRestarts {node}"))
        print(main.succeed("${binary}/bin/service --restore /var/lib/main/settings.json 2>&1"),
              main.succeed("${binary}/bin/service --release-restored /var/lib/main/settings.json 2>&1"))
        main.succeed(person, "systemctl start main")
        main.wait_until_succeeds("curl -sf -m 3 -H 'Host: ${name}' http://127.0.0.1:8081/healthz", timeout=60)
        # Its old key opens nothing at the restored main. So it reads nothing
        # from its copy, and the main answers through it.
        place.wait_until_succeeds("curl -sf -m 3 -H 'Host: ${name}' http://127.0.0.1:7604/healthz | grep -q '\"copy\":false'", timeout=60)
        same(False)
        assert "Lost title" not in json.dumps(told()[0])
        key("gz-2")
        print(place.succeed(f"{signed} ${place}/install node ${binary} ${app} 2>&1"))
        place.wait_until_succeeds(f"journalctl -u {node} -o cat | grep -q 'made anew: the ledger is another one'", timeout=120)
        place.wait_until_succeeds(f"test $(systemctl show -P NRestarts {node}) -gt 0", timeout=60)
        copied()
        same(True)
        assert "Lost title" not in json.dumps(told()[0])
        # Nothing of it is left on the disk either.
        place.fail("grep -rlaF 'Lost title' /var/lib/matrix-place-node")
        print("RESTARTS", starts, place.succeed(f"systemctl show -P NRestarts {node}; journalctl -u {node} -o cat | tail -15"))
        main.succeed("curl -sS -m 20 " + head + " -H 'Host: ${name}' -d '{\"tag\":\"list\"}' https://${name}/v1/commands | grep -q n-t0000000")

    with subtest("the node away again, and every answer the long way"):
        assert "still names the node" in place.fail("bash ${place}/remove node 2>&1")
        same(True)
        place.succeed("sed -i 's/^PLACE_ANSWERS/#&/; s/^PLACE_NODE/#&/' /etc/matrix-place/gateway.env",
                      "systemctl restart matrix-place-prefer matrix-place-gateway", "bash ${place}/remove node > /run/removed 2>&1")
        place.succeed("grep -q 'credentials FILE revoke node [a-z]' /run/removed")
        place.succeed("test ! -e /var/lib/matrix-place-node -a ! -e /opt/matrix-place/app -a ! -e /nix/var/nix/gcroots/matrix-place-node",
                      "cd /etc/matrix-place && test ! -e node.json -a ! -e node.key -a ! -e main.json -a ! -e signin-key.json -a -s link.key -a -s tls/key.pem")
        place.fail(f"systemctl cat {node}")
        main.wait_until_succeeds("curl -sf -m 5 https://${name}/ >/dev/null", timeout=60)
        same(False)
  '';
}

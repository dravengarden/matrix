# The place as it is installed, all programs together on a host of 2 GiB: what
# they need under load, and what the kernel takes first when memory ends.
#   nix-build next/place/guest.nix --argstr nixpkgs PATH --argstr timings DIR --argstr vela PROGRAM
# DIR is `matrix-timings` of Columbus with its collector PROGRAM.
{
  nixpkgs,
  timings,
  vela,
  engine ? "220", # MiB the overlay program holds with a proxy, as on Hawk
}:
let
  pkgs = import nixpkgs { system = "x86_64-linux"; };
  name = "next.stormbird.xyz";
  collector = builtins.path { path = timings; name = "matrix-timings"; };
  binary = builtins.path { path = vela; name = "vela"; };
  place = builtins.path { path = ./.; name = "place"; };
  tls = pkgs.runCommand "place-tls" { nativeBuildInputs = [ pkgs.openssl ]; } ''
    mkdir $out; cd $out
    openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 3650 -subj /CN=${name} \
      -addext subjectAltName=DNS:${name} -keyout key.pem -out cert.pem
  '';
  keys = pkgs.runCommand "place-keys" { nativeBuildInputs = [ pkgs.openssh ]; } ''
    mkdir $out; cd $out
    for key in host user; do ssh-keygen -q -t ed25519 -N "" -f $key; done
  '';
  edge = pkgs.writeText "Caddyfile" ''
    {
      admin off
      auto_https disable_redirects
    }
    https://${name} {
      tls ${tls}/cert.pem ${tls}/key.pem
      handle /v1/large {
        root /srv
        rewrite /large
        file_server
      }
      respond "ok"
    }
  '';
  # Takes memory step by step until the kernel helps itself three times.
  hog = pkgs.writeText "hog.py" ''
    import time
    def kills():
        return next(int(row.split()[1]) for row in open("/proc/vmstat") if row.startswith("oom_kill "))
    held, start = [], kills()
    while kills() - start < 3:
        held.append(bytearray(b"x") * (8 << 20))
        time.sleep(0.05)
  '';
in
pkgs.testers.runNixOSTest {
  name = "matrix-place";
  nodes.place = {
    virtualisation = { memorySize = 2048; cores = 2; diskSize = 40000; };
    networking.firewall.enable = false;
    networking.interfaces.eth1.ipv4.addresses = pkgs.lib.mkForce [ { address = "100.64.0.9"; prefixLength = 10; } ];
    networking.hosts."100.64.0.9" = [ name ];
    security.pki.certificateFiles = [ "${tls}/cert.pem" ];
    environment.systemPackages = [ pkgs.python3 pkgs.e2fsprogs pkgs.curl pkgs.rsync ];
    virtualisation.additionalPaths = [ pkgs.caddy place collector binary keys tls ];
    systemd.tmpfiles.rules = [
      "L+ /usr/bin/python3 - - - - ${pkgs.python3}/bin/python3"
      "L+ /usr/bin/ssh - - - - ${pkgs.openssh}/bin/ssh"
      "L+ /usr/bin/nc - - - - ${pkgs.netcat-openbsd}/bin/nc"
    ];
    # In place of Stormbird: a door to each exit, and the memory of its program.
    systemd.services = {
      door-a = { wantedBy = [ "multi-user.target" ]; serviceConfig.ExecStart = "${pkgs.microsocks}/bin/microsocks -i 127.0.0.1 -p 7601"; };
      door-b = { wantedBy = [ "multi-user.target" ]; serviceConfig.ExecStart = "${pkgs.microsocks}/bin/microsocks -i 127.0.0.1 -p 7602"; };
      engine = {
        wantedBy = [ "multi-user.target" ];
        serviceConfig.ExecStart = "${pkgs.python3}/bin/python3 -c 'import time; x = bytearray(b\"x\") * (${engine} << 20); time.sleep(1e9)'";
      };
    };
  };
  nodes.service = {
    networking.firewall.enable = false;
    networking.interfaces.eth1.ipv4.addresses = pkgs.lib.mkForce [ { address = "100.64.0.2"; prefixLength = 10; } ];
    networking.hosts."100.64.0.9" = [ name ];
    security.pki.certificateFiles = [ "${tls}/cert.pem" ];
    environment.systemPackages = [ pkgs.curl pkgs.nghttp2 ];
    virtualisation.additionalPaths = [ place keys ];
    # sshd lets nobody in whose shell is missing. Ubuntu has it there.
    systemd.tmpfiles.rules = [ "L+ /usr/sbin/nologin - - - - ${pkgs.shadow}/bin/nologin" ];
    # Ubuntu's sshd reads that directory, and its unit has the other name.
    services.openssh = { enable = true; extraConfig = "Include /etc/ssh/sshd_config.d/*.conf"; };
    systemd.services.sshd = { aliases = [ "ssh.service" ]; serviceConfig.ExecReload = pkgs.lib.mkForce "${pkgs.coreutils}/bin/kill -HUP $MAINPID"; };
    systemd.services.edge = {
      wantedBy = [ "multi-user.target" ];
      serviceConfig.ExecStart = "${pkgs.caddy}/bin/caddy run --adapter caddyfile --config ${edge}";
      environment.XDG_DATA_HOME = "/run";
    };
  };
  testScript = ''
    import re

    start_all()
    place.wait_for_unit("multi-user.target")
    service.wait_for_unit("edge.service")
    service.succeed("mkdir -p /srv; head -c 400000 /dev/urandom > /srv/large")
    # A writable unit directory, as Ubuntu has it.
    place.succeed(
        "cp -a $(readlink -f /etc/systemd/system) /root/units && rm /etc/systemd/system"
        " && chmod u+w /root/units && mv /root/units /etc/systemd/system",
        "sysctl -w vm.panic_on_oom=0; mkdir -p /opt",
    )
    place.succeed(
        # As a careful hand leaves them: `install` sets the modes.
        "umask 077; mkdir -p /etc/matrix-place/tls",
        "umask 077; sed 's/^PLACE_BIND=.*/PLACE_BIND=100.64.0.9/' ${place}/gateway.env.example > /etc/matrix-place/gateway.env",
        "umask 077; printf 'HOST=100.64.0.2\\nEDGE=100.64.0.2:443\\n' > /etc/matrix-place/link.env",
        "umask 077; cat ${keys}/user > /etc/matrix-place/link.key",
        "umask 077; (printf 'matrix-service '; cat ${keys}/host.pub) > /etc/matrix-place/known_hosts",
        "umask 077; cat ${tls}/cert.pem > /etc/matrix-place/tls/cert.pem; cat ${tls}/key.pem > /etc/matrix-place/tls/key.pem",
        "umask 077; echo '{}' > /etc/matrix-place/exits.json",
        # A unit finds the programs of Ubuntu by itself, those of NixOS not.
        "mkdir /etc/systemd/system/matrix-place-gateway.service.d",
        "printf '[Service]\\nEnvironment=PATH=/run/current-system/sw/bin\\n' > /etc/systemd/system/matrix-place-gateway.service.d/path.conf",
        # The signature that the real package has from cache.nixos.org.
        "nix-store --generate-binary-cache-key vm /root/sign.key /root/sign.pub",
        "nix --extra-experimental-features nix-command store sign -r -k /root/sign.key ${pkgs.caddy}",
    )
    service.succeed(
        "install -m 600 ${keys}/host /etc/ssh/ssh_host_ed25519_key; install -m 644 ${keys}/host.pub /etc/ssh/ssh_host_ed25519_key.pub",
        "systemctl restart sshd",
        "umask 077; mkdir -p /etc/matrix-place /etc/ssh/sshd_config.d; cat ${keys}/user.pub > /etc/matrix-place/link.pub",
    )
    lines = " ".join(f"matrix-place-link@{line}" for line in ("a-calls", "a-long", "b-calls", "b-long"))
    signed = "NIX_CONFIG=\"$(printf 'experimental-features = nix-command\\ntrusted-public-keys = %s' \"$(cat /root/sign.pub)\")\" bash"
    gateway, watch = "matrix-place-gateway", "matrix-place-watch"
    units = ["engine", "matrix-timings", "matrix-timings-lines", watch, "matrix-place-prefer", gateway,
             *lines.split()]
    ask = "curl -sS -m 10 -o /dev/null -w '%{http_code}' https://${name}/v1/me"


    def pid(unit):
        return place.succeed(f"systemctl show -P MainPID {unit}").strip()


    def free():
        return int(re.findall(r"MemAvailable: *(\d+)", place.succeed("cat /proc/meminfo"))[0]) // 1024


    with subtest("the units start as they are and answer"):
        bare = free()
        phone = place.succeed("sed -n 's/^PLACE_FROM=//p' /etc/matrix-place/gateway.env").strip()
        # Without the phones that may connect nothing is installed.
        place.succeed("sed -i 's/^PLACE_FROM=.*/PLACE_FROM=/' /etc/matrix-place/gateway.env")
        place.fail(f"{signed} ${place}/install gateway ${pkgs.caddy}")
        place.succeed(f"sed -i 's/^PLACE_FROM=.*/PLACE_FROM={phone}/' /etc/matrix-place/gateway.env")
        # An open login stays when the rule comes.
        sshd = service.succeed("systemctl show -P MainPID sshd")
        service.succeed("bash ${place}/install host")
        assert sshd == service.succeed("systemctl show -P MainPID sshd")
        print(place.succeed(f"{signed} ${place}/install gateway ${pkgs.caddy} 2>&1"))
        # Only the named phones: this host as the service is none of them, so
        # it takes the address of the phone for its questions.
        service.wait_until_succeeds("code=0; curl -s -m 3 https://${name}/v1/me || code=$?; echo $code; test $code = 52 -o $code = 56 -o $code = 92", timeout=60)
        service.succeed("ip addr add 100.64.0.3/32 dev eth1", "ip route replace 100.64.0.9/32 dev eth1 src 100.64.0.3")
        service.wait_until_succeeds(f"test $({ask}) = 200", timeout=60)
        # Its check opens a line to the edge, so the gateway comes first.
        print(place.succeed("python3 ${collector}/timings.py install ${binary} --machine tencent --apply 2>&1"))
        place.succeed("bash ${place}/install watch on")
        place.sleep(5)
        for unit in units:
            place.succeed(f"systemctl is-active {unit}")

    with subtest("all together under load"):
        service.succeed("systemd-run --unit=large h2load -D 60 -c 12 -m 20 https://${name}/v1/large")
        print(service.succeed("h2load -D 60 -c 20 -m 5 https://${name}/v1/me"))
        for unit in units:
            group = place.succeed(f"systemctl show -P ControlGroup {unit}").strip()
            peak = int(place.succeed(f"cat '/sys/fs/cgroup{group}/memory.peak'")) / 2**20
            held = int(re.findall(r"anon (\d+)", place.succeed(f"cat '/sys/fs/cgroup{group}/memory.stat'"))[0]) / 2**20
            print(f"MEMORY {unit}: peak {peak:.0f} MiB, its own now {held:.0f} MiB")
        print(f"MEMORY free: {bare} MiB before, {free()} MiB after")
        place.fail("journalctl -k | grep -i 'killed process'")
        place.sleep(6)
        print(place.succeed("python3 /opt/matrix-timings/timings.py ask gateway --from 1h 2>&1 | head -40"))

    with subtest("no way to the service: the phone is refused, and served again after"):
        first = pid(gateway)
        place.succeed("systemctl stop door-a door-b")
        service.wait_until_succeeds(f"code=0; {ask} || code=$?; test $code = 7", timeout=40)
        place.wait_until_succeeds("test $(systemctl show -P SubState matrix-place-gateway) = start-pre", timeout=10)
        place.succeed("systemctl start door-a door-b")
        service.wait_until_succeeds(f"test $({ask}) = 200", timeout=40)
        assert pid(gateway) != first

    with subtest("when memory ends the timings go first"):
        place.sleep(5)
        kept = {unit: pid(unit) for unit in [gateway, *lines.split(), "engine"]}
        place.succeed("systemd-run --wait -p OOMScoreAdjust=-1000 /usr/bin/python3 ${hog}", timeout=180)
        taken = re.findall(r"Killed process \d+ \((.*?)\).*oom_score_adj:(-?\d+)", place.succeed("journalctl -k -o cat"))
        print(f"TAKEN {taken}")
        assert len(taken) >= 3 and all(int(score) >= 800 for _, score in taken[:3]), taken
        assert kept == {unit: pid(unit) for unit in kept}
        service.succeed(f"test $({ask}) = 200")

    with subtest("timings off, and everything else goes on"):
        first = pid(gateway)
        place.succeed("bash ${place}/install watch off", "systemctl stop matrix-timings matrix-timings-lines")
        service.succeed(f"test $({ask}) = 200")
        assert pid(gateway) == first

    with subtest("a page, a stop for good, and everything away again"):
        place.succeed("mkdir -p /root/new/assets; echo one > /root/new/index.html; echo part > /root/new/assets/a-12345678.js",
                      "bash ${place}/install page /root/new")
        service.succeed("test $(curl -sS -m 10 https://${name}/assets/a-12345678.js) = part")
        place.succeed(f"systemctl disable --now {gateway}")
        service.succeed(f"code=0; {ask} || code=$?; test $code = 7")
        assert "disabled" in place.execute(f"systemctl is-enabled {gateway}")[1]
        # The line of the place is open until `remove host` ends it.
        service.succeed("pgrep -u matrix-place-link")
        service.succeed("bash ${place}/remove host", "sleep 1; if pgrep -a -u matrix-place-link sshd; then exit 1; fi", "test ! -e /etc/ssh/sshd_config.d/30-matrix-place.conf")
        # It cannot come back: the key opens nothing any more.
        place.sleep(6)
        for port in (7611, 7612, 7621, 7622):
            place.fail(f"curl -sk -m 3 -o /dev/null https://127.0.0.1:{port}/")
        service.fail("pgrep -u matrix-place-link sshd")
        place.succeed("bash ${place}/remove gateway", "test ! -e /opt/matrix-place", "test -s /etc/matrix-place/link.key",
                      "test -z \"$(ls /etc/systemd/system | grep matrix-place- | grep -v '[.]d$')\"")
        place.fail("pgrep -u matrix-place-link")
  '';
}

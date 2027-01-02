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
    environment.systemPackages = [ pkgs.python3 pkgs.e2fsprogs pkgs.curl ];
    virtualisation.additionalPaths = [ pkgs.caddy place collector binary keys tls ];
    systemd.tmpfiles.rules = [
      "L+ /usr/bin/python3 - - - - ${pkgs.python3}/bin/python3"
      "L+ /usr/bin/ssh - - - - ${pkgs.openssh}/bin/ssh"
      "L+ /usr/bin/nc - - - - ${pkgs.netcat-openbsd}/bin/nc"
    ];
    users.users = pkgs.lib.genAttrs [ "matrix-place" "matrix-place-link" "matrix-place-watch" ] (group: { isSystemUser = true; inherit group; });
    users.groups = pkgs.lib.genAttrs [ "matrix-place" "matrix-place-link" "matrix-place-watch" ] (_: { });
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
    users.users.matrix-place-link = { isSystemUser = true; group = "matrix-place-link"; shell = pkgs.shadow; };
    users.groups.matrix-place-link = { };
    # A copy: sshd takes no key from a directory a group can write to, as the store is.
    environment.etc."matrix-place/link.pub" = { source = "${keys}/user.pub"; mode = "0644"; };
    services.openssh = { enable = true; extraConfig = builtins.readFile ./sshd.conf; };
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
        "install -d -m 755 /etc/matrix-place /etc/matrix-place/tls /opt/matrix-place /opt/matrix-place/page/assets",
        "ln -s ${pkgs.caddy} /opt/matrix-place/caddy",
        "install -m 644 ${place}/{Caddyfile,prefer.py,watch.py,lines.env,line-*.env} /opt/matrix-place/",
        "install -m 644 ${place}/matrix-place-*.service /etc/systemd/system/",
        "install -m 644 ${place}/gateway.env.example /etc/matrix-place/gateway.env",
        "sed -i 's/^PLACE_BIND=.*/PLACE_BIND=100.64.0.9/' /etc/matrix-place/gateway.env",
        "printf 'HOST=100.64.0.2\\nEDGE=100.64.0.2:443\\n' > /etc/matrix-place/link.env",
        "install -m 600 ${keys}/user /etc/matrix-place/link.key",
        "(printf 'matrix-service '; cat ${keys}/host.pub) > /etc/matrix-place/known_hosts",
        "install -m 600 ${tls}/cert.pem ${tls}/key.pem /etc/matrix-place/tls/",
        "echo '{}' > /etc/matrix-place/exits.json; chmod 600 /etc/matrix-place/exits.json",
        # A unit finds the programs of Ubuntu by itself, those of NixOS not.
        "mkdir /etc/systemd/system/matrix-place-gateway.service.d",
        "printf '[Service]\\nEnvironment=PATH=/run/current-system/sw/bin\\n' > /etc/systemd/system/matrix-place-gateway.service.d/path.conf",
        "systemctl daemon-reload",
    )
    service.succeed(
        "install -m 600 ${keys}/host /etc/ssh/ssh_host_ed25519_key; install -m 644 ${keys}/host.pub /etc/ssh/ssh_host_ed25519_key.pub",
        "systemctl restart sshd",
    )
    lines = " ".join(f"matrix-place-link@{line}" for line in ("a-calls", "a-long", "b-calls", "b-long"))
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
        place.succeed(f"systemctl start {lines} matrix-place-prefer {gateway}")
        service.wait_until_succeeds(f"test $({ask}) = 200", timeout=60)
        # Its check opens a line to the edge, so the gateway comes first.
        print(place.succeed("python3 ${collector}/timings.py install ${binary} --machine tencent --apply 2>&1"))
        place.succeed(f"systemctl start {watch}")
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
        place.succeed(f"systemctl stop {watch} matrix-timings matrix-timings-lines")
        service.succeed(f"test $({ask}) = 200")
        assert pid(gateway) == first
  '';
}

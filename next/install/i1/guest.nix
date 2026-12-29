# Isolated test only. Override service with the candidate test executable
# (including its runtime tools) to reuse an existing installation fixture.
{ pkgs, installation, legacyPaths, service ? "${installation}/bin/service" }:
let
  issue = pkgs.writeShellScript "guest-issue" ''
    umask 077
    exec ${service} credentials "$1" issue host probe > /run/matrix-guest/guest-only
  '';
  python = pkgs.python3.withPackages (p: [ p.aiohttp ]);
in pkgs.testers.runNixOSTest {
  name = "matrix-one-origin";
  nodes.guest = {
    virtualisation.restrictNetwork = true;
    virtualisation.memorySize = 2048;
    virtualisation.cores = 2;
    # A disk with less than 1 GiB free makes the service skip its copies.
    virtualisation.diskSize = 4096;
    networking.hosts."127.0.0.1" = [ "service.invalid" ];
    systemd.packages = [ installation ];
    environment.systemPackages = [ pkgs.openssh pkgs.openssl ];
  };
  testScript = ''
    from datetime import timedelta

    guest.start()
    guest.wait_for_unit("multi-user.target")
    share = "${installation}/share/matrix-next"
    guest.succeed("${pkgs.systemd}/bin/systemd-sysusers ${installation}/lib/sysusers.d/matrix-next.conf")
    guest.succeed(f"${python}/bin/python3 ${../fixture.py} {share} ${../../crates/signin/testdata/client.json}")
    override = "/run/systemd/system/matrix-next.service.d/candidate.conf"
    guest.succeed(f"mkdir -p $(dirname {override}) && cp {share}/init.conf {override} && systemctl daemon-reload")
    guest.succeed("systemctl start matrix-next.service")
    guest.succeed(f"printf '[Service]\\nExecStart=\\nRuntimeDirectory=matrix-guest\\nExecStartPre=${issue} %%d/service.json\\nExecStart=${service} --config %%d/service.json\\nRestart=no\\n' >{override} && systemctl daemon-reload")
    guest.succeed("openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 1 "
                  "-subj /CN=service.invalid -addext subjectAltName=DNS:service.invalid "
                  "-keyout /run/guest.key -out /run/guest.crt")
    guest.succeed("systemd-run --unit=edge ${pkgs.caddy}/bin/caddy run --adapter caddyfile --config ${./Caddyfile}")
    guest.wait_for_open_port(443)
    print(guest.succeed("${python}/bin/python3 -u ${./probe.py} ${legacyPaths}", timeout=timedelta(seconds=60)))
  '';
}

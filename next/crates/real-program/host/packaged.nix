# Supply the unmodified next/default.nix output and staged systemd unit.
{ pkgs, service, unit, candidate, acpWorker, codex, pack, client, installation ? null }:
let
  shipped = installation != null;
  serviceUnit = if shipped then "${installation}/lib/systemd/system/matrix-next.service" else unit;
  python = pkgs.python3.withPackages (ps: [ ps.websockets ]);
in pkgs.testers.runNixOSTest {
  name = "offline-packaged-login";
  nodes.guest = {
    virtualisation = { memorySize = 3072; cores = 2; vlans = [ ]; };
    networking.useDHCP = false;
    users.groups.matrix-next = {};
    users.users.matrix-next = { isSystemUser = true; group = "matrix-next"; };
    users.users.fixture = { isNormalUser = true; uid = 1000; linger = true; };
    environment.systemPackages = [ pkgs.openssh pkgs.iproute2 pkgs.util-linux ];
    environment.etc = {
      "matrix-machine/workspaces.json".text = import ./workspaces.nix "login";
      "release-worker".source = "${acpWorker}/bin/matrix-acp-worker";
      "guest.py".source = ./guest.py;
      "provider.py".source = ../provider.py;
      "story.py".source = ../story.py;
      "login.py".source = ./login.py;
      "packaged.py".source = ./packaged.py;
      "fixture-client".source = client;
      "fixture-pack".source = pack;
      "fixture-replay".source = ../../service/tests/join/replay.jsonl;
      "fixture-policy".source = ../../../host/accounts/codex.json;
      "fixture-manifest".source = ../../../plugins/codex/manifest.json;
      "fixture-program".source = ../../../plugins/codex/program.json;
    };
  };
  testScript = ''
    guest.start()
    guest.wait_for_unit("user@1000.service")
    guest.succeed("touch /run/real-program-guest",
                  "for dev in /sys/class/net/*; do test $(basename $dev) = lo || ip link set $(basename $dev) down; done",
                  "mkdir -p /opt/matrix-next/current",
                  "ln -s ${service} /opt/matrix-next/current/service",
                  "install -m644 ${serviceUnit} /run/systemd/system/matrix-next.service",
                  "systemctl daemon-reload")
    shipped = ${if shipped then "True" else "False"}
    if shipped:
        guest.succeed("touch /run/guest-shipped-unit")
    py = "${python}/bin/python3 -u /etc/packaged.py "
    user = "runuser -u fixture -- env XDG_RUNTIME_DIR=/run/user/1000 "
    guest.succeed(user + py + "stage ${codex}", py + "configure")
    ${pkgs.lib.optionalString shipped ''
    override = "/run/systemd/system/matrix-next.service.d/init.conf"
    guest.succeed(f"install -Dm644 ${installation}/share/matrix-next/init.conf {override}",
                  "systemctl daemon-reload && systemctl start matrix-next.service",
                  f"rm {override} && systemctl daemon-reload")
    ''}
    guest.succeed("systemctl start matrix-next.service")
    guest.wait_for_open_port(18456, timeout=30)
    guest.succeed(user + "systemd-run --user --unit=guest-machine -p Delegate=yes " +
                  py + "machine ${candidate}/bin/next-machine-copy")
    guest.succeed(py + "verify", timeout=90)
    guest.succeed(user + "systemctl --user stop guest-machine", "systemctl stop matrix-next.service")
    guest.succeed(py + "privacy")
    print("PASS packaged native login, isolated socket and process ownership, private challenge")
  '';
}

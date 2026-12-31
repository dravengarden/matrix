# The real resident under the real units, with worker places in its Device file.
# `units` and `earlier` are unit packages: the candidate and the releases it can
# go back to. Nothing leaves the guest.
{ pkgs, resident, units, earlier, matrix }:
let
  python = pkgs.python3.withPackages (ps: [ ps.websockets ]);
  service = pkgs.writeText "service.py" ''
    import json, time
    from websockets.sync.server import serve

    def controller(ws):
        ws.send(json.dumps(dict(type="challenge", challenge_id="fixture", nonce="test",
                                expires_at_ms=int(time.time() * 1000) + 60000)))
        hello = json.loads(ws.recv(timeout=15))["hello"]
        with open("/tmp/hellos", "a") as out:
            print(json.dumps(hello["capacity"], sort_keys=True), file=out)
        ws.send(json.dumps(dict(type="welcome", protocol=81, controller_epoch=1,
                                heartbeat_interval_ms=30000, desired_components=[])))
        for _ in ws:
            pass

    serve(controller, "127.0.0.1", 8099, ping_interval=None).serve_forever()
  '';
  config = pkgs.writeText "resident.env" ''
    NEXT_MACHINE_ID=fixture
    NEXT_SERVICE_ID=svc-11111111111111111111111111111111
    NEXT_URL=http://127.0.0.1:8099
    NEXT_WORKER=${pkgs.coreutils}/bin/true
    NEXT_GENERATION=test
    NEXT_MAX_SESSIONS=6
  '';
in pkgs.testers.runNixOSTest {
  name = "matrix-next-machine-places";
  nodes.guest = {
    users.users.runner = { isNormalUser = true; uid = 1000; linger = true; };
    virtualisation.memorySize = 2048;
    virtualisation.cores = 2;
    virtualisation.additionalPaths = [ resident units matrix ] ++ earlier;
    systemd.services.fake = {
      wantedBy = [ "multi-user.target" ];
      serviceConfig.ExecStart = "${python}/bin/python3 -u ${service}";
    };
  };
  testScript = ''
    import json

    guest.start()
    guest.wait_for_unit("user@1000.service")
    guest.wait_for_open_port(8099)
    root = "/home/runner/.config/matrix-next-machine"
    ctl = "systemctl --user -M runner@.host"
    unit = "matrix-next-machine.service"
    file = f"{root}/state/config/matrix-device.toml"
    guest.succeed(f"""
      set -eu
      mkdir -p {root}/{{pins,state,worktrees,config}} /home/runner/.config/systemd/user /home/runner/source
      ln -s ${resident} {root}/pins/machine
      cp ${config} {root}/config/resident.env
      echo '{{"version":1,"revision":"r","workspaces":["demo=/home/runner/source"]}}' > {root}/config/workspaces.json
      echo fixture > {root}/state/machine-id
      chown -R runner:users /home/runner
      chmod 700 {root} {root}/*
    """)

    def said() -> list[str]:
        return guest.succeed("cat /tmp/hellos 2>/dev/null || true").splitlines()

    def start(package: str, places: int, draining: bool) -> None:
        before = len(said())
        guest.succeed(f"install -m 644 -o runner {package}/lib/systemd/user/{unit} /home/runner/.config/systemd/user/{unit}")
        guest.succeed(f"{ctl} daemon-reload && {ctl} reset-failed {unit} || true; {ctl} restart {unit}")
        guest.wait_until_succeeds(f"test $(wc -l < /tmp/hellos) -gt {before}", timeout=60)
        last = json.loads(said()[-1])
        assert last == {"max_sessions": places, "draining": draining}, (package, last)
        print(package, last)

    def apply(text: str) -> str:
        guest.succeed(f"printf '%b' '{text}' > /tmp/next.toml; chmod 644 /tmp/next.toml")
        return guest.succeed(f"runuser -u runner -- ${matrix}/bin/matrix config apply --scope device --state-dir {root}/state --candidate /tmp/next.toml")

    def logged(text: str) -> None:
        guest.wait_until_succeeds(f"journalctl _UID=1000 --no-pager | grep -F '{text}'", timeout=30)

    new = "${units}"
    earlier = "${toString earlier}".split()
    for package in [*earlier, new]:
        start(package, 6, False)

    # While running: these two wait for a restart, a live key does not.
    print(apply("schema = 1\\n[capacity]\\nmax_sessions = 4\\ndraining = true\\n[disk]\\nlow_watermark = \"1GiB\"\\n"))
    logged("configuration change waits for the next restart")
    logged("configuration applied live")
    alive = guest.succeed(f"{ctl} show {unit} -p MainPID,NRestarts")
    start(new, 4, True)
    print(apply("schema = 1\\n[capacity]\\nmax_sessions = 5\\n"))
    start(new, 5, False)

    # An invalid edit changes nothing in the running program.
    alive = guest.succeed(f"{ctl} show {unit} -p MainPID,NRestarts")
    guest.succeed(f"printf 'schema = 1\\n[capacity]\\nmax_sessions = 0\\n' > {file}")
    logged("ignoring invalid configuration edit; the running values are unchanged")
    assert alive == guest.succeed(f"{ctl} show {unit} -p MainPID,NRestarts")
    # It is refused at a start, with the reason.
    guest.succeed(f"{ctl} restart {unit}")
    logged("refusing to start with an invalid device configuration")
    guest.succeed(f"rm {file}")
    print(apply("schema = 1\\n[capacity]\\nmax_sessions = 5\\n"))
    start(new, 5, False)

    # The way back and forward again with the file in place.
    for package in earlier:
        start(package, 6, False)
    start(new, 5, False)
  '';
}

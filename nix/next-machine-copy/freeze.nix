# The Machine stands still beside live workers. `reference` is the store path of
# a built Machine, `control` of one without pauses.patch, which loses its worker.
{ reference ? null, control ? null, project ? builtins.getFlake ("git+file://" + toString ../..) }:
let
  pkgs = project.inputs.nixpkgs.legacyPackages.x86_64-linux;
  machine = if reference == null then import ./default.nix { inherit project; } else builtins.storePath reference;
  python = pkgs.python3.withPackages (ps: [ ps.websockets ]);
  program = package: "${package}/bin/next-machine-copy";
in
pkgs.testers.runNixOSTest {
  name = "machine-freeze";
  nodes.guest = {
    virtualisation.memorySize = 2048;
    virtualisation.cores = 2;
    users.users.fixture = { isNormalUser = true; uid = 1000; linger = true; };
    environment.etc."resident/guest.py" = { source = ./guest.py; mode = "0444"; };
    environment.etc."resident/freeze.py" = { source = ./freeze.py; mode = "0444"; };
  };
  testScript = ''
    guest.start()
    guest.wait_for_unit("user@1000.service")
    guest.succeed("touch /run/resident-test-vm")
    status, output = guest.execute(
        "runuser -u fixture -- env XDG_RUNTIME_DIR=/run/user/1000 "
        "${python}/bin/python3 -u /etc/resident/freeze.py "
        "${program machine} ${if control == null then "" else program (builtins.storePath control)} 2>&1",
        timeout=900,
    )
    print(output)
    if status != 0:
        print(guest.succeed("journalctl -b _UID=1000 --no-pager -n 100"))
        raise Exception("freeze failed")
  '';
}

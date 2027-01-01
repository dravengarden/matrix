# The control is a prebuilt unmodified Machine, supplied by store path.
{ reference, project ? builtins.getFlake ("git+file://" + toString ../..) }:
let
  pkgs = project.inputs.nixpkgs.legacyPackages.x86_64-linux;
  control = builtins.storePath reference;
  candidate = import ./default.nix { inherit project; };
  python = pkgs.python3.withPackages (ps: [ ps.websockets ]);
in
pkgs.testers.runNixOSTest {
  name = "resident-coexistence";
  nodes.guest = { ... }: {
    virtualisation.memorySize = 3072;
    virtualisation.cores = 2;
    users.users.fixture = {
      isNormalUser = true;
      uid = 1000;
      linger = true;
    };
    environment.etc."resident-test".source = ./guest.py;
    environment.systemPackages = [ pkgs.iproute2 ];
  };
  testScript = ''
    guest.start()
    guest.wait_for_unit("user@1000.service")
    guest.succeed("mkdir -p /run/{matrix,cowboy} /run/user/1000/{matrix,cowboy}")
    guest.succeed("touch /run/resident-test-vm")
    status, output = guest.execute(
        "runuser -u fixture -- env XDG_RUNTIME_DIR=/run/user/1000 "
        "${python}/bin/python3 -u /etc/resident-test "
        "${control}/bin/matrix-machine ${candidate}/bin/next-machine-copy",
        timeout=180,
    )
    print(output)
    if status != 0:
        print(guest.succeed("journalctl -b _UID=1000 --no-pager -n 100"))
        raise Exception("guest comparison failed")
  '';
}

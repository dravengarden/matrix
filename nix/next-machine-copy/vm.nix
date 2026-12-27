# The control is a prebuilt unmodified Machine, supplied by store path.
{ reference, referenceRelease ? null, floorDir ? null, project ? builtins.getFlake (toString ../..) }:
let
  pkgs = project.inputs.nixpkgs.legacyPackages.x86_64-linux;
  control = builtins.storePath reference;
  # The writer validates the selected immutable launcher and root-owned
  # reader records. Bind only the guest fixture's ID and disposable datasets.
  writerSetup = pkgs.lib.optionalString (referenceRelease != null) (
    let
      release = builtins.storePath referenceRelease;
      source = builtins.fromJSON (builtins.readFile "${referenceRelease}/etc/cowboy-release/source.json");
      record = kind: builtins.toJSON {
        schema = 1;
        readerSchema = 1;
        machine = "fixture-1";
        dataset = "/run/user/1000/residents/first/state/session-${kind}s";
        inherit release;
        inherit (source) revision;
      };
    in
    assert builtins.match "/var/lib/[a-z0-9-]+/cowboy-machine" floorDir != null;
    ''
      set -eu
      profile=/nix/var/nix/profiles/columbus-components
      mkdir -p "$profile" "${floorDir}"
      ln -s "${release}" "$profile/cowboy-machine"
      test "$(readlink -f ${release}/libexec/cowboy-machine)" = "${control}/bin/matrix-machine"
      echo '${record "deletion"}' > "${floorDir}/session-deletion-reader-floor.json"
      echo '${record "incarnation"}' > "${floorDir}/session-incarnation-reader-floor.json"
    '');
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
    environment.etc."resident-template".source = ./resident.service.in;
    environment.etc."matrix-machine/workspaces.json".text = ''{"version":1,"revision":"live","workspaces":["live=/tmp"]}'';
    environment.systemPackages = [ pkgs.iproute2 ];
  };
  testScript = ''
    guest.start()
    guest.wait_for_unit("user@1000.service")
    guest.succeed("mkdir -p /run/{matrix,cowboy} /run/user/1000/{matrix,cowboy}")
    guest.succeed("touch /run/resident-test-vm")
    guest.succeed("""true
    ${writerSetup}
    """)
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

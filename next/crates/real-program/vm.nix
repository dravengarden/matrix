# Guest and WebSocket setup adapted from the coexistence test at
# 8193580b79. Both binaries are inputs, never run by the build host.
{ pkgs, candidate, driver, pack, workerd, wide ? false, silent ? false }:
let
  python = pkgs.python3.withPackages (ps: [ ps.websockets ]);
  worker = pkgs.writeShellScript "fixture-worker" ''
    exec ${python}/bin/python3 -u /etc/provider.py "$@"
  '';
  endpoint = pkgs.runCommand "guest-link" { nativeBuildInputs = [ pkgs.patchelf ]; } ''
    cp ${driver} "$out"
    chmod +wx "$out"
    patchelf --set-interpreter ${pkgs.stdenv.cc.bintools.dynamicLinker} \
      --set-rpath ${pkgs.lib.makeLibraryPath [ pkgs.stdenv.cc.cc.lib pkgs.glibc ]} "$out"
  '';
in if wide || silent then import ./wide.nix { inherit pkgs candidate endpoint python silent worker pack workerd; }
else pkgs.testers.runNixOSTest {
  name = "real-program";
  nodes.guest = {
    environment.etc."matrix-machine/workspaces.json".text = import ./host/workspaces.nix "guest";
    environment.systemPackages = [ workerd pkgs.util-linux pkgs.bash ];
    virtualisation.memorySize = 3072;
    virtualisation.cores = 2;
    users.users.fixture = {
      isNormalUser = true;
      uid = 1000;
      linger = true;
    };
    environment.etc."story.py".source = ./story.py;
    environment.etc."provider.py".source = ./provider.py;
  };
  testScript = ''
    guest.start()
    guest.wait_for_unit("user@1000.service")
    guest.succeed("touch /run/real-program-guest && cp -r ${pack} /etc/session-fixture")
    status, output = guest.execute(
        "runuser -u fixture -- env XDG_RUNTIME_DIR=/run/user/1000 "
        "${python}/bin/python3 -u /etc/story.py "
        "${candidate}/bin/next-machine-copy ${endpoint} ${worker}", timeout=2400)
    print(output)
    if status != 0:
        print(guest.succeed("journalctl -b _UID=1000 --no-pager -n 25"))
        raise Exception("real program test failed")
  '';
}

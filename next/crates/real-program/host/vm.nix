{ repetition ? 1, pkgs, candidate, binaries, pack, workerd, previous ? null, search ? false, suite ? "both", edge ? null, packages ? null, acpWorker ? null }:
let
  python = pkgs.python3.withPackages (ps: [ ps.websockets ]);
  worker = pkgs.writeShellScript "guest-worker" ''
    exec ${python}/bin/python3 -u /etc/provider.py "$@"
  '';
  program = name: programFrom binaries name;
  programFrom = source: name: pkgs.runCommand "guest-${name}" { nativeBuildInputs = [ pkgs.patchelf ]; } ''
    cp ${source}/${name} "$out"
    chmod +wx "$out"
    patchelf --set-interpreter ${pkgs.stdenv.cc.bintools.dynamicLinker}       --set-rpath ${pkgs.lib.makeLibraryPath [ pkgs.stdenv.cc.cc.lib pkgs.glibc pkgs.sqlite pkgs.openssl ]} "$out"
  '';
  common = {
    environment.etc."matrix-machine/workspaces.json".text = import ./workspaces.nix suite;
    virtualisation.memorySize = 3072;
    virtualisation.cores = 2;
    users.users.fixture = { isNormalUser = true; uid = 1000; linger = true; };
    environment.etc."provider.py".source = ../provider.py;
  };
  host = {
    imports = [ common ];
    environment.systemPackages = [ workerd pkgs.util-linux pkgs.bash pkgs.openssh ];
    environment.etc."story.py".source = ../story.py;
    environment.etc."guest.py".source = ./guest.py;
    environment.etc."as-service".source = program "service";
    environment.etc."previous-service" = pkgs.lib.mkIf (suite == "codex-upgrade") {
      source = programFrom previous "service";
    };
    environment.etc."prepare".source = program "prepare";
  };
  setup = "touch /run/real-program-guest && cp -r ${pack} /etc/session-fixture";
in if edge != null then
  import ./tls.nix { inherit pkgs common host python worker candidate pack suite edge acpWorker packages; }
else if packages != null then
  import ./packages.nix { inherit repetition search pkgs host python acpWorker candidate packages suite setup; }
else if suite == "wide" || suite == "silent" then
  import ./remote.nix { inherit pkgs common host python worker candidate pack suite; }
else pkgs.testers.runNixOSTest {
  name = "host-guest-${suite}";
  nodes.guest = host;
  testScript = ''
    guest.start()
    guest.wait_for_unit("user@1000.service")
    guest.succeed("${setup}")
    status, output = guest.execute(
        "runuser -u fixture -- env XDG_RUNTIME_DIR=/run/user/1000 "
        "${python}/bin/python3 -u /etc/guest.py "
        "${candidate}/bin/next-machine-copy ${worker} ${suite}", timeout=2400)
    print(output)
    assert status == 0
  '';
}

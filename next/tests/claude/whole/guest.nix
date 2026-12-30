# One disposable VM without a network card. Every program that belongs to the
# account is a fake, everything of this repository is the built release.
{ pkgs, installation, previous, machine, worker, cutover, content, earlier, executor, scenario ? "whole", chain ? null, cells ? "" }:
assert builtins.elem scenario [ "whole" "cuts" "crash" "empty" "shared" "chain" "chain-control" ];
let
  python = pkgs.python3.withPackages (ps: [ ps.websockets ]);
  tool = pkgs.runCommand "guest-cutover" { nativeBuildInputs = [ pkgs.patchelf ]; } ''
    cp ${cutover} "$out"
    chmod +wx "$out"
    patchelf --set-interpreter ${pkgs.stdenv.cc.bintools.dynamicLinker} \
      --set-rpath ${pkgs.lib.makeLibraryPath [ pkgs.stdenv.cc.cc.lib pkgs.glibc pkgs.sqlite ]} "$out"
  '';
in pkgs.testers.runNixOSTest {
  name = "claude-${scenario}";
  nodes.guest = {
    virtualisation.vlans = [ ];
    virtualisation.qemu.networkingOptions = pkgs.lib.mkForce [ "-nic none" ];
    virtualisation.memorySize = 4096;
    virtualisation.cores = 4;
    virtualisation.diskSize = 6000;
    virtualisation.writableStore = true;
    networking.useDHCP = false;
    networking.dhcpcd.enable = false;
    services.timesyncd.enable = false;
    # The story lives there. The service refuses new work below 1 GiB of room.
    services.logind.settings.Login.RuntimeDirectorySize = "3G";
    boot.kernelModules = [ "dummy" ];
    users.users.fixture = { isNormalUser = true; uid = 1000; linger = true; };
    environment.systemPackages = with pkgs; [ git iproute2 openssh openssl util-linux ];
    environment.etc = {
      "guest-python" = { source = "${python}/bin/python3"; };
      "driver.py".source = ./driver.py;
      "floor.sh".source = ./floor.sh;
      "local.py".source = ./local.py;
      "endpoint.py".source = ../endpoint.py;
      "tool.py".source = ../../../crates/service/tests/execution_guest/tool.py;
      "old.sql".source = ../../../tools/cutover/tests/old.sql;
      "client.json".source = ../../../crates/signin/testdata/client.json;
      "execution.json".source = executor;
      "guest.json".text = builtins.toJSON {
        installation = "${installation}";
        previous = "${previous}";
        machine = "${machine}/bin/next-machine-copy";
        worker = "${worker}/bin/matrix-acp-worker";
        cutover = "${tool}";
        content = "${content}";
        earlier = "${earlier}";
        bun = "${pkgs.bun}/bin/bun";
        inherit scenario cells;
      };
    } // pkgs.lib.optionalAttrs (chain != null) { "chain.js".source = chain; };
  };
  testScript = ''
    guest.start()
    guest.wait_for_unit("user@1000.service")
    guest.succeed("touch /run/real-program-guest", "test \"$(ls /sys/class/net)\" = lo",
                  "test -z \"$(ip -4 route show)\"", "test -z \"$(ip -6 route show default)\"")
    guest.succeed("bash /etc/floor.sh")
    status, output = guest.execute("${python}/bin/python3 -u /etc/driver.py 2>&1", timeout=${if chain != null then "5400" else "1500"})
    print(output)
    assert status == 0
  '';
}

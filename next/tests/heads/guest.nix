# One disposable VM without a network card. It holds the service, a worker
# Machine without files and two Machines with files, each enrolled by itself.
{ pkgs, service, previous, machine, worker, workerd, executor, content, session, provider, cuts ? "3" }:
let
  inherit (pkgs) lib;
  claude = provider == "claude-code";
  python = pkgs.python3.withPackages (ps: [ ps.websockets ]);
  program = pkgs.runCommand "guest-service" { nativeBuildInputs = [ pkgs.patchelf ]; } ''
    mkdir -p "$out/bin"
    cp ${service} "$out/bin/service"
    chmod +wx "$out/bin/service"
    patchelf --set-interpreter ${pkgs.stdenv.cc.bintools.dynamicLinker} \
      --set-rpath ${pkgs.lib.makeLibraryPath [ pkgs.stdenv.cc.cc.lib pkgs.glibc pkgs.sqlite pkgs.openssl ]} "$out/bin/service"
  '';
in pkgs.testers.runNixOSTest {
  name = "heads-${provider}";
  nodes.guest = {
    virtualisation.vlans = [ ];
    virtualisation.qemu.networkingOptions = pkgs.lib.mkForce [ "-nic none" ];
    virtualisation.memorySize = 6144;
    virtualisation.cores = 4;
    virtualisation.diskSize = 6000;
    virtualisation.writableStore = true;
    networking.useDHCP = false;
    networking.dhcpcd.enable = false;
    services.timesyncd.enable = false;
    services.logind.settings.Login.RuntimeDirectorySize = "3G";
    boot.kernelModules = [ "dummy" ];
    users.users.fixture = { isNormalUser = true; uid = 1000; linger = true; };
    environment.systemPackages = with pkgs; [ git iproute2 openssh openssl util-linux ] ++ [ workerd ];
    environment.etc = {
      "guest-python" = { source = "${python}/bin/python3"; };
      "heads.py".source = ./driver.py;
      "claude.py".source = ./claude.py;
      "driver.py".source = ../claude/whole/driver.py;
      "floor.sh".source = ../claude/whole/floor.sh;
      "client.json".source = ../../crates/signin/testdata/client.json;
      "policy.json".source = ../../host/accounts + "/${if claude then "claude-own" else provider}.json";
      "account.json".source = ../../plugins + "/${provider}/account${lib.optionalString claude "-own"}.json";
      "manifest.json".source = ../../plugins + "/${provider}/manifest.json";
      "program.json".source = ../../plugins + "/${provider}/program.json";
      "replay.jsonl".source = ../../crates/service/tests/join/replay.jsonl;
      "execution.json".source = executor;
      "guest.json".text = builtins.toJSON {
        installation = "${program}";
        machine = "${machine}/bin/next-machine-copy";
        worker = "${worker}/bin/matrix-acp-worker";
        content = "${content}";
        session = "${session}";
        inherit provider cuts;
        previous = "${previous}";
      };
    };
  };
  testScript = ''
    guest.start()
    guest.wait_for_unit("user@1000.service")
    guest.succeed("touch /run/real-program-guest", "test \"$(ls /sys/class/net)\" = lo",
                  "test -z \"$(ip -4 route show)\"", "test -z \"$(ip -6 route show default)\"")
    guest.succeed("VENDORS='anthropic google' bash /etc/floor.sh")
    status, output = guest.execute("${python}/bin/python3 -u /etc/${if claude then "claude" else "heads"}.py 2>&1", timeout=4800)
    print(output)
    assert status == 0
  '';
}

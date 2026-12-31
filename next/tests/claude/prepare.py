"""Build the VM recipe in a fresh directory without editing either harness."""
from pathlib import Path
import shutil
import subprocess
import sys

here = Path(__file__).resolve().parent
base = here.parents[1] / "crates/service/tests/execution_guest"
target = Path(sys.argv[1]).resolve()
target.mkdir()
pin = "a6c2fce6bdc2812885bc09eef5542f3047226705"
subprocess.run(["git", "archive", pin, "next/crates/real-program",
                "-o", target / "guest.tar"], check=True)
subprocess.run(["tar", "-xf", target / "guest.tar", "-C", target], check=True)
harness = target / "next/crates/real-program"
(harness / ".guest-copy").touch()
subprocess.run([sys.executable, base / "overlay.py", harness], check=True)
host = harness / "host"
for file in ("endpoint.py", "cut.py", "checks.py", "boundary.py"):
    shutil.copy(here / file, host / file)


def edit(name, old, new):
    path = host / name
    source = path.read_text()
    if source.count(old) != 1:
        raise SystemExit(f"review changed {name}: {old}")
    path.write_text(source.replace(old, new))


edit("vm.nix", "let\n  python", 'assert builtins.elem scenario [ "cut" "repeat" "agent" "signals" ];\nlet\n  python')
edit("vm.nix", "executor, packages", "executor, scenario, packages")
edit("vm.nix", "inherit executor", "inherit scenario program executor")
edit("packages.nix", "{ executor,", "{ scenario, program, executor,")
edit("packages.nix", "    virtualisation.vlans", """
    virtualisation.qemu.networkingOptions = pkgs.lib.mkForce [ "-nic none" ];
    networking.useDHCP = false;
    environment.etc."endpoint.py".source = ./endpoint.py;
    environment.etc."cut.py".source = ./cut.py;
    environment.etc."checks.py".source = ./checks.py;
    environment.etc."boundary.py".source = ./boundary.py;
    environment.etc."service_tests".source = program "service_tests";
    environment.etc."rules".source = program "rules";
    environment.etc."machine_floor".source = program "machine_floor";
    environment.etc."repeat-mutant" = pkgs.lib.mkIf (scenario == "repeat") { text = "1"; };
    virtualisation.vlans""")
edit("packages.nix", "pkgs.iproute2 pkgs.git", "pkgs.iproute2 pkgs.git pkgs.openssl")
edit("packages.nix", ', "for dev in /sys/class/net/eth*; do ip link set $(basename $dev) down; done"', "")
edit("packages.nix", "    status, output", """    guest.succeed("test $(ls /sys/class/net) = lo",
                  "test -z \\"$(ip -4 route show)\\"", "test -z \\"$(ip -6 route show default)\\"")
    check = "runuser -u fixture -- ${python}/bin/python3 -u /etc/"
    print(guest.succeed(check + "endpoint.py"))
    status, output = guest.execute(check + "checks.py ${scenario}")
    print(output)
    assert status == 0
    status, output""")
edit("packages.nix", "/etc/split.py ", "/etc/cut.py ")
edit("guest.py", "                            self.before_snapshot(host, packet)",
     """                            if self.before_snapshot(host, packet):
                                continue""")
edit("split.py", '            request["worker_epoch"] = claimed_epoch',
     '''            if label == "probe_foreign":
                request["session_id"] = "n-other"
            request["worker_epoch"] = claimed_epoch''')
edit("split.py", '        result = describe("probe_current", epoch)',
     '''        assert describe("probe_foreign", epoch) == dict(kind="refused", reason="identity_mismatch")
        result = describe("probe_current", epoch)''')
edit("acp.py", "            import runpy", """            import runpy
            import sys
            sys.path.insert(0, "/etc")
            from endpoint import prompt
            status, body = prompt()
            assert status == 200 and b'event: message_stop' in body""")
source, run = (host / "split.py").read_text().split("os.umask(0o077)")
(host / "split.py").write_text(source)
with (host / "cut.py").open("a") as file:
    file.write("\nfrom split import BASE, os, subprocess\nos.umask(0o077)")
    file.write(run.replace("trial = Split(", "trial = Cut("))
print(host / "vm.nix")

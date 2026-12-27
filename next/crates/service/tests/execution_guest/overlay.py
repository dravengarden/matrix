"""Adapt a disposable copy of the real-program harness for the split story."""
from pathlib import Path
import shutil
import sys

root = Path(sys.argv[1])
assert (root / ".guest-copy").is_file()
host = root / "host"
for name in ("split.py", "tool.py"):
    shutil.copy(Path(__file__).parent / name, host / name)


def edit(name, old, new):
    path = host / name
    text = path.read_text()
    assert text.count(old) == 1, old
    path.write_text(text.replace(old, new))


edit("vm.nix", "packages ? null", "executor, packages ? null")
edit("vm.nix", "inherit pkgs host python acpWorker", "inherit executor pkgs host python acpWorker")
edit("packages.nix", "{ pkgs, host,", "{ executor, pkgs, host,")
edit("packages.nix", 'suite [ "codex"', 'suite [ "split" "codex"')
edit("packages.nix", "[ pkgs.iproute2 ];", """[ pkgs.iproute2 pkgs.git ];
    environment.etc."execution.json".source = executor;
    environment.etc."split.py".source = ./split.py;
    environment.etc."tool.py".source = ./tool.py;""")
edit("packages.nix", "-u /etc/installed.py ", "-u /etc/split.py ")
edit("acp.py", "        record(name)", """        record(name)
        if name == "first":
            import runpy
            runpy.run_path("/etc/tool.py")
            (root/"roundtrip").touch()""")
edit("guest.py", "                            if self.machine_only(packet):",
     """                            self.before_snapshot(host, packet)
                            if self.machine_only(packet):""")

if sys.argv[2:] == ["--resume"]:
    # Reuse the pinned conversation's hibernation proof and session/load checks.
    edit("packages.nix", "    virtualisation.vlans", """    virtualisation.qemu.networkingOptions = pkgs.lib.mkForce [ "-nic none" ];
    networking.useDHCP = false;
    virtualisation.vlans""")
    edit("packages.nix", "for dev in /sys/class/net/eth*; do ip link set $(basename $dev) down; done",
         "test $(ls /sys/class/net) = lo")
    path = host / "split.py"
    source, _ = path.read_text().split("trial = Split(")
    path.write_text(source + """
import conversation
conversation.exercise(Split, BASE, Path(sys.argv[4]), False)
""")
    edit("conversation.py", '            self.call("stop",', '''            self.interruptions()
            self.call("stop",''')
    edit("conversation.py", '            self.call("resume", "resume")', '''            self.restart_host()
            self.call("resume", "resume")''')
    edit("conversation.py", '            assert self.snapshot["agent_session_id"] == "guest-thread-codex"',
         '''            assert self.snapshot["agent_session_id"] == "guest-thread-codex"
            assert self.binding == self.original
            assert (Path(self.binding["workspace"]["cwd"])/"proof").read_text() == "once"
            print("PASS split hibernation, service restart and Resume on original workspace", flush=True)''')

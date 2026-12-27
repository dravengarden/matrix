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

if sys.argv[2:] in (["--resume"], ["--recover"]):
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

if sys.argv[2:] == ["--recover"]:
    # Lose just the keeper, as on a code Machine reboot. The worktree and
    # Machine contract survive. No other process in the guest is stopped.
    edit("conversation.py", '            self.call("resume", "resume")', '''            import subprocess
            unit = "cowboy-execution-" + self.original["environment"]["incarnation"] + ".service"
            subprocess.run(["systemctl", "--user", "stop", unit], check=True)
            self.call("resume", "resume")
            self.until(lambda: (self.state["sessions"][0].get("issue") or {}).get(
                "input_id", "").startswith("recover:"))
            assert len((self.root/"worker-pids").read_text().splitlines()) == 1
            issue = self.state["sessions"][0]["issue"]
            self.call("reevaluate", "restore", input_id=issue["input_id"])''')
    edit("conversation.py", "            assert self.binding == self.original", '''            old, new = self.original, self.binding
            for key in ("id", "workspace", "runtime", "access"):
                assert old[key] == new[key]
            assert new["revision"] == old["revision"] + 1
            for key in ("incarnation", "id"):
                assert old["environment"][key] != new["environment"][key]
            print("PASS person recovered the lost keeper on the original worktree", flush=True)''')

if sys.argv[2:] in (["--reboot"], ["--reboot-break"]):
    for name in ("reboot.nix", "reboot.py"):
        shutil.copy(Path(__file__).parent / name, host / name)
    edit("vm.nix", "import ./packages.nix {", "import ./reboot.nix {")
    if sys.argv[2:] == ["--reboot-break"]:
        edit("reboot.py", "mutate = False", "mutate = True")
    path = host / "split.py"
    path.write_text(path.read_text().split("os.umask(0o077)")[0])
    edit("guest.py", "                            self.before_snapshot(host, packet)",
         """                            if self.before_snapshot(host, packet):
                                continue""")
    edit("conversation.py", '            self.call("stop",', '''            self.original = self.binding
            self.call("stop",''')
    edit("conversation.py", '            self.call("resume", "resume")',
         '            self.reboot_and_recover()')
    edit("conversation.py", '            assert self.snapshot["agent_session_id"] == "guest-thread-codex"',
         '''            assert self.snapshot["agent_session_id"] == "guest-thread-codex"
            self.verify_recovery()''')

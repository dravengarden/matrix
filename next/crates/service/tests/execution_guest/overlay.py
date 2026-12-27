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

"""On ovh, as root, under the live lock: delete the copies of the ledger that a killed rehearsal or check left behind.

rehearse.py, reader.py and snapshot.py work on copies in folders of their own and remove them at the end, but not when
they are killed. One that a process or a unit still uses stays; so do all while another tool of a kit runs.
"""
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys

HOME, PROC = Path("/opt/matrix-next"), Path("/proc")
COPY = re.compile(r"\.(rehearsal|sixteenth-check|read)-[a-z0-9_]{8}")      # the names of tempfile
INSIDE = re.compile(r"component\.sock|ledger|witness|copies|signin|[0-9a-f]{12}|generation(\.lock)?|config|ledger\.sqlite(-wal|-shm|-journal)?")
# However they are started: from a kit, from the tools of an older one, or by hand in their folder.
TOOL = re.compile(r"\b(rehearse|reader|snapshot|counts|quiet|pair)\.py|\b(switch|back|setting|recover|look)\.sh")


def running():
    """What every process and every running unit names."""
    found = []
    for entry in PROC.iterdir():
        if entry.name.isdigit() and int(entry.name) != os.getpid():
            try:
                found.append((entry / "cmdline").read_bytes().replace(b"\0", b" ").decode(errors="replace"))
                for link in [entry / "cwd", *(entry / "fd").iterdir()]:
                    try:
                        found.append(os.readlink(link))
                    except FileNotFoundError:
                        pass
            except (FileNotFoundError, ProcessLookupError):
                pass      # it ended
    units = subprocess.run(["systemctl", "show", "*", "--type=service", "--state=active,activating,deactivating", "-p", "ReadWritePaths"],
                           capture_output=True, text=True, check=True).stdout
    return found + units.splitlines()


def main():
    copies = [p for p in sorted(HOME.iterdir()) if COPY.fullmatch(p.name) and stat.S_ISDIR(p.lstat().st_mode)]
    if not copies:
        return
    used = running()
    if any(TOOL.search(line) for line in used):
        print(f"{len(copies)} copies of the ledger stay: another tool of a kit runs")
        return
    for path in copies:
        if any(str(path) in line for line in used):
            print(f"{path.name} stays, it is in use")
        elif not all(INSIDE.fullmatch(name) for name in os.listdir(path)):
            print(f"{path.name} stays, it holds something else")
        else:
            shutil.rmtree(path)
            print(f"{path.name} was left by a killed check, deleted")


if __name__ == "__main__":
    sys.exit(main())

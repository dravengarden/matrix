"""A staged upload unit must select its own reader without moving the service."""
from pathlib import Path
import subprocess
import sys

base, candidate, reader = [Path(s).resolve(strict=True) for s in sys.argv[1:]]
units = Path("lib/systemd/system")
unit, timer = (f"matrix-next-upload.{suffix}" for suffix in ("service", "timer"))
assert (base / units / timer).read_bytes() == (candidate / units / timer).read_bytes()
cmd, = (line[10:] for line in (candidate / units / unit).read_text().splitlines()
        if line.startswith("ExecStart="))
assert cmd == "/opt/matrix-next/upload-active/upload", "uploader still follows the service"
program = subprocess.check_output(["bash", "-ec", 'function exec() { type -P service; }; source "$1"',
                                   "probe", candidate / "upload"], text=True).strip()
assert Path(program).resolve(strict=True) == reader / "bin/service"
print("independent upload launcher, exact reader, unchanged timer")

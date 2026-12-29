"""Guest-only first start fills the service cgroup. Its restart runs the service."""
import os
from pathlib import Path
import sys

marker = Path("/var/lib/matrix-next/store/pressure-test")
if marker.exists():
    os.execv(sys.argv[1], sys.argv[1:])

# Touch every page and keep it resident. A hard limit must end this process.
blocks = []
for n in range(110):
    blocks.append(b"x" * (10 * 1024 * 1024))
    if n == 89:
        marker.write_text("900 MiB")
        print("Pressure test reached 900 MiB", flush=True)
sys.exit("The 1024 MiB hard limit was not enforced")

"""Refuse to go on unless this machine has no way to any other one."""
import errno
import os
from pathlib import Path
import socket
import sys

faults = []


def need(right, text):
    print("ISOLATION", "ok" if right else "FAULT", text, flush=True)
    if not right:
        faults.append(text)


need(os.getuid() == 0 and os.getpid() != 1 and Path("/guest/driver.py").is_file(), "runs in the guest")
cards = [p for p in Path("/sys/bus/pci/devices").iterdir() if (p / "class").read_text().startswith("0x02")]
need(not cards, "no network card on the bus")
# Host sockets could also leave a guest without a card.
virtio = {p.name: (p / "device").read_text().strip() for p in Path("/sys/bus/virtio/devices").iterdir()}
kinds = sorted(int(v, 16) for v in virtio.values())
need(set(kinds) <= {2, 4}, f"only disks and randomness on virtio: {kinds}")
need(kinds.count(2) == 1 and Path("/sys/block/vda/ro").read_text().strip() == "1", "one disk, read-only")
need(os.listdir("/sys/class/net") == ["lo"], "only the loopback device")
release = os.uname().release
drivers = [str(p) for p in Path("/lib/modules", release).rglob("*") if "/drivers/net/" in str(p)]
need(not drivers, "no network driver to load")
routes = [line.split()[0] for line in Path("/proc/net/route").read_text().splitlines()[1:]]
need(not [r for r in routes if r != "lo"], "no route")
six = Path("/proc/net/ipv6_route")
need(not six.exists() or all(line.split()[-1] == "lo" for line in six.read_text().splitlines()), "no IPv6 route")
for family, address in ((socket.AF_INET, "1.1.1.1"), (socket.AF_INET, "10.0.2.2"), (socket.AF_INET, "192.168.0.1"),
                        (socket.AF_INET, "169.254.169.254"), (socket.AF_INET6, "2606:4700:4700::1111")):
    for kind in (socket.SOCK_STREAM, socket.SOCK_DGRAM):
        try:
            with socket.socket(family, kind) as it:
                it.settimeout(2)
                it.connect((address, 443))
            answer = "reached"
        except OSError as error:
            answer = errno.errorcode.get(error.errno, str(error))
        need(answer in ("ENETUNREACH", "EADDRNOTAVAIL", "EAFNOSUPPORT"), f"{address} {kind.name}: {answer}")
if faults:
    print("ISOLATION STOP nothing is started", flush=True)
    sys.exit(1)
print("ISOLATION PASS", flush=True)

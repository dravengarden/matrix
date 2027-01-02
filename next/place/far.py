#!/usr/bin/env python3
"""Sends a device that is far from here to the service itself.

Abroad the way over this place is a detour. A browser takes the next address of
the name only when it is refused before its connection stands, and the round trip
is known only after that. So this learns from the connections a device has, and
refuses its next ones. What is open stays open.

The kernel measures, nothing is sent for it: `minrtt` is the shortest round trip
of a connection in the last five minutes. A bad line has long ones beside short
ones, so only distance keeps the shortest one long. FAR is where the direct way
from China begins: whoever is wrongly refused loses nothing by it.

The kernel also ends a refusal, whether this program runs or not. Then the device
may come and is measured anew."""
import json
import os
import re
import signal
import subprocess
import sys
import time

EVERY = float(os.environ.get("FAR_EVERY", 5))
FAR = 150.0  # ms
LOOKS = 12  # so many in a row, each with traffic since the one before: a minute
FORGET = 120 * EVERY  # without traffic for so long it begins again
REFUSED = int(360 * EVERY)  # half an hour; at most one change back and forth in it

TABLE = """
add table inet matrix_place_far
delete table inet matrix_place_far
table inet matrix_place_far {
  set far { type ipv4_addr; flags timeout; size 256; }
  chain in {
    type filter hook input priority filter - 5; policy accept;
    ip daddr %s tcp dport 443 tcp flags & (syn | ack) == syn ip saddr @far counter reject with tcp reset
  }
}
"""


class Device:
    def __init__(self):
        self.far, self.seen, self.until = 0, 0.0, 0.0

    def look(self, now, shortest):
        """True when its next connections are to be refused."""
        if now - self.seen > FORGET:
            self.far = 0
        self.seen = now
        self.far = self.far + 1 if shortest >= FAR else 0
        if self.far < LOOKS or now < self.until:
            return False
        self.until = now + REFUSED
        return True


def connections(text):
    """Of each: the device, its port, packets that came, shortest round trip."""
    for row in text.splitlines():
        peer = re.match(r"\s*\d+\s+\d+\s+\S+\s+(\d+\.\d+\.\d+\.\d+):(\d+)\s", row + " ")
        came, shortest = re.search(r"\bsegs_in:(\d+)", row), re.search(r"\bminrtt:([\d.]+)", row)
        if peer and came and shortest:
            yield peer[1], peer[2], int(came[1]), float(shortest[1])


def main():
    here = next(one for one in os.environ["PLACE_BIND"].split() if ":" not in one)
    nft = lambda text: subprocess.run(["nft", "-f", "-"], input=text, text=True, check=True, timeout=10)
    nft(TABLE % here)
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    asks = ["ss", "-tinHO", "state", "established", "src", f"{here}:443"]
    devices, before = {}, {}
    while True:
        text = subprocess.run(asks, capture_output=True, text=True, check=True, timeout=10).stdout
        now, came, shortest = time.monotonic(), {}, {}
        for device, port, packets, trip in connections(text):
            came[device, port] = packets
            if packets != before.get((device, port)):
                shortest[device] = min(trip, shortest.get(device, trip))
        before = came
        for device, trip in shortest.items():
            if devices.setdefault(device, Device()).look(now, trip):
                nft(f"add element inet matrix_place_far far {{ {device} timeout {REFUSED}s }}")
                # No address: one of a few devices, and the time tells which.
                print(json.dumps({"event": "far", "shortest_ms": round(trip), "seconds": REFUSED}), flush=True)
        time.sleep(EVERY)


if __name__ == "__main__":
    main()

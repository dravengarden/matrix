#!/usr/bin/env python3
"""Which of the two ways to the service is the better one now.

Every two seconds it asks the service who is there, over one standing connection
on the calls line of each way. While b is better the file `prefer-b` exists. The
gateway reads that for each new request; nothing under way is moved. Without this
program the gateway uses a, and b when a is gone.

While neither way leads to the service the file `no-way` exists and the gateway
is ended. Its unit does not start it again before a way is back. So a phone is
refused here at once, and its browser takes the next address of the name, which
is the service itself. While a node of the service on this host (PLACE_NODE)
answers from its copy, the gateway stays: there is something to read here
without any way."""
import http.client
import json
import os
from pathlib import Path
import signal
import socket
import ssl
import statistics
import threading
import time

EVERY, LIMIT = 2.0, 6.0
LATE = 1.5  # no answer for so long: the other way, if that one answers
SLOW, MORE, FOR = 1.5, 0.15, 10.0  # slower by this, for so long
REST = 10.0  # between two changes, unless the way is gone
LOST = 8.0  # neither way for so long: nobody is served here
GONE = float("inf")


class Way:
    """What is known about one way. Times are in seconds."""

    def __init__(self):
        self.took, self.good, self.asked, self.seen = [], 0, None, []

    def began(self, now):
        self.asked = now

    def ended(self, now, ok):
        took, self.asked = now - self.asked, None
        self.seen.append(took if ok else None)
        if ok:
            self.good += 1
            self.took = [*self.took[-4:], took]
        else:
            self.good, self.took = 0, []

    def score(self, now):
        # After a failure three good answers, so that a shaky way does not count.
        if self.good < 3:
            return GONE
        waiting = now - self.asked if self.asked is not None else 0
        usual = statistics.median(self.took)
        return max(usual, waiting) if waiting > LATE else usual


class Choice:
    def __init__(self):
        self.ways, self.now, self.changed, self.slow = {"a": Way(), "b": Way()}, "a", -GONE, None
        self.lost = None  # since when neither way is there

    def open(self, at):
        """Does a way lead to the service?"""
        if min(way.score(at) for way in self.ways.values()) < GONE:
            self.lost = None
        elif self.lost is None:
            self.lost = at
        return self.lost is None or at - self.lost < LOST

    def look(self, at):
        """The reason of a change, or nothing."""
        here = self.ways[self.now].score(at)
        other = "b" if self.now == "a" else "a"
        there = self.ways[other].score(at)
        slow = here > SLOW * there + MORE
        self.slow = (self.slow if self.slow is not None else at) if slow else None
        why = None
        if here == GONE and there < GONE:
            why = "gone"
        elif there < LATE / 2 and at - self.changed >= REST:
            if here > LATE and self.ways[self.now].asked is not None:
                why = "silent"
            elif slow and at - self.slow >= FOR:
                why = "slow"
        if why:
            self.now, self.changed, self.slow = other, at, None
        return why


def ask(way, address, name, context):
    """Forever: one connection, one question at a time."""
    host, port = address.rsplit(":", 1)
    line = None
    while True:
        began = time.monotonic()
        way.began(began)
        ok = False
        try:
            if line is None:
                raw = socket.create_connection((host, int(port)), timeout=LIMIT)
                raw.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                line = http.client.HTTPConnection(name)
                line.sock = context.wrap_socket(raw, server_hostname=name)
                way.began(time.monotonic())  # the handshake says nothing about a call
            line.request("GET", "/healthz")
            reply = line.getresponse()
            reply.read()
            ok = reply.status == 200
        except (OSError, http.client.HTTPException):
            pass
        if not ok and line is not None:
            line.close()
            line = None
        way.ended(time.monotonic(), ok)
        time.sleep(max(0.2, EVERY - (time.monotonic() - began)))


def health(address, name):
    """What the node says about itself, or nothing."""
    if not address:
        return {}
    host, port = address.rsplit(":", 1)
    try:
        line = http.client.HTTPConnection(host, int(port), timeout=1)
        try:
            line.request("GET", "/healthz", headers={"Host": name})
            said = json.loads(line.getresponse().read(4096))
            return said if isinstance(said, dict) else {}
        finally:
            line.close()
    except (OSError, http.client.HTTPException, ValueError):
        return {}


def there(address, name):
    """Does the node answer from its copy? One that the main refused, or that
    is too old for what the main stores, only leads to the main."""
    return health(address, name).get("copy") is True


def node_row(said):
    """Whether the copy serves, how old it is and how often it said the same as
    the main. Only numbers."""
    checked = said.get("checked")
    numbers = {"age_ms": said.get("age_ms"), **(checked if isinstance(checked, dict) else {})}
    return {"there": int(bool(said)), "copy": int(said.get("copy") is True),
            **{key: count for key, count in numbers.items() if isinstance(count, int)}}


def end(file, before):
    """Ends the gateway once. It runs as the same user."""
    try:
        pid = int(Path(file).read_text())
        if pid != before:
            os.kill(pid, signal.SIGTERM)
        return pid
    except (OSError, ValueError):
        return before  # It does not run.


def main():
    state, name = Path(os.environ["PLACE_STATE"]), os.environ["PLACE_NAME"]
    context = ssl.create_default_context(cafile=os.environ.get("PLACE_CA") or None)
    host, port = os.environ["PLACE_WATCH"].rsplit(":", 1)
    out = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)

    def tell(**what):
        try:
            out.sendto(json.dumps(what).encode(), (host, int(port)))
        except OSError:
            pass  # Nobody listens, and that is fine.

    mark = state / "prefer-b"
    shut = state / "no-way"
    mark.unlink(missing_ok=True)
    shut.unlink(missing_ok=True)
    choice, ended, node_seen = Choice(), None, -GONE
    node = os.environ.get("PLACE_NODE")
    for key, way in choice.ways.items():
        threading.Thread(target=ask, args=(way, os.environ[f"{key.upper()}_CALLS"], name, context), daemon=True).start()
    told = time.monotonic()
    while True:
        time.sleep(0.25)
        at = time.monotonic()
        why = choice.look(at)
        if why:
            if choice.now == "b":
                mark.touch()
            else:
                mark.unlink(missing_ok=True)
            print(f"way {choice.now}: the other one is {why}", flush=True)
            tell(event="gateway.change", way=choice.now, reason=why)
        leads = choice.open(at)
        if node and (leads or there(node, name)):
            node_seen = at
        # A restart of the node is no reason to close.
        if (leads or at - node_seen < LOST) == shut.exists():
            if shut.exists():
                shut.unlink()
            else:
                shut.touch()
                ended = None
            print("no way to the service" if shut.exists() else "a way to the service again", flush=True)
            tell(event="gateway.change", way="none" if shut.exists() else choice.now, reason="gone" if shut.exists() else "back")
        if shut.exists():
            ended = end(os.environ.get("PLACE_PID", ""), ended)
        if at - told >= 60:
            told = at
            if node:
                tell(event="gateway.node", **node_row(health(node, name)))
            for key, way in choice.ways.items():
                seen, way.seen = way.seen, []
                good = sorted(took for took in seen if took is not None)
                tell(event="gateway.line", way=key, used=int(choice.now == key), asked=len(seen), failed=len(seen) - len(good),
                     **({"rtt_ms": round(statistics.median(good) * 1000, 1), "rtt_p95_ms": round(good[int(0.95 * (len(good) - 1))] * 1000, 1),
                         "rtt_worst_ms": round(good[-1] * 1000, 1)} if good else {}))


if __name__ == "__main__":
    main()

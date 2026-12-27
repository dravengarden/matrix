"""Service half of the two-guest test. The supervisor owns the network fault."""
import contextlib
import json
from pathlib import Path
import queue
import select
import sys
import threading
import time

from websockets.exceptions import ConnectionClosed
from websockets.sync.server import serve
from websockets.protocol import State
sys.path.insert(0, "/etc")
from provider import guest_only, wait_for
from story import Trial


class Remote(Trial):
    def connect(self, timeout=30):
        super().connect(timeout)
        samples = []
        for _ in range(3):
            assert self.ws.ping().wait(timeout=5)
            assert self.ws.latency >= .200, self.ws.latency
            samples.append(round(self.ws.latency * 1000))
        print("consecutive RTT ms", samples)

    def silent(self, last):
        wait_for(self.root / "blackhole", 5)
        # Probe the broken path. No disconnect, socket read timeout, manual
        # check_silence call or test clock may trigger channel retirement.
        pong = self.ws.ping()
        while True:
            left = 34 - (time.monotonic() - last)
            assert left > 0 and select.select([self.driver.stdout], [], [], left)[0]
            line = self.driver.stdout.readline()
            if line == "closed socket\n":
                break
            assert line.startswith("commit "), line
        elapsed = time.monotonic() - last
        assert 29 <= elapsed <= 34, elapsed
        assert not pong.is_set() and self.ws.state is State.OPEN
        print("link retired silent channel after", round(elapsed, 2), "s")
        self.ws.close_socket()
        (self.root / "expired").touch()

    def queued(self):
        self.check_queue()
        last = time.monotonic()
        (self.root / "queued-offline").touch()
        if (self.root / "silent").exists():
            self.silent(last)
        else:
            try:
                while True:
                    self.receive()
            except ConnectionClosed:
                self.input("disconnect")
        before = self.state
        self.connect(timeout=400)
        assert self.state == before
        assert self.snapshot["session_id"] == "n-test"
        assert self.snapshot["current_turn_id"] == self.writes[1].split()[1]
        self.input("inspect")
        self.check_queue()

    def check_queue(self):
        assert [s.split()[0] for s in self.writes] == ["start", "first"]
        assert self.state["items"][1]["state"]["reason"]["tag"] == "queued"
        assert [e["event"] for e in self.state["events"]] == ["config_options", "status", "turn_started"]

    def verify_calls(self):
        # The independent worker log is checked in the other guest.
        (self.root / "expected").write_text("\n".join(self.writes) + "\n")
        question, resolution = self.state["events"][3:5]
        assert question["request_id"] == resolution["request_id"] == "ask"
        assert question["tool_call"] == {"title": "fixture"}
        assert question["options"] == [{"option_id": "yes", "kind": "allow_once"}]
        assert resolution["option_id"] == "yes"

    def run(self):
        self.connected = queue.Queue()
        done = threading.Event()

        def controller(ws):
            self.connected.put(ws)
            done.wait(450)

        with contextlib.ExitStack() as stack:
            self.stack = stack
            listener = stack.enter_context(serve(controller, "0.0.0.0", 8100,
                                                  compression=None, ping_interval=None))
            stack.callback(done.set)
            threading.Thread(target=listener.serve_forever, daemon=True).start()
            self.start()
            self.connect()
            self.story()
            print("history and queue verified", self.writes)
            (self.root / "verified").touch()
            wait_for(self.root / "finish", 30)


if __name__ == "__main__":
    guest_only()
    Remote(Path.cwd(), None, False).run()

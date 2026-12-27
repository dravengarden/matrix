"""Service half of the two-guest test. The supervisor owns the network fault."""
import contextlib
import json
from pathlib import Path
import queue
import sys
import threading

from websockets.exceptions import ConnectionClosed
from websockets.sync.server import serve
sys.path.insert(0, "/etc")
from provider import guest_only, wait_for
from story import Trial


class Remote(Trial):
    def register(self, launch):
        (self.root / "launch").write_text(json.dumps(launch))
        wait_for(self.root / "registered", 25)

    def connect(self, timeout=30):
        super().connect(timeout)
        assert self.ws.ping().wait(timeout=5)
        assert self.ws.latency >= .200, self.ws.latency
        print("measured RTT ms", round(self.ws.latency * 1000))

    def queued(self):
        self.check_queue()
        (self.root / "queued-offline").touch()
        try:
            while True:
                self.receive()
        except ConnectionClosed:
            self.input("disconnect")
        before = self.state
        self.connect(timeout=400)
        assert self.state == before
        assert self.snapshot["session_id"] == "n-test"
        assert self.snapshot["current_turn_id"] == "first"
        self.duplicates()
        self.check_queue()

    def check_queue(self):
        assert self.writes == ["create", "first"]
        assert self.state["queued"] == ["two"]
        assert [e["event"] for e in self.state["events"]] == ["ready", "turn_started"]

    def verify_calls(self, expected):
        # The independent worker log is checked in the other guest.
        assert self.writes == expected
        question, resolution = self.state["events"][3:5]
        assert question["request_id"] == resolution["request_id"] == "ask"
        assert question["tool_call"] == {"title": "fixture"}
        assert question["options"] == [{"optionId": "yes", "kind": "allow_once"}]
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

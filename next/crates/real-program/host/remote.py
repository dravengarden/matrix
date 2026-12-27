"""Real host on the service side of the delayed two-guest network."""
import contextlib
import sys
import time
from pathlib import Path
sys.path.insert(0,"/etc")
from guest import Host, guest_only
from provider import wait_for


class Remote(Host):
    def rtt(self):
        samples = []
        for _ in range(3):
            assert self.ws.ping().wait(timeout=4)
            assert self.ws.latency >= .200
            samples.append(round(self.ws.latency*1000))
        print("consecutive RTT ms",samples)

    def queued(self):
        self.rtt()
        self.input("inspect")
        assert self.state["items"][1]["state"]["reason"]["tag"] == "queued"
        assert self.events() == ["config_options","status","turn_started"]
        old = self.ws
        self.wait_for(lambda: self.request("/healthz")["machine_away_since_ms"]["fixture"] is None)
        (self.root/"queued-offline").touch()
        silent = (self.root/"silent").exists()
        if silent:
            wait_for("blackhole",5)
            pong = old.ping()
        self.wait_for(lambda: self.request("/healthz")["machine_away_since_ms"]["fixture"] is not None,35)
        if silent:
            elapsed = time.monotonic()-self.last_frame
            print("host retired silent channel after",elapsed)
            assert 29 <= elapsed <= 34 and not pong.is_set()
            (self.root/"expired").touch()
        self.wait_for(lambda: self.ws is not old,400)
        self.connect()
        assert self.snapshot["current_turn_id"] == self.writes[1].split()[1]
        assert len(self.writes)==2
        self.rtt()

    def verify_calls(self):
        (self.root/"expected").write_text("\n".join(self.writes)+"\n")

    def run(self):
        self.setup()
        with contextlib.ExitStack() as self.stack:
            self.start()
            self.listen(("0.0.0.0",8100))
            (self.root/"listener").touch()
            self.connect()
            self.story()
            (self.root/"verified").touch()
            wait_for("finish",30)


if __name__ == "__main__":
    guest_only()
    Remote(Path.cwd(),None,False).run()

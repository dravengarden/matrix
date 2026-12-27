"""Carry the service Ping through the offline relay and delay the signed Text."""
import hashlib
import json
from pathlib import Path
import sys
from websockets.frames import Opcode
from websockets.sync.client import ClientConnection

PREFIX = "matrix.egress_facts.v1:"


class Protected:
    def setup(self):
        super().setup()
        # The service owns the challenge in this suite. Disable the older
        # relay-owned probe and let the original signed bytes through.
        self.floor = None
        self.pending = None
        self.ids = set()
        self.nonces = set()
        self.changed = False
        path = self.root/"config"
        data = json.loads(path.read_text())
        policy = Path("/etc/guest-floor")
        data["floors"] = {"fixture": dict(path=str(policy),
            digest=hashlib.sha256(policy.read_bytes()).hexdigest())}
        path.write_text(json.dumps(data))

    def client(self, peer):
        trial = self

        class Relay(ClientConnection):
            nonce = None
            epoch = None
            first = True

            def process_event(self, event):
                super().process_event(event)
                if getattr(event, "opcode", None) == Opcode.PING:
                    data = bytes(event.data)
                    if data.startswith(PREFIX.encode()):
                        nonce = data.decode()[len(PREFIX):]
                        assert len(bytes.fromhex(nonce)) == 16 and nonce not in trial.nonces
                        trial.nonces.add(nonce)
                        self.nonce = nonce
                        peer.ping(data)

            def evidence(self, raw):
                if not raw.startswith(PREFIX):
                    packet = json.loads(raw)
                    if packet["type"] == "hello":
                        self.epoch = packet["hello"]["challenge_id"]
                        assert self.epoch and self.epoch not in trial.ids
                        trial.ids.add(self.epoch)
                    return False
                if raw == PREFIX:
                    self.send(raw)
                    return True
                reply = json.loads(raw[len(PREFIX):])
                assert self.epoch and self.nonce and reply["challenge"] == self.nonce
                self.nonce = None
                facts = reply["facts"]
                address = facts["ipv4_egress"]
                if self.first:
                    assert address == "192.0.2.10" and facts["authorized"]["google"]
                    self.first = False
                    assert trial.pending is None
                    trial.pending = (peer, self, raw)
                else:
                    self.send(raw)
                    if address == "192.0.2.11":
                        assert not facts["authorized"]["google"]
                        trial.changed = True
                return True

        return Relay

    def release_proof(self):
        self.wait_for(lambda: self.pending is not None)
        peer, channel, raw = self.pending
        assert self.ws is peer
        self.pump(.6)
        expected = self.order[:-1] if self.resuming else []
        assert [s.split()[0] for s in self.writes] == expected
        # End is a separate, epoch-pinned command outside the prompt order.
        assert len(self.state["attempts"]) == len(expected) + int(self.resuming), self.state["attempts"]
        assert self.state["sessions"][0]["issue"]["reason"] == "Waiting for a signed floor observation", self.state["sessions"]
        print("Fresh proof required on connection", len(self.ids), file=sys.stderr)
        self.pending = None
        channel.send(raw)

    def replace(self):
        old = self.ws
        old.close()
        self.wait_for(lambda: self.ws is not old and self.pending is not None, 30)
        self.connect()
        assert len(self.ids) == 2

    def drift(self):
        self.input("inspect")
        attempts = self.state["attempts"]
        calls = (self.root/"provider-calls").read_bytes()
        before = self.writes.copy()
        (self.root/"change-route").touch()
        self.wait_for(lambda: self.changed, 40)
        self.until(lambda: (self.state["sessions"][0].get("issue") or {}).get("reason")
                   == "The IPv4 route does not match the floor policy")
        self.call("prompt", "three", text="held after change")
        self.pump(1)
        item = self.state["items"][-1]
        assert item["text"] == "held after change" and item["state"]["tag"] == "held", item
        assert self.state["attempts"] == attempts and self.writes == before
        assert calls == (self.root/"provider-calls").read_bytes()
        print("Changed address held prompt without a claim or write", file=sys.stderr)

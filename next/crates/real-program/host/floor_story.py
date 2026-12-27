"""Carry the service Ping through the offline relay and delay the signed Text."""
import hashlib
import json
from pathlib import Path
import sys
from guest import BASE, NAME, Refused
from websockets.frames import Opcode
from websockets.sync.client import ClientConnection

PREFIX = "matrix.egress_facts.v1:"


class Protected:
    def native_profile(self):
        # Google must obtain its own generation via the browser-code exchange.
        pass

    def setup(self):
        self.account = "22222222-2222-4222-8222-222222222222"
        super().setup()
        # The service owns the challenge in this suite. Disable the older
        # relay-owned probe and let the original signed bytes through.
        self.floor = None
        self.pending = None
        self.ids = set()
        self.nonces = set()
        self.changed = False
        from installed import Installed
        self.controls = []
        self.side = []
        codex = Installed(BASE/"codex", None, False)
        codex.provider = "codex"
        codex.content = Path(sys.argv[4])
        codex.account = "11111111-1111-4111-8111-111111111111"
        codex.root.mkdir()
        (codex.root/"state").symlink_to(self.root/"state")
        (codex.root/"broker").symlink_to(self.root/"broker")
        for flag in ("paired", "no-question", "thread-story"):
            (codex.root/flag).touch()
        codex.setup()
        self.codex = codex
        self.path = codex.path
        path = self.root/"config"
        google = json.loads(path.read_text())
        data = json.loads((codex.root/"config").read_text())
        data["service_id"] = NAME
        data["accounts"] = {"google":google["account"]}
        data["provider_kinds"].update(google["provider_kinds"])
        data["plugins"].append(google["plugins"][1])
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
                    elif trial.changed and address == "192.0.2.10" and facts["authorized"]["google"]:
                        trial.restored = True
                return True

        return Relay

    def release_proof(self):
        self.wait_for(lambda: self.pending is not None)
        peer, channel, raw = self.pending
        assert self.ws is peer
        self.pump(.6)
        if not self.resuming:
            assert not self.controls
            self.pending = None
            channel.send(raw)
            return
        expected = self.order[:-1]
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
        self.order.append("third")
        self.call("prompt", "three", text="held after change")
        self.pump(1)
        item = self.state["items"][-1]
        assert item["text"] == "held after change" and item["state"]["tag"] == "held", item
        assert self.state["attempts"] == attempts and self.writes == before
        assert calls == (self.root/"provider-calls").read_bytes()
        print("Changed address held prompt without a claim or write", file=sys.stderr)
        self.release_side()
        assert before == self.writes and calls == (self.root/"provider-calls").read_bytes()
        (self.root/"restore-route").touch()
        self.wait_for(lambda: self.restored, 42)
        self.until(lambda: self.state["items"][-1]["state"]["tag"] == "delivered")
        self.pump(.5)
        assert self.writes[:-1] == before and self.writes[-1].startswith("third ")
        assert self.state["items"][-1]["state"]["reply"] == "answer third"
        assert (self.root/"provider-calls").read_bytes() == calls + b"third\n"
        assert self.controls == ["begin_native_login", "submit_login_code"]
        print("Restored signed floor released the held prompt exactly once", file=sys.stderr)

    restored = False

    def account_call(self, tag, google=True, **fields):
        return self.request("/v1/account" + ("/google" if google else ""),
                            json.dumps(dict(tag=tag, **fields)))

    def side_command(self, body):
        packet = json.loads(body)
        control = packet.get("command", {})
        kind = control.get("command")
        if kind in ("begin_native_login", "submit_login_code"):
            assert control["request_id"] == "browser"
            if kind == "begin_native_login":
                assert control["provider"] == self.provider and control["account_id"] == self.account
                assert control["spec"]["method"] == "google-subscription"
            self.controls.append(kind)
        cmd = packet.get("frame", {}).get("command", {})
        if cmd.get("session_id") != "n-side" and cmd.get("session", {}).get("session_id") != "n-side":
            return False
        if not self.side:
            assert cmd["command"] == "ensure_session"
            launch = cmd["session"]
            assert launch["provider_account_id"] == self.codex.account
            assert launch["provider_generation_digest"] == self.codex.digest
        self.side.append(cmd["command"])
        self.ws.send(body)
        return True

    def login_and_hold(self):
        assert {p["plugin_id"] for p in self.inventory} >= {"codex", "antigravity"}
        self.account_call("open", number=1, approval="guest")
        try:
            self.account_call("begin_login", operation="browser")
        except Refused:
            pass
        else:
            raise AssertionError("no signed floor yet")
        self.release_proof()
        # Sending the signed frame only queues it on the relay socket.
        self.pump(.3)
        self.account_call("begin_login", operation="browser")

        def status():
            return self.account_call("login_status", request_id="browser")["login"]
        def challenge():
            row = status()
            assert row["state"] == "sent", row.get("detail")
            if row.get("input_required"):
                assert row["verification_url"] == "https://accounts.google.com/o/oauth2/auth?state=offline"
                return True
            return False
        self.wait_for(challenge)
        self.account_call("submit_login_code", request_id="browser", code="synthetic-response")
        self.wait_for(lambda: status()["state"] == "completed")
        assert self.account_call("status")["login_confirmed"]
        assert self.controls == ["begin_native_login", "submit_login_code"]
        print("Google browser code confirmed by the native profile", file=sys.stderr)
        assert self.account_call("status", False)["login_confirmed"]
        self.hold, = self.account_call("status", False)["holds"]
        assert self.hold["reason"] == "guest hold" and not self.account_call("status")["holds"]
        answer = self.request("/accounts/fixture/v1/commands", json.dumps(dict(
            tag="create", operation="side", session="n-side", provider="codex", first="two")))
        assert answer["tag"] == "accepted"
        self.wait_for(lambda: self.side_held(), 3)
        assert not self.side

    def side_held(self):
        page = self.request("/v1/commands",json.dumps(dict(tag="history",session="n-side")))
        item, = page["items"]
        return (page["summary"]["start"] == {"tag": "held", "reason": "Account is on hold."} and item["text"] == "two"
                and item["state"]["tag"] in ("waiting", "held"))

    def side_item(self):
        return self.request("/v1/commands",json.dumps(dict(tag="history",session="n-side")))["items"][0]

    def release_side(self):
        assert not self.side and self.side_held()
        assert self.account_call("status", False)["holds"] == [self.hold]
        print("Codex held before release", file=sys.stderr)
        released = self.account_call("release", False, id=self.hold["id"], reason=self.hold["reason"])
        assert not released["holds"]
        self.wait_for(lambda: self.side_item()["state"]["tag"] == "delivered")
        assert self.side == ["ensure_session", "prompt"]
        assert self.side_item()["state"]["reply"] == "answer second"
        assert (self.codex.root/"provider-calls").read_text().splitlines().count("second") == 1
        print("Codex delivered once after release", file=sys.stderr)

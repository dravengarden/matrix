"""One offline Machine, two live workers, service loss and a guest power cut."""
import contextlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import threading
import time

sys.path.insert(0, "/etc")
from floor_story import Protected
from guest import BASE, Refused, guest_only
from installed import Installed
from login import package

GOOGLE = "n-test"
CODEX = "n-side"
BOOT = Path("/proc/sys/kernel/random/boot_id")


def note(*args):
    print(*args, file=sys.stderr, flush=True)


class Pair(Protected, Installed):
    resuming = False
    provider = "antigravity"

    drain_epoch = None
    end_id = None
    hibernated = False
    confirmed = False

    def observe(self, frame):
        super().observe(frame)
        if frame.get("type") == "crashed_worker_drained":
            assert self.drain_epoch and frame["worker_epoch"] == self.drain_epoch
            assert frame["session_id"] == self.ending == GOOGLE
            self.confirmed = True
        if self.end_id and frame.get("type") == "snapshot":
            worker = frame["worker"]
            if worker["session_id"] == self.ending and worker["state"] == "exited":
                assert worker["exit_detail"] == "hibernated"
                self.hibernated = True
        if self.end_id and frame.get("type") == "command_ack" and frame["command_id"] == self.end_id:
            assert self.hibernated and frame["accepted"]
            self.confirmed = True

    def send(self, body):
        command = json.loads(body).get("frame", {}).get("command", {})
        if command.get("command") == "drain_crashed_worker":
            assert self.ending == command["session_id"] == GOOGLE
            assert not self.drain_epoch
            self.drain_epoch = command["worker_epoch"]
        if command.get("command") == "hibernate_session":
            assert not self.end_id and command["session_id"] == self.ending
            self.end_id = command["command_id"]
        if self.side_command(body):
            return
        if command:
            self.writes.append(command["command"])
        self.ws.send(body)

    def page(self, session):
        return self.request("/v1/commands", json.dumps(dict(tag="history", session=session)))

    def act(self, session, tag, op, **fields):
        body = json.dumps(dict(session=session, tag=tag, operation=op, **fields))
        path = "/accounts/google/v1/commands" if tag == "create" else "/v1/commands"
        for n in range(6):
            try:
                reply = self.request(path, body)
                assert reply["tag"] == "accepted" and reply["operation"] == op, reply
                return
            except Refused as error:
                if "session busy" not in str(error) or n == 5:
                    raise
                time.sleep(.1)

    def prompt(self, session, name):
        self.act(session, "prompt", name, text="paired-" + name)

    def state_of(self, session, name):
        item, = [i for i in self.page(session)["items"] if i["prompt"] == name]
        assert item["text"] == "paired-" + name
        return item["state"]

    def calls(self, session):
        root = self.root if session == GOOGLE else self.codex.root
        return (root/"provider-calls").read_text().splitlines()

    def delivered(self, session, name):
        self.wait_for(lambda: self.state_of(session, name)["tag"] == "delivered", 25)
        assert self.state_of(session, name)["reply"] == "answer paired-" + name
        assert self.calls(session).count("paired-" + name) == 1

    def workers(self):
        pids = []
        for root in (self.root, self.codex.root):
            pid = (root/"worker-pids").read_text().splitlines()[-1]
            assert (Path("/proc")/pid/"exe").samefile("/etc/release-worker")
            pids.append(pid)
        assert len(set(pids)) == 2
        return pids

    def fresh_floor(self):
        self.wait_for(lambda: self.pending is not None)
        peer, channel, raw = self.pending
        assert peer is self.ws
        self.pending = None
        channel.send(raw)
        assert self.controls == ([] if getattr(self, "enrolled", False) else ["begin_native_login", "submit_login_code"])

    def restart(self, hold=False):
        pids = self.workers()
        prior = self.ws
        self.ready.clear()
        self.killed.set()
        os.killpg(self.driver.pid, signal.SIGKILL)
        assert self.driver.wait(timeout=5) == -signal.SIGKILL
        if hold:
            subprocess.run(["/etc/prepare", "--ignored", "--exact", "websocket::guest_hold"],
                           cwd=self.codex.root, check=True)
        self.start()
        self.connect()
        self.wait_for(lambda: self.ws is not prior and self.pending is not None)
        self.fresh_floor()
        assert self.workers() == pids
        assert self.account_call("status")["login_confirmed"]

    def check_hold(self, reason, name):
        self.wait_for(lambda: self.account_call("status")["holds"])
        hold, = self.account_call("status")["holds"]
        note("Google hold", hold["reason"])
        assert hold["reason"] == reason and not self.account_call("status", False)["holds"]
        before = self.calls(GOOGLE)
        writes = self.writes.copy()
        self.prompt(GOOGLE, name)
        self.prompt(CODEX, name)
        self.delivered(CODEX, name)
        note("Google waiting", self.state_of(GOOGLE, name))
        assert self.state_of(GOOGLE, name)["tag"] in ("waiting", "held")
        assert self.calls(GOOGLE) == before and self.writes == writes
        self.account_call("release", id=hold["id"], reason=reason)
        if reason == "unlisted_signal":
            assert not self.account_call("status")["holds"]
            self.end(GOOGLE, "retire")
            # Exercise a later person action separately from immediate Resume.
            self.pump(4)
            note("Before delayed Resume", self.page(GOOGLE)["summary"], self.state_of(GOOGLE, name))
            self.act(GOOGLE, "resume", "continue")
            self.wait_for(lambda: "session/load" in self.calls(GOOGLE))
            self.prompt(GOOGLE, "fresh")
            self.delivered(GOOGLE, "fresh")
            assert self.state_of(GOOGLE, "refusal")["tag"] == "ended"
            assert self.state_of(GOOGLE, name) == {"tag": "kept", "reason": "worker-exited"}
            assert "paired-" + name not in self.calls(GOOGLE)
            note("Google kept the unsent text, fresh turn delivered once")
            return
        self.delivered(GOOGLE, name)
        note("Codex progressed during", reason, "Google delivered once after release")

    def end(self, session, operation):
        self.ending = session
        self.end_id = None
        self.confirmed = self.hibernated = False
        google, codex = self.workers()
        pid = google if session == GOOGLE else codex
        target = self.page(session)["summary"]["worker"]
        self.act(session, "end_worker", operation, attempt_id=target["attempt_id"])
        self.wait_for(lambda: self.confirmed and not (Path("/proc")/pid).exists(), 35)
        self.wait_for(lambda: self.page(session)["summary"]["worker"]["state"] == "ended")
        note("After End", self.page(session)["summary"])
        note("Confirmed drain" if self.drain_epoch else "Confirmed hibernation", session)

    def story(self):
        self.login_and_hold()
        self.release_side()
        self.act(GOOGLE, "create", "live", provider=self.provider, first="paired-live")
        self.prompt(CODEX, "live")
        for session in (GOOGLE, CODEX):
            self.wait_for(lambda: self.state_of(session, "live")["tag"] == "running")
            assert self.calls(session).count("paired-live") == 1
        note("Both turns running")
        (self.codex.root/"paired-live").touch()
        self.delivered(CODEX, "live")
        self.restart()
        assert self.state_of(GOOGLE, "live")["tag"] == "running"
        self.delivered(CODEX, "live")
        note("Service kill recovered both workers")
        old = self.workers()
        self.end(CODEX, "end")
        self.act(CODEX, "resume", "resume")
        self.wait_for(lambda: "session/load" in self.calls(CODEX), 30)
        self.prompt(CODEX, "back")
        self.delivered(CODEX, "back")
        new = self.workers()
        assert new[0] == old[0] and new[1] != old[1]
        assert self.state_of(GOOGLE, "live")["tag"] == "running"
        (self.root/"paired-live").touch()
        self.delivered(GOOGLE, "live")
        note("Codex End and Resume while Google remained running")
        if sys.argv[6] == "paired-holds":
            self.restart(hold=True)
            self.check_hold("guest pause", "manual")
            self.prompt(GOOGLE, "refusal")
            self.wait_for(lambda: self.calls(GOOGLE).count("paired-refusal") == 1)
            self.check_hold("unlisted_signal", "after")
            assert self.calls(GOOGLE).count("paired-refusal") == 1
            return
        self.prompt(CODEX, "reboot")
        self.wait_for(lambda: self.state_of(CODEX, "reboot")["tag"] == "running")
        self.workers()
        assert self.calls(CODEX).count("paired-reboot") == 1
        (BASE/"cut").write_text(json.dumps([BOOT.read_text(), self.calls(GOOGLE), self.calls(CODEX)]))
        note("Ready for power cut")
        time.sleep(120)
        raise AssertionError("no power cut")

    def reopen(self):
        boot, google, codex = json.loads((BASE/"cut").read_text())
        assert boot != BOOT.read_text()
        self.enrolled = True
        self.local = True
        self.machine = self.error = self.pending = None
        self.ready = threading.Event()
        self.ids, self.nonces = set(), set()
        self.side, self.controls = [], []
        self.codex = Installed(BASE/"codex", None, False)
        self.path = self.codex.root/"ledger/ledger.sqlite"
        self.machine_options = ("--machine-floor", "/etc/guest-floor")
        with contextlib.ExitStack() as self.stack:
            self.start()
            self.connect()
            self.fresh_floor()
            self.pump(3)
            self.delivered(GOOGLE, "live")
            self.delivered(CODEX, "back")
            state = self.state_of(CODEX, "reboot")
            note("Interrupted turn after reboot", state, self.page(CODEX)["summary"])
            assert state["tag"] in ("unknown", "held", "ended")
            assert self.calls(CODEX) == codex and self.calls(GOOGLE) == google
            assert not self.writes and not self.side and not self.controls
            note("Reboot preserved history without replay")
        (BASE/"recovered").touch()


guest_only()
os.umask(0o077)
trial = Pair(BASE/"antigravity", None, False)
if (BASE/"cut").exists():
    trial.reopen()
else:
    (BASE/"workspace").mkdir()
    trial.content = package(Path(sys.argv[5]), BASE/"google-package", "antigravity")
    trial.run()
    assert sys.argv[6] == "paired-holds"
    (BASE/"holds").touch()

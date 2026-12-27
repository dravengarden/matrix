"""The real worker reports the ACP refusal. Only the person lifts the hold."""
import json
import sys
from pathlib import Path

from cuts import calls
from guest import Refused


def suspension(installed, base, source):
    class Hold(installed):
        ending = None
        drained = False
        released = False

        def send(self, raw):
            cmd = json.loads(raw).get("frame", {}).get("command", {})
            if cmd.get("command") == "drain_crashed_worker":
                assert self.ending is None
                assert cmd["worker_epoch"] == self.snapshot["worker_epoch"]
                assert cmd["acknowledged_uncertain_sequence"] == 0
                self.epoch = cmd["worker_epoch"]
                print("drain requested",file=sys.stderr)
                self.ending = cmd["command_id"]
                self.ws.send(raw)
                return
            if cmd.get("command") == "ensure_session" and self.writes:
                assert self.released and self.drained and not self.pid.exists()
                assert cmd["session"]["agent_session_id"] == "guest-thread-codex"
            super().send(raw)

        def observe(self, frame):
            super().observe(frame)
            if frame.get("type") == "crashed_worker_drained":
                assert self.ending and frame["worker_epoch"] == self.epoch
                assert frame["session_id"] == "n-test" and not self.drained
                self.drained = True
                print("drain confirmed",file=sys.stderr)

        def admin(self, tag="status", **args):
            return self.request("/v1/account", json.dumps(dict(tag=tag, **args)))["holds"]

        def story(self):
            (self.root/"suspend").touch()
            (self.root/"thread-story").touch()
            self.order = ["start", "first", "start", "second"]
            self.call("create","one",first="one",provider="codex")
            self.until(lambda: "turn_started" in self.events())
            self.pid = Path("/proc")/(self.root/"worker-pids").read_text().strip()
            assert (self.pid/"exe").samefile("/etc/release-worker")
            (self.root/"queued").touch()
            self.until(lambda: "turn_ended" in self.events())
            self.wait_for(self.admin)
            holds = self.admin()
            assert sorted(h["reason"] for h in holds) == ["end_account_workers", "unlisted_signal"]
            assert all(h["releasable"] for h in holds)
            print("person holds", [h["reason"] for h in holds], file=sys.stderr)
            try:
                self.wait_for(lambda: self.drained and not self.pid.exists(), 35)
            except AssertionError:
                self.input("inspect")
                live = (self.pid/"exe").exists() and (self.pid/"exe").samefile("/etc/release-worker")
                summary = self.state["sessions"][0]
                print("suspension failure", dict(worker_process_live=live, drained=self.drained,
                      end_requested=self.ending is not None, worker_shown=bool(summary.get("worker")),
                      issue_shown=bool(summary.get("issue")), calls=calls(self.root)), file=sys.stderr)
                raise
            self.call("prompt","two",text="two")
            self.pump(1)
            assert [i["text"] for i in self.state["items"]] == ["one","two"]
            pending = self.state["items"][1]["state"]
            self.diagnostic("suspended")
            print("suspended prompt",pending,"writes",self.writes,"ACP",calls(self.root),
                  "holds",[h["reason"] for h in self.admin()],file=sys.stderr)
            assert len(self.writes) == 2 and "second" not in calls(self.root)
            assert pending["tag"] in ("waiting","held"), pending
            while holds:
                hold = holds[0]
                try:
                    self.admin("release", id=hold["id"], reason="wrong")
                except Refused:
                    pass
                else:
                    raise AssertionError("wrong hold reason accepted")
                assert self.admin() == holds and len(self.writes) == 2
                self.released = len(holds) == 1
                remaining = self.admin("release", id=hold["id"], reason=hold["reason"])
                assert remaining == holds[1:]
                holds = remaining
                if holds:
                    self.pump(1)
                    assert len(self.writes) == 2
            self.pump(1)
            if len(self.writes) == 2:
                self.call("resume", "resume")
            self.until(lambda: self.answers() == ["answer first","answer second"])
            self.until(lambda: self.state["items"][1]["state"]["tag"] == "delivered")
            assert [w.split()[0] for w in self.writes] == self.order
            actual = calls(self.root)
            self.diagnostic("released")
            assert actual[:4] == ["initialize","initialize","session/new","first"]
            assert actual[4:-4] in ([], ["cancel-after-finish"])
            assert actual[-4:] == ["initialize","initialize","session/load","second"]
            print("released", actual, file=sys.stderr)

    trial = Hold(base/"codex",None,False)
    trial.provider, trial.account, trial.content = "codex", "11111111-1111-4111-8111-111111111111", source
    trial.run()

"""Person-driven commands against the installed worker in the offline VM."""
import json
from pathlib import Path
import sys


def exercise(installed, base, source, ask, provider="codex"):
    class Conversation(installed):
        ending = None
        exited = False
        confirmed = False
        resuming = False

        def worker(self):
            page = self.request("/v1/commands", json.dumps(dict(tag="history", session="n-test")))
            return page["summary"].get("worker") or {}

        def story(self):
            (self.root/"thread-story").touch()
            if sys.argv[3] == "codex-number":
                (self.root/"numeric-id").touch()
            if not ask:
                (self.root/"no-question").touch()
            self.order = ["start", "first"] + (["approve"] if ask else []) + ["stop", "second"]
            if provider == "antigravity":
                self.login_and_hold()
            self.call("create", "one", first="one", provider=self.provider)
            self.until(lambda: "turn_started" in self.events())
            (self.root/"queued").touch()
            if ask:
                self.until(lambda: self.state["items"][0]["state"].get("approval"))
                question = self.state["items"][0]["state"]["approval"]
                self.call("approve", "approval", request=question["request"],
                          epoch=question["epoch"], sequence=question["sequence"], option="yes")
                self.until(lambda: "permission_resolved" in self.events())
            self.until(lambda: self.answers() == ["answer first"])
            if provider == "antigravity":
                # BR 3 only pauses prompts already queued when Stop arrives.
                self.call("prompt", "two", text="two")
            self.call("stop", "cancel", prompt="one")
            self.until(lambda: self.state["items"][0]["state"]["tag"] == "delivered")
            if provider != "antigravity":
                self.call("prompt", "two", text="two")
            self.until(lambda: len(self.state["items"]) == 2 and
                       self.state["items"][1]["state"]["tag"] == "waiting")
            assert "second" not in (self.root/"provider-calls").read_text().splitlines()
            self.call("resume", "release-queue")
            self.until(lambda: len(self.state["items"]) == 2 and
                       self.state["items"][1]["state"]["tag"] == "delivered")
            self.verify_calls()
            self.history()
            self.old = self.snapshot["worker_epoch"]
            self.pid = Path("/proc")/(self.root/"worker-pids").read_text().strip()
            target = self.worker()
            assert target["state"] == "available", target
            self.call("end_worker", "end", attempt_id=target["attempt_id"])
            self.wait_for(lambda: self.confirmed and not self.pid.exists(), 35)
            self.wait_for(lambda: self.worker().get("state") == "ended")
            self.order.append("start")
            self.input("inspect")
            before = len(self.state["events"])
            self.resuming = True
            if provider == "antigravity":
                self.replace()
            self.call("resume", "resume")
            if provider == "antigravity":
                self.release_proof()
            self.until(lambda: any(e.get("state") == "running" and e["event"] == "status"
                                   for e in self.state["events"][before:])
                       and self.snapshot["worker_epoch"] != self.old
                       and len((self.root/"worker-pids").read_text().splitlines()) == 2
                       and self.snapshot["state"] == "running")
            self.pump(1)
            self.history()
            old, new = (self.root/"worker-pids").read_text().splitlines()
            assert old != new and (Path("/proc")/new/"exe").samefile("/etc/release-worker")
            calls = (self.root/"provider-calls").read_text().splitlines()
            print("ACP after Resume", calls, file=sys.stderr)
            suffix = [*self.initial, "session/load"]
            assert calls[-len(suffix):] == suffix, calls
            self.check_acp(calls[:-len(suffix)])
            assert self.snapshot["agent_session_id"] == "guest-thread-" + self.provider

            if provider == "antigravity":
                self.drift()

        def check_acp(self, calls):
            if self.resuming:
                # Shutting down an idle worker can itself cancel the ACP session.
                assert calls in (self.before_end, self.before_end + ["cancel-after-finish"]), calls
                return
            expected = [*self.initial, "session/new", *self.order[1:]]
            # The Stop handler and its prompt waiter may both notify ACP.
            # Require one active cancellation and at most one late notification.
            late = expected.copy()
            late.insert(late.index("stop")+1, "cancel-after-finish")
            assert calls in (expected, late), calls
            self.before_end = calls

        def history(self):
            assert [s.split()[0] for s in self.writes] == self.order
            assert [i["text"] for i in self.state["items"]] == ["one", "two"]
            assert [i["state"]["reply"] for i in self.state["items"]] == ["answer first", "answer second"]
            assert self.answers() == ["answer first", "answer second"]
            events = self.state["events"]
            assert [e["command_id"] for e in events if e["event"] == "turn_started"] == [
                w.split()[1] for w in self.writes if w.split()[0] in ("first", "second")]
            reasons = [e["stop_reason"] for e in events if e["event"] == "turn_ended"]
            print("turn endings", reasons, file=sys.stderr)
            assert reasons == ["Cancelled", "EndTurn"], reasons
            for kind in ("permission_request", "permission_resolved"):
                assert self.events().count(kind) == int(ask)

        def send(self, body):
            if provider == "antigravity" and self.side_command(body):
                return
            cmd = json.loads(body).get("frame", {}).get("command", {})
            if cmd.get("command") == "hibernate_session":
                assert self.ending is None and cmd["expected_worker_epoch"] == self.old
                assert cmd["session_id"] == "n-test"
                self.ending = cmd["command_id"]
                self.ws.send(body)
                return
            if cmd.get("command") == "ensure_session" and self.writes:
                assert self.resuming and self.confirmed and not self.pid.exists()
                assert cmd["session"]["agent_session_id"] == "guest-thread-" + self.provider
            super().send(body)

        def observe(self, frame):
            super().observe(frame)
            if frame.get("type") == "worker_event":
                if provider == "antigravity" and frame["session_id"] == "n-side":
                    return
                assert frame["session_id"] == "n-test"
                with (self.root/"worker-events.jsonl").open("a") as recording:
                    print(json.dumps(dict(type="runtime", frame=frame), separators=(",", ":")), file=recording)
            if self.ending and frame.get("type") == "snapshot":
                w = frame["worker"]
                if w["worker_epoch"] == self.old and w["state"] == "exited":
                    assert w["exit_detail"] == "hibernated"
                    self.exited = True
            if self.ending and frame.get("type") == "command_ack" and frame["command_id"] == self.ending:
                assert self.exited and frame["accepted"] and frame["session_id"] == "n-test"
                self.confirmed = True

    trial = Conversation(base/provider, None, False)
    trial.account = "11111111-1111-4111-8111-111111111111"
    trial.provider = provider
    trial.content = source
    trial.run()

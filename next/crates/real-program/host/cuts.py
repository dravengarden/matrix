"""One fresh Machine state per kill. The actual ACP peer records every call."""
import json
import os
from pathlib import Path
import signal
import sys
import time
import traceback


def calls(root):
    path = root/"provider-calls"
    return path.read_text().splitlines() if path.exists() else []


def compare(actual, order):
    expected = ["initialize", "initialize", "session/new", *order[1:]] if order else []
    assert actual == expected or (order[-1:] == ["stop"]
                                  and actual == expected + ["cancel-after-finish"]), (actual, expected)


def exercise(installed, base, source, suite):
    class Sweep(installed):
        reanswered = False

        def send(self, raw):
            cmd = json.loads(raw).get("frame", {}).get("command", {})
            if self.cut == "approve" and cmd.get("command") == "permission":
                identity = (self.snapshot["worker_epoch"], cmd["request_id"], cmd["option_id"])
                if self.reanswered:
                    assert self.first_choice == identity
                    assert cmd["command_id"] != self.writes[2].split()[1]
                else:
                    self.first_choice = identity
            super().send(raw)

        def approve(self):
            super().approve()
            if not (self.restarted and self.cut == "approve"):
                return
            # Replaying the original HTTP operation must never send it again.
            self.pump(1)
            assert len(self.writes) == 3
            if "approve" in calls(self.root):
                return
            self.until(lambda: self.state["items"][0]["state"].get("approval"))
            q = self.state["items"][0]["state"]["approval"]
            assert "may not have arrived" in q["question"], q
            for field in ("request", "epoch", "sequence"):
                assert q[field] == self.approval[field]
            assert self.snapshot["worker_epoch"] == self.first_choice[0]
            assert self.first_choice[1] in self.snapshot["pending_permissions"]
            compare(calls(self.root), ["start", "first"])
            assert len(self.writes) == 3
            self.order.insert(3, "approve")
            self.reanswered = True
            print("person answers reopened question", q, self.writes, file=sys.stderr)
            self.call("approve", "second-choice", request=q["request"],
                      epoch=q["epoch"], sequence=q["sequence"], option="yes")

        def story(self):
            # A cut after the socket write can leave the worker with no
            # second prompt. Only accept that exact, visible uncertainty.
            if self.restarted and self.cut == "second":
                self.pump(2)
                if "second" not in calls(self.root):
                    self.unknown_second()
                    self.verify_calls()
                    self.unknown_second()
                    print("held unknown second after write", file=sys.stderr)
                    return
            super().story()

        def unknown_second(self):
            assert [w.split()[0] for w in self.writes] == ["start","first","approve","second"]
            first, second = self.state["items"]
            assert first["text"] == "one" and first["state"]["tag"] == "delivered"
            assert first["state"]["reply"] == "answer first"
            assert second["prompt"] == second["text"] == "two"
            assert second["state"]["tag"] == "unknown"
            assert second["state"]["attempt_id"] == self.writes[-1].split()[1]
            assert [a[0] for a in self.state["attempts"]][1:] == [w.split()[1] for w in self.writes[1:]]
            assert self.answers() == ["answer first"]
            assert self.events().count("turn_started") == self.events().count("turn_ended") == 1
            compare(calls(self.root), ["start","first","approve"])

        def verify_calls(self):
            names = [w.split()[0] for w in self.writes]
            assert names == self.order[:len(names)]
            self.pump(.4)
            assert [w.split()[0] for w in self.writes] == names
            if names:
                super().verify_calls()
            else:
                assert not (self.root/"worker-pids").exists()
                compare(calls(self.root), names)

        def check_acp(self, actual):
            if self.restarted and self.cut == "second" and "second" not in actual:
                self.unknown_second()
                return
            names = [w.split()[0] for w in self.writes]
            if self.reanswered:
                assert names[2:4] == ["approve", "approve"]
                assert actual.count("approve") == 1, actual
                # Both host attempts stay in check_history. The ACP peer
                # must see only the explicit replacement for the lost one.
                del names[2]
            compare(actual, names)

    # Deliberate duplicate in a copy of the actual provider call list.
    def control(trial):
        actual = calls(trial.root)
        i = actual.index("approve")
        try:
            compare(actual[:i] + ["approve"] + actual[i:], trial.order)
        except AssertionError:
            return
        raise AssertionError("duplicate approval passed")

    trial_class = Sweep
    if suite == "codex-resend":
        from resend import control as resend_control
        trial_class = resend_control(Sweep)

    def run(cut):
        root = base/"codex"
        trial = trial_class(root, cut, suite == "codex-stop")
        trial.provider = "codex"
        trial.content = source
        trial.account = "11111111-1111-4111-8111-111111111111"
        try:
            trial.run()
            assert not (root/"overlap").exists()
            if not cut:
                control(trial)
            return trial
        finally:
            # The Machine runs each worker in a separate systemd unit.
            # Retire it before reusing the guest's single session name.
            pids = root/"worker-pids"
            if pids.exists():
                for pid in pids.read_text().splitlines():
                    proc = Path("/proc")/pid
                    if proc.exists():
                        assert (proc/"exe").samefile("/etc/release-worker")
                        os.kill(int(pid), signal.SIGKILL)
                        deadline = time.monotonic()+5
                        while proc.exists():
                            assert time.monotonic() < deadline
                            time.sleep(.02)
            root.rename(base/str(cut))

    if suite == "codex-hold":
        from hold import suspension
        suspension(installed, base, source)
        return
    if suite == "codex-resend":
        run("second")
        return
    normal = run(None)
    cuts = normal.order + list(range(1,normal.finished_commits+1))
    failures = []
    for cut in cuts:
        print("testing",suite,cut,file=sys.stderr,flush=True)
        try:
            run(cut)
        except Exception:
            print("failed cut",suite,cut,calls(base/str(cut)),file=sys.stderr,flush=True)
            if not Path("/run/search-cuts").exists():
                raise
            traceback.print_exc()
            failures.append(cut)
    assert not failures, (suite, len(cuts), failures)
    print(suite,len(cuts),"cuts passed",file=sys.stderr)

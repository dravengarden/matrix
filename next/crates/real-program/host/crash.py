"""Offline Machine crash probes. Only the guest controls its own fixture worker."""
import json
import os
from pathlib import Path
import signal
import socket
import select
import sys
import time
import traceback

from cuts import calls
from guest import Refused, thread


def exercise(installed, base, source, suite):
    selected = suite.removeprefix("codex-")
    if selected in ("local-gap", "uncertain", "end"):
        suite = "codex-crash" if selected == "end" else "codex-recovery"
    class Probe(installed):
        drain = None
        drained = False
        crashed = False
        crashed_epoch = None

        def record(self, frame):
            os.write(2, f"FRAME {self.case} {json.dumps(frame, separators=(',', ':'))}\n".encode())

        def observe(self, frame):
            super().observe(frame)
            kind = frame.get("type")
            if kind == "welcome":
                for worker in frame["workers"]:
                    if worker["session_id"] == "n-test":
                        print("INVENTORY",self.case,json.dumps(worker,separators=(",",":")),file=sys.stderr)
            if kind == "worker_event" and frame["event"].get("state") == "crashed":
                self.crashed = True
            if kind == "snapshot" and frame["worker"]["state"] == "crashed":
                self.crashed = True
                epoch = frame["worker"]["worker_epoch"]
                if not epoch.startswith("broker-"):
                    self.crashed_epoch = epoch
            if kind == "crashed_worker_drained":
                assert self.drain and self.epoch == frame["worker_epoch"]
                self.drained = True
            if kind in ("snapshot","command_ack","crashed_worker_drained","worker_event"):
                self.record(frame)

        def send(self, raw):
            frame = json.loads(raw).get("frame",{})
            if frame.get("type") == "core_command":
                cmd = frame["command"]
                if cmd["command"] in ("drain_crashed_worker","cancel_turn","hibernate_session"):
                    self.record(frame)
                    if cmd["command"] == "drain_crashed_worker":
                        assert self.drain is None and cmd["worker_epoch"] == self.epoch
                        self.drain = cmd
                    self.ws.send(raw)
                    return
            super().send(raw)

        def summary(self):
            return self.request("/v1/commands", json.dumps(dict(tag="history",session="n-test")))["summary"]

        def stalled(self):
            return "crashed, still running" in (self.summary().get("issue") or {}).get("reason","")

        def end(self):
            self.call("end_worker","end",attempt_id=self.writes[1].split()[1])
            self.wait_for(lambda: self.drained and not self.pid.exists(),35)
            self.wait_for(lambda: not self.stalled())
            assert self.drain["acknowledged_uncertain_sequence"] == 0

        def local_gap(self):
            # The two endpoints speak the normal Unix stream protocol. Drop
            # one connection only, without reading or synthesizing frames.
            proxy = self.stack.enter_context(socket.socket(socket.AF_UNIX))
            proxy.bind(str(self.root/"peer.sock"))
            proxy.listen()
            def relay():
                try:
                    for initial in (True, False):
                        peer,_ = proxy.accept()
                        with peer, socket.socket(socket.AF_UNIX) as broker:
                            broker.connect(str(self.root/"broker"))
                            while not initial or not (self.root/"drop").exists():
                                for src in select.select([peer,broker],[],[],.02)[0]:
                                    data = src.recv(65536)
                                    if not data:
                                        return
                                    (broker if src == peer else peer).sendall(data)
                        time.sleep(.5)
                except OSError as error:
                    self.error = error
            thread(relay)

        def capture(self):
            if self.case != "uncertain":
                (self.root/"no-question").touch()
            if self.case in ("idle","local-gap"):
                (self.root/"idle").touch()
            if self.case == "local-gap":
                (self.root/"local-gap").touch()
                self.local_gap()
            if self.case == "uncertain":
                (self.root/"crash").touch()
                (self.root/"uncertain").touch()
            self.call("create","one",first="one",provider="codex")
            if self.case == "uncertain":
                self.until(lambda: "turn_started" in self.events())
                self.pump(.6)
                (self.root/"queued").touch()
            self.until(lambda: self.answers() == ["answer first"])
            self.epoch = self.snapshot["worker_epoch"]
            self.pid = Path("/proc")/(self.root/"worker-pids").read_text().strip()
            assert (self.pid/"exe").samefile("/etc/release-worker")
            prior = self.ws
            if self.case != "busy":
                self.until(lambda: "turn_ended" in self.events())
            if self.case == "local-gap":
                (self.root/"drop").touch()
                self.wait_for(lambda: self.crashed and self.snapshot["state"] == "running")
                assert (self.pid/"exe").samefile("/etc/release-worker")
            elif self.case == "uncertain":
                self.until(lambda: self.crashed and any(e.get("update",{}).get("sessionUpdate")
                    == "cowboy_uncertain_effect" for e in self.state["events"]))
            else:
                assert ("turn_ended" in self.events()) == (self.case == "idle")
                os.kill(int(self.pid.name),signal.SIGKILL)
                self.wait_for(lambda: self.crashed and not self.pid.exists())
            self.pump(.5)
            assert prior is self.ws
            if self.case in ("idle","busy","local-gap"):
                # The Machine may follow its real crash snapshot with a
                # broker placeholder while looking for an event to replay.
                assert self.crashed_epoch == self.epoch
            if self.case == "local-gap":
                assert self.snapshot["worker_epoch"] == self.epoch
            if suite == "codex-recovery":
                return self.recovery(prior)
            if self.case != "local-gap":
                try:
                    self.call("end_worker","end",attempt_id=self.writes[1].split()[1])
                except Refused as e:
                    print("End refused",self.case,e,file=sys.stderr)
                self.pump(2)
            assert self.ws is prior and len(self.writes) == 2
            if self.case == "uncertain":
                prior.close()
                self.wait_for(lambda: self.ws is not prior)
                self.connect()
                self.wait_for(lambda: self.snapshot and self.snapshot.get("uncertain_effect"))
                assert self.snapshot["worker_epoch"] == self.epoch
            print("PROBE",self.case,"drain",bool(self.drain),"alive",self.pid.exists(),
                  "stalled",self.stalled(),calls(self.root),file=sys.stderr)

        def story(self):
            self.order = ["start","first"]
            if suite in ("codex-frames","codex-recovery"):
                return self.capture()
            for marker in ("thread-story","crash"):
                (self.root/marker).touch()
            self.call("create","one",first="one",provider="codex")
            self.until(lambda: "turn_started" in self.events())
            self.epoch = self.snapshot["worker_epoch"]
            self.pid = Path("/proc")/(self.root/"worker-pids").read_text().strip()
            assert (self.pid/"exe").samefile("/etc/release-worker")
            prior = self.ws
            if self.case == "reconnect":
                prior.close()
            (self.root/"queued").touch()
            if self.case == "reconnect":
                self.wait_for(lambda: self.ws is not prior)
                self.connect()
            self.until(lambda: self.crashed and self.stalled())
            assert (self.pid/"exe").samefile("/etc/release-worker")
            if self.case == "resume":
                try:
                    self.call("resume","attempt")
                except Refused as reason:
                    assert str(reason) in ("not accepted: session is not stopped", "not accepted: worker not resolved"), reason
                    assert self.stalled()
                    print("Resume refused",reason,file=sys.stderr)
                else:
                    raise AssertionError("Resume accepted while attached")
                self.call("prompt","two",text="two")
                self.pump(1)
                assert [i["text"] for i in self.state["items"]] == ["one","two"]
                assert self.state["items"][1]["state"]["tag"] in ("waiting","held")
                assert not self.drain and self.pid.exists()
            else:
                self.end()
            self.check()
            assert len(self.writes) == 2 and not (self.root/"overlap").exists()
            actual = calls(self.root)
            expected = ["initialize","initialize","session/new","first"]
            if self.case == "end":
                self.input("inspect")
                self.diagnostic("end")
            print("crash ACP",self.case,actual,file=sys.stderr)
            # An idle ACP shutdown can issue a final cancellation after
            # the failed turn has already returned. Never allow active Stop.
            assert actual == expected or (self.drained and actual == expected + ["cancel-after-finish"]), actual
            print("PROBE",self.case,"ok","drained",self.drained,"alive",self.pid.exists(),file=sys.stderr)

    if suite == "codex-recovery":
        from recovery import checked
        Probe = checked(Probe)

    failures = []
    cases = ("end","resume","reconnect") if suite == "codex-crash" else ("idle","busy","local-gap","uncertain")
    if selected in cases:
        cases = (selected,)
    for case in cases:
        trial = Probe(base/"codex",None,False)
        trial.provider, trial.account, trial.content = "codex","11111111-1111-4111-8111-111111111111",source
        trial.case = case
        try:
            trial.run()
        except Exception:
            if suite == "codex-recovery":
                raise
            traceback.print_exc()
            failures.append(case)
        finally:
            log = trial.root/"worker-pids"
            for pid in log.read_text().splitlines() if log.exists() else []:
                proc = Path("/proc")/pid
                if proc.exists():
                    assert (proc/"exe").samefile("/etc/release-worker")
                    os.kill(int(pid),signal.SIGKILL)
                    deadline = time.monotonic()+5
                    while proc.exists():
                        assert time.monotonic()<deadline
                        time.sleep(.02)
            trial.root.rename(base/case)
    assert not failures, failures

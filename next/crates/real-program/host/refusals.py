"""Exact pre-spawn refusal evidence for the named offline Codex account."""
import json
import sys
import traceback

MISSING = "session Provider auth replica is missing"
UNBOUND = "session subscription cannot change through worker adoption"
EXIT = "worker n-test exited before readiness with exit status: 1"


def exercise(installed, base, release):
    class Probe(installed):
        def native_profile(self):
            if self.case == "missing":
                return
            super().native_profile()
            native = self.root/"state/provider-auth/accounts"/self.account/"providers/codex/native/generations/1"
            path = native/"profile.json"
            profile = json.loads(path.read_bytes())
            if self.case == "revoked":
                profile["revoked"] = True
            elif self.case == "logout":
                profile["logout"] = dict(request="logout-1", succeeded=None)
            elif self.case == "exit":
                # Real worker checks the declared file before ACP negotiation.
                (native/"home/.codex/auth.json").unlink()
            path.write_text(json.dumps(profile))

        def send(self, body):
            packet = json.loads(body)
            cmd = packet.get("frame", {}).get("command", {})
            if cmd.get("command") == "ensure_session":
                assert not self.writes
                self.line = self.ws
                if self.case in ("unbound", "no-login-generation"):
                    # Machine-only negative input, never a service-produced launch.
                    assert cmd["session"]["provider_auth_generation"] == 1
                    assert cmd["session"]["provider_generation_digest"] == self.digest
                    if self.case == "unbound":
                        cmd["session"]["provider_generation_digest"] = ""
                    else:
                        del cmd["session"]["provider_auth_generation"]
                    self.writes.append("start")
                    self.ws.send(json.dumps(packet))
                    return
            super().send(body)

        def observe(self, frame):
            if frame.get("type") == "command_ack" and frame.get("accepted") is False:
                assert self.line is self.ws
                assert frame["session_id"] == "n-test" and frame["command_id"] == "ensure:n-test"
                self.acks.append(frame["reason"])

        def story(self):
            self.acks = []
            self.call("create", "one", first="one", provider=self.provider)
            self.wait_for(lambda: self.acks, 30)
            self.pump(1)
            expected = {"unbound": UNBOUND, "no-login-generation": UNBOUND, "exit": EXIT}.get(self.case, MISSING)
            print("ack check", self.case, self.acks == [expected],
                  "snapshot", bool(self.snapshot), file=sys.stderr)
            assert self.acks == [expected], self.case
            if expected == UNBOUND:
                assert self.snapshot is None
            else:
                assert self.snapshot["worker_epoch"] == "broker-n-test"
                assert self.snapshot["state"] == "crashed" and self.snapshot["exit_detail"] == expected
            assert self.writes == ["start"] and len(self.state["attempts"]) == 1
            assert [i["text"] for i in self.state["items"]] == ["one"]
            assert not (self.root/"provider-calls").exists()
            assert (self.root/"worker-pids").exists() == (self.case == "exit")
            start = self.state["sessions"][0]["start"]
            if self.case == "exit":
                assert start["tag"] == "unknown"
            print("Machine ack", self.case, repr(expected), "view", start["tag"],
                  "reason shown", expected in json.dumps(start), file=sys.stderr)

    failed = []
    for case in ("missing", "revoked", "logout", "unbound", "no-login-generation", "exit"):
        trial = Probe(base/("codex" if case == "exit" else case), None, False)
        trial.case = case
        trial.provider = "codex"
        trial.content = release
        trial.account = "11111111-1111-4111-8111-111111111111"
        try:
            trial.run()
        except Exception as error:
            failed.append(case)
            print("failed probe", case, type(error).__name__, traceback.extract_tb(error.__traceback__)[-1].lineno,
                  file=sys.stderr)
    assert not failed, failed

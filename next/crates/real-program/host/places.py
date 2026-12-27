"""Observe real worker hibernation, admission waits and native thread reuse."""
import json
from pathlib import Path
import re
import sys
import time

from cuts import calls


def cases(projects, suite):
    class Places(projects):
        epoch = None
        closed = None
        early = False
        timer_ms = 1800

        def setup(self):
            super().setup()
            self.sleep_requests = []
            self.inflight = []
            cfg = self.root/"config"
            data = json.loads(cfg.read_text())
            policy = data["account"]["policy"]
            policy["limits"]["sessions_at_once"] = 1
            if suite == "codex-timer":
                data["idle_hibernate_ms"] = self.timer_ms
            if suite == "codex-pacing":
                policy["first_start_ms"] = 5000
                policy["start_gap_ms"] = 5000
            cfg.write_text(json.dumps(data))
            (self.root/suite).touch()

        def observe(self, frame):
            super().observe(frame)
            if frame.get("type") == "snapshot":
                worker = frame["worker"]
                if worker["state"] == "running":
                    self.epoch = worker["worker_epoch"]
                elif worker.get("exit_detail") == "hibernated" and worker["state"] == "exited":
                    self.closed = worker["worker_epoch"]
                    print("confirmed hibernation", self.closed, file=sys.stderr)

        def send(self, raw):
            cmd = json.loads(raw).get("frame", {}).get("command", {})
            kind = cmd.get("command")
            if kind == "ensure_session":
                launch = cmd["session"]
                sid = launch["session_id"]
                if sid == "n-b":
                    self.early = self.closed is None
                    pid, = (self.root/"worker-pids").read_text().splitlines()
                    print("second Ensure, proof", self.closed, "previous PID present",
                          (Path("/proc")/pid).exists(), file=sys.stderr)
                summary = self.api(sid, "history")["summary"]
                print("in flight", sid, summary, file=sys.stderr)
                assert summary["start"]["tag"] == "starting", summary
                self.inflight.append(sid)
                if suite == "codex-start-loss":
                    assert self.inflight == ["n-a"]
                    self.lost = summary["start"]["attempt_id"]
                    self.ws.close()
                    return
                if self.starts and sid == "n-a":
                    assert self.closed and self.closed == self.sleep_requests[0][0]
                    assert launch["agent_session_id"] == "guest-thread-n-a", launch
            if kind == "hibernate_session":
                assert cmd["session_id"] == "n-a" and self.epoch
                self.sleep_requests.append((self.epoch, time.monotonic()))
                print("hibernate", self.sleep_requests, file=sys.stderr)
            super().send(raw)

        def delivered(self, sid, count=1):
            def done():
                self.state = self.api(sid, "history")
                items = self.state["items"]
                return len(items) == count and all(i["state"]["tag"] == "delivered" for i in items)
            self.wait_for(done, 35)
            print("delivered", self.state, calls(self.root), file=sys.stderr)
            return self.state["items"][-1]["state"]

        def waiting(self, sid, pattern):
            def waiting():
                self.state = self.api(sid, "history")
                start = self.state["summary"]["start"]
                if getattr(self, "last_wait", None) != start.get("tag"):
                    self.last_wait = start.get("tag")
                    print("observed wait", sid, start, file=sys.stderr)
                return start["tag"] == "waiting" and re.fullmatch(pattern, start["reason"])
            self.wait_for(waiting, 12)
            print("wait text", self.state["summary"]["start"], file=sys.stderr)

        def timer(self):
            self.create("n-a")
            self.wait_for(lambda: "n-a" in calls(self.root), 30)
            self.wait_for(lambda: self.epoch is not None)
            first = self.epoch
            released = time.monotonic()
            (self.root/"finish").touch()
            self.wait_for(lambda: self.closed == first, 25)
            elapsed = self.sleep_requests[0][1] - released
            print("delay after releasing provider", elapsed, file=sys.stderr)
            assert elapsed >= self.timer_ms/1000
            self.wait_for(lambda: (self.api("n-a","history")["summary"].get("worker") or {}).get("state") == "ended")
            assert self.api("n-a", "prompt", operation="again", text="more")["tag"] == "accepted"
            assert self.delivered("n-a", 2)["reply"] == "answer more"
            assert self.epoch != first and self.starts == self.prompts == ["n-a","n-a"]
            actual = calls(self.root)
            assert actual.count("session/new") == actual.count("session/load") == 1
            assert actual.count("n-a") == actual.count("more") == actual.count("restored-n-a") == 1

        def pressure(self):
            self.create("n-a")
            self.wait_for(lambda: "n-a" in calls(self.root), 30)
            self.create("n-b")
            self.waiting("n-b", r"Waiting for a free start place\. Occupied by n-a")
            assert self.starts == ["n-a"] and not self.sleep_requests
            (self.root/"finish").touch()
            self.delivered("n-a")
            assert self.delivered("n-b")["reply"] == "answer n-b"
            self.wait_for(lambda: self.closed == self.sleep_requests[0][0])
            assert self.starts == self.prompts == ["n-a","n-b"]
            assert calls(self.root).count("n-a") == calls(self.root).count("n-b") == 1
            print("pressure delivered", self.starts, self.prompts, calls(self.root), file=sys.stderr)
            assert not self.early, "second Ensure before hibernation proof"

        def messages(self):
            self.create("n-a")
            result = self.delivered("n-a")
            assert result["reply"] == "hello!\n\nnext", result
            for offset in (0,7):
                reply = self.api("n-a", "reply", reference=result["reference"], offset=offset)
                assert reply["text"] == result["reply"][offset:], reply
                print("reply", offset, reply, file=sys.stderr)
            assert self.starts == self.prompts == ["n-a"] and calls(self.root).count("n-a") == 1

        def pacing(self):
            self.create("n-a")
            # Preparing the native login receipt already opened this account.
            self.waiting("n-a", r"Waiting for start pacing after restart\. Next check in [1-9][0-9]* ms\.")
            assert not self.starts and not calls(self.root)
            self.ready.clear()
            self.driver.kill()
            self.driver.wait(timeout=8)
            self.ws.close()
            self.start()
            self.connect()
            self.waiting("n-a", r"Waiting for start pacing after restart\. Next check in [1-9][0-9]* ms\.")
            self.end("n-a")
            self.create("n-b")
            self.waiting("n-b", r"Waiting for start pacing\. Next check in [1-9][0-9]* ms\.")
            self.delivered("n-b")
            assert self.starts == self.prompts == ["n-a","n-b"]
            assert calls(self.root).count("n-a") == calls(self.root).count("n-b") == 1

        def start_loss(self):
            self.create("n-a")
            self.wait_for(lambda: self.welcomes >= 2, 30)
            self.receive(1)
            self.state = self.api("n-a", "history")
            print("after line loss", self.state, self.inflight, file=sys.stderr)
            start = self.state["summary"]["start"]
            assert start["tag"] == "unknown" and start["attempt_id"] == self.lost
            assert self.state["items"][0]["text"] == "n-a"
            assert not self.starts and not self.prompts and not calls(self.root)
            assert self.inflight == ["n-a"]

        def story(self):
            getattr(self, suite.removeprefix("codex-").replace("-", "_"))()
            self.check()
            if suite != "codex-start-loss":
                assert self.starts == self.inflight
            assert not (self.root/"overlap").exists()
            print(suite, self.starts, self.prompts, self.sleep_requests, calls(self.root), file=sys.stderr)

    return Places

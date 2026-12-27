"""One isolated, two-provider Machine. No changes to the service or wire."""
import contextlib
import hashlib
import json
import os
from pathlib import Path
import shutil
import signal
import sqlite3
import sys

from guest import Host
from projects import SOURCE, TREES, repository

CASE = Path("/etc/case").read_text()
OTHER = "22222222-2222-4222-8222-222222222222"
PRIMARY = "11111111-1111-4111-8111-111111111111"


def exercise(installed, base):
    class Trial(installed):
        machine_options = ("--machine-floor", "/etc/guest-floor", "--worktree-root", str(TREES))
        welcomes = 0
        outcome = None

        def setup(self):
            os.environ["GUEST_OTHER"] = sys.argv[5]
            super().setup()
            for name in ("identity_ed25519", "identity_ed25519.pub"):
                shutil.copy(Path("/run/fixture-identity")/name, self.root/"state"/name)
            second = installed(self.root, None, False)
            second.provider, second.account, second.content = "antigravity", OTHER, Path(sys.argv[5])
            second.release = json.loads((second.content/"plugin-release.json").read_bytes())
            second.native_profile()
            package = self.root/"state/plugins"/second.provider
            generation = Path("generations")/second.digest.removeprefix("sha256:")
            (package/generation).mkdir(parents=True)
            (package/generation/"content").symlink_to(second.content)
            (package/"active").symlink_to(generation)
            SOURCE.mkdir(parents=True)
            TREES.mkdir()
            repository()
            cfg = self.root/"config"
            data = json.loads(cfg.read_text())
            floor = Path("/etc/guest-floor").resolve()
            data.update(projects=[dict(name="demo", machine="fixture", source_path=str(SOURCE))],
                        agent_calls=dict(mode="tasks", limits=dict(open=1, hourly=1)),
                        steer=True, floors=dict(fixture=dict(path=str(floor),
                            digest=hashlib.sha256(floor.read_bytes()).hexdigest())))
            if "-approval" in CASE:
                del data["agent_calls"], data["steer"]
            for a in (data["account"], data["accounts"]["other"]):
                a["cwd"] = str(SOURCE)
            cfg.write_text(json.dumps(data))

        def observe(self, frame):
            if frame.get("type") == "worker_event":
                update = frame["event"].get("update", {})
                if update.get("sessionUpdate") == "cowboy_steering_result":
                    print("worker result", update, flush=True)
                    if update["cmid"] == "steer:n-test:1":
                        self.outcome = update["outcome"]
            if frame.get("type") == "welcome":
                self.welcomes += 1

        def send(self, body):
            # The ordinary API only asks for "now". Probe the
            # unsupported case with an unadvertised checkpoint.
            packet = json.loads(body)
            cmd = packet.get("frame", {}).get("command", {})
            if isinstance(cmd, dict) and cmd.get("command"):
                self.writes.append(cmd["command"])
                if cmd["command"] == "steer" and CASE.endswith("-unsupported"):
                    assert not cmd.get("next_checkpoint")
                    cmd["next_checkpoint"] = True
                    body = json.dumps(packet)
            self.ws.send(body)
            if isinstance(cmd, dict) and cmd.get("command") == "cancel_turn":
                (self.root/"cancel-written").touch()

        def api(self, tag, **args):
            scope = "other" if self.parent == "antigravity" else "fixture"
            return self.request(f"/accounts/{scope}/v1/commands",
                                json.dumps(dict(tag=tag, session="n-test", **args)))

        def rows(self, query):
            with contextlib.closing(sqlite3.connect(self.path.as_uri()+"?mode=ro", uri=True)) as db:
                return db.execute(query).fetchall()

        def cut_now(self, what):
            before = self.welcomes
            if what == "service":
                self.ready.clear()
                self.killed.set()
                os.killpg(self.driver.pid, signal.SIGKILL)
                assert self.driver.wait(timeout=5) == -signal.SIGKILL
                self.start()
                self.ready.set()
            elif what == "machine":
                self.machine.kill()
                assert self.machine.wait(timeout=5) == -signal.SIGKILL
                for sock in ("broker", "usage"):
                    (self.root/sock).unlink(missing_ok=True)
                self.launch(restart=True)
            else:
                assert what == "line"
                self.ws.close_socket()
            self.wait_for(lambda: self.welcomes > before, 30)
            Host.connect(self)
            print("reconnected", what, flush=True)

        def story(self):
            self.wait_for(lambda: self.welcomes)
            self.parent, action = CASE.split("-", 1)
            if self.parent == "codex" and not action.startswith("calls"):
                (self.root/"real-adapter").touch()
            try:
                result = self.api("create", operation="one", provider=self.parent,
                                  first="one", project="demo")
                assert result["tag"] == "accepted", result
                if action.startswith("approval"):
                    self.approval()
                elif action.startswith("calls"):
                    self.calls(action.split("-")[1:])
                else:
                    self.steering(action)
            except Exception:
                print("writes", self.writes, "refusal", self.refusal, flush=True)
                for f in [*self.root.glob("*.log"), self.root/"native-calls"]:
                    if not f.exists():
                        continue
                    print(f.name, f.read_text()[-1200:])
                print(self.rows("SELECT session,id,attempt FROM service_ops"))
                print(self.rows("SELECT scope,number,destination,attempt_id,outcome FROM attempts"))
                if action.startswith("calls"):
                    print(self.rows("SELECT state,notice FROM agent_calls"))
                    print("raw endings", self.rows(
                        "SELECT session,json_extract(CAST(frame AS TEXT),'$.frame.event.stop_reason') "
                        "FROM transcript_events WHERE json_extract(CAST(frame AS TEXT),'$.frame.event.event')='turn_ended'"))
                print(self.api("history"))
                raise

        def approval(self):
            def items():
                return self.api("history")["items"]
            self.wait_for(lambda: items()[0]["state"].get("approval"))
            assert self.api("stop", operation="cancel", prompt="one")["tag"] == "accepted"
            if not CASE.endswith("-immediate"):
                self.wait_for(lambda: items()[0]["state"]["tag"] == "ended", 12)
            assert self.api("prompt", operation="two", text="two")["tag"] == "accepted"
            self.wait_for(lambda: (self.root/"again").exists(), 10)
            self.wait_for(lambda: items()[-1]["state"]["tag"] == "delivered")
            assert (self.root/"prompts.log").read_text().splitlines() == ["one", "cancel", "two"]
            assert self.writes.count("prompt") == 2 and self.writes.count("cancel_turn") == 1
            assert [row["text"] for row in items()] == ["one", "two"]
            print("verified", CASE, "one next prompt without Resume")

        def calls(self, cuts):
            self.wait_for(lambda: (self.root/"checked").exists() and (self.root/"child").exists(), 25)
            # Distinguish an admitted prompt from one known to have started.
            if cuts and cuts[0] == "early":
                cuts = cuts[1:]
            else:
                def ready():
                    active = self.rows(
                        "SELECT COUNT(*) FROM service_cursor s JOIN agent_calls c ON s.session=c.child "
                        "JOIN attempts a ON a.attempt_id=s.active WHERE a.outcome IS NOT NULL")
                    return active == [(1,)] and self.api("history")["items"][0]["state"]["tag"] == "delivered"
                self.wait_for(ready, 10)
            initial = self.rows("SELECT state,notice FROM agent_calls")
            print("before cuts", initial, flush=True)
            for cut in cuts:
                self.cut_now(cut)
            (self.root/"finish").touch()
            self.wait_for(lambda: self.rows("SELECT COUNT(*) FROM service_end JOIN agent_calls "
                                            "ON session=child") == [(1,)], 12)
            self.wait_for(lambda: (self.root/"noticed").exists(), 10)
            self.wait_for(lambda: len(self.api("history")["items"]) == 2)
            call, child, state, notice, text = self.rows(
                "SELECT call,child,state,notice,notice_text FROM agent_calls")[0]
            assert self.rows("SELECT COUNT(*) FROM agent_calls") == [(1,)]
            assert initial == [("open", "none")], initial
            assert (state, notice) == ("finished", "queued"), (state, notice)
            assert self.rows("SELECT COUNT(*) FROM service_ops JOIN agent_calls "
                             "ON id='command:notice:'||call AND session=caller") == [(1,)]
            expected = "codex" if self.parent == "antigravity" else "antigravity"
            assert (self.root/"child").read_text() == expected + " " + child
            assert (self.root/"prompts.log").read_text().splitlines() == ["one", "work", text]
            assert self.writes.count("prompt") == 3
            print("verified", CASE, "one child, one notice, no extra prompt", flush=True)

        def steering(self, action):
            self.wait_for(lambda: self.api("history")["summary"].get("steer"), 22)
            result = self.api("steer", operation="edit", prompt="one", text="more")
            assert result["tag"] == "accepted", result
            if action in ("stop", "stop-timeout"):
                self.wait_for(lambda: (self.root/"second").exists())
                assert self.api("stop", operation="cancel", prompt="one")["tag"] == "accepted"
            def done():
                item, = self.api("history")["items"]
                edit, = item["steers"]
                assert edit["text"] == "more"
                self.state = edit["state"]
                return self.state not in ("waiting", "sending")
            if action == "unsupported":
                self.wait_for(lambda: self.refusal == "current turn is unavailable" or self.outcome)
                if not self.outcome:
                    print("checkpoint refused before ACP", self.refusal, flush=True)
            self.wait_for(done, 10 if action == "unsupported" else 35)
            expected = "unclear" if action in ("unknown", "stop", "stop-timeout") else (
                "taken" if action == "injected" else "not_delivered")
            assert self.state == expected, self.state
            assert self.writes.count("steer") == 1
            raw = "not_delivered" if action in ("stop", "compact") else action
            if action == "stop-timeout":
                raw = "unknown"
            assert self.outcome == raw, (raw, self.outcome)
            log = (self.root/"native-calls").read_text().splitlines()
            native = log.count("turn/steer") if self.parent == "codex" else log.count("session/prompt") - 1
            assert native == int(action != "unsupported"), log
            print("verified", CASE, self.state, flush=True)

    t = Trial(base/"codex", None, False)
    t.provider, t.account, t.content = "codex", PRIMARY, Path(sys.argv[4])
    t.run()

"""Real Machine workspace admission in the offline guest."""
import json
import signal
from pathlib import Path
import sys

from cuts import calls
from guest import Refused

SOURCE = Path("/home/fixture/projects/demo")
TREES = Path("/home/fixture/trees")


def exercise(installed, base, source, suite):
    class Workspace(installed):
        service_binary = "/etc/previous-service" if suite == "codex-upgrade" else "/etc/as-service"
        machine_options = ("--worktree-root", str(TREES))

        welcomes = 0

        def observe(self, frame):
            super().observe(frame)
            if frame.get("type") == "welcome":
                self.welcomes += 1

        def machine_only(self, packet):
            if packet["type"] == "hello":
                hello = packet["hello"]
                roots = [(w["id"], w["canonical_path"]) for w in hello["workspaces"]]
                assert roots == ([] if suite in ("codex-empty", "codex-empty-hold") else [("demo", str(SOURCE))]), roots
                assert hello["workspace_revision"] == "fixture-1"
                print("Machine declared", roots, file=sys.stderr)
            return False

        def restart_machine(self):
            before = self.welcomes
            self.machine.kill()
            assert self.machine.wait(timeout=8) == -signal.SIGKILL
            for socket in ("broker", "usage"):
                (self.root/socket).unlink(missing_ok=True)
            self.launch(restart=True)
            self.wait_for(lambda: self.welcomes > before, 30)
            self.connect()

        def setup(self):
            super().setup()
            SOURCE.mkdir(parents=True)
            TREES.mkdir()
            config = self.root/"config"
            data = json.loads(config.read_text())
            data["account"]["cwd"] = str(SOURCE/"absent" if suite in ("codex-roots-refusal", "codex-upgrade") else SOURCE)
            if suite == "codex-upgrade":
                data["account"]["policy"]["limits"]["sessions_at_once"] = 1
            config.write_text(json.dumps(data))

        def story(self):
            (self.root/"no-question").touch()
            (self.root/"idle").touch()
            if suite in ("codex-roots-refusal", "codex-upgrade"):
                return roots_refusal(self, suite == "codex-upgrade")
            self.call("create", "one", first="one", provider="codex")
            if suite == "codex-empty-hold":
                self.pump(1)
                expected = f"session workspace is outside this Machine's trusted roots: {SOURCE}"
                summary, = self.state["sessions"]
                assert summary["start"] == dict(tag="held", reason=expected), summary
                hold, = self.request("/v1/account", '{"tag":"status"}')["holds"]
                assert hold["reason"] == expected and hold["releasable"] is False, hold
                assert self.state["items"][0]["text"] == "one"
                assert not self.writes and not calls(self.root) and not (self.root/"worker-pids").exists()
                print("empty roots held before Ensure", hold, file=sys.stderr)
                return
            self.wait_for(lambda: self.refusal or "first" in calls(self.root))
            self.pump(1)
            if suite == "codex-empty":
                expected = f"session workspace is outside this Machine's trusted roots: {SOURCE}"
                assert self.refusal == expected, self.refusal
                assert self.writes == ["start"] and not (self.root/"worker-pids").exists()
                assert not calls(self.root)
                assert self.state["items"][0]["text"] == "one"
                print("empty workspace list", self.refusal, self.state["sessions"], file=sys.stderr)
            else:
                assert not self.refusal, self.refusal
                self.until(lambda: self.state["items"][0]["state"]["tag"] == "delivered")
                assert self.snapshot["launch"]["cwd"] == str(SOURCE)
                assert calls(self.root) == ["initialize","initialize","session/new","first"]
                print("declared workspace delivered", SOURCE, file=sys.stderr)

    if suite == "codex-adapter":
        Workspace = adapter_probe(Workspace)
    if suite == "codex-projects":
        Workspace = joined(Workspace)
    if suite in ("codex-use", "codex-fresh"):
        from interrupted import probe
        Workspace = probe(joined(Workspace), suite.removeprefix("codex-"))
    if suite in ("codex-timer", "codex-pressure", "codex-messages", "codex-pacing", "codex-start-loss"):
        from places import cases
        Workspace = cases(joined(Workspace), suite)
    trial = Workspace(base/"codex", "prepare" if suite == "codex-projects" else None, False)
    trial.provider, trial.account, trial.content = "codex","11111111-1111-4111-8111-111111111111",source
    trial.run()


def git(*args):
    import subprocess
    return subprocess.check_output(["git", "-C", SOURCE, *args], text=True).strip()


def repository(big=False):
    git("init", "-b", "main")
    (SOURCE/"file").write_text("committed")
    git("add", "file")
    if big:
        from interrupted import populate
        populate()
    git("-c", "user.name=Guest", "-c", "user.email=fixture@example.invalid",
        "commit", "-m", "base")
    (SOURCE/"file").write_text("dirty")
    (SOURCE/"untracked").write_text("private")
    return checkout()


def checkout():
    return (git("rev-parse", "HEAD"), git("branch", "--show-current"),
            git("status", "--porcelain"), (SOURCE/"file").read_text(),
            (SOURCE/"untracked").read_text())


def tree(session, response, revision, created):
    assert response["accepted"], response
    result = response["payload"]
    dest = TREES/session
    assert result["path"] == str(dest) and dest.resolve(strict=True) == dest
    assert result["source_path"] == str(SOURCE) and result["revision"] == revision
    assert result["isolated"] and result["created"] is created
    assert (dest/".git").is_file() and not (dest/"untracked").exists()
    assert Path(git("-C", str(dest), "rev-parse", "--path-format=absolute",
                    "--git-common-dir")) == SOURCE/".git"
    assert (dest/"file").read_text() == "committed"
    return dest


def adapter_probe(workspace):
    class Adapter(workspace):
        response = None

        def machine_only(self, packet):
            super().machine_only(packet)
            event = packet.get("event", {})
            if event.get("event") == "adapter_response":
                self.response = event
                return True
            return False

        def prepare(self, sid, ident, path=SOURCE):
            self.response = None
            self.ws.send(json.dumps(dict(type="command", command=dict(
                command="adapter_request", request_id=ident, adapter="workspace",
                payload=dict(root=str(path), session_id=sid, base_session_id=None)))))
            self.wait_for(lambda: self.response, 30)
            print("workspace adapter", self.response, file=sys.stderr)
            assert self.response["request_id"] == ident
            return self.response

        def story(self):
            before = repository()
            sibling = SOURCE.with_name("outside")
            sibling.mkdir()
            refused = self.prepare("n-outside", "outside", sibling)
            assert not refused["accepted"] and "not an advertised Machine root" in refused["detail"]
            one = tree("n-a", self.prepare("n-a", "first"), before[0], True)
            (one/"draft").write_text("unsaved")
            two = tree("n-b", self.prepare("n-b", "second"), before[0], True)
            assert not (two/"draft").exists()
            self.restart_machine()
            again = tree("n-a", self.prepare("n-a", "again"), before[0], False)
            assert (again/"draft").read_text() == "unsaved" and checkout() == before
            assert not calls(self.root) and not self.writes

    return Adapter


def joined(workspace):

    class Projects(workspace):
        large_checkout = False

        def setup(self):
            super().setup()
            self.before = repository(self.large_checkout)
            (self.root/"projects").touch()
            cfg = self.root/"config"
            data = json.loads(cfg.read_text())
            data["projects"] = [dict(name="demo", machine="fixture", source_path=str(SOURCE))]
            cfg.write_text(json.dumps(data))
            self.prepared = {}
            self.requests = {}
            self.starts = []
            self.prompts = []

        def workspace_request(self, sid):
            assert sid in ("n-a", "n-b")

        def destination(self, sid):
            return TREES/sid

        def send(self, raw):
            packet = json.loads(raw)
            if packet["type"] == "command":
                cmd = packet["command"]
                if cmd.get("adapter") == "workspace":
                    payload = cmd["payload"]
                    sid = payload["session_id"]
                    assert cmd["command"] == "adapter_request"
                    self.workspace_request(sid)
                    assert payload["root"] == str(SOURCE) and payload.get("base_session_id") is None
                    self.requests[cmd["request_id"]] = sid
            cmd = packet.get("frame", {}).get("command", {})
            kind = cmd.get("command")
            if kind == "ensure_session":
                launch = cmd["session"]
                sid = launch["session_id"]
                assert self.prepared[sid] == Path(launch["cwd"]) == self.destination(sid)
                assert launch["provider_account_id"] == self.account and launch["provider"] == "codex"
                assert launch["provider_generation_digest"] == self.digest
                self.starts.append(sid)
            elif kind == "prompt":
                self.prompts.append(cmd["session_id"])
            elif kind:
                assert kind == "hibernate_session" and cmd["expected_worker_epoch"] == self.epoch
            self.ws.send(raw)

        def machine_only(self, packet):
            super().machine_only(packet)
            event = packet.get("event", {})
            if event.get("event") != "adapter_response":
                return False
            sid = self.requests.pop(event["request_id"])
            print("preparation", sid, event, file=sys.stderr)
            first = sid not in self.prepared
            dest = tree(sid, event, self.before[0], first)
            self.prepared[sid] = dest
            if sid == "n-b" and first and self.cut == "prepare":
                # The Machine completed git worktree add. Withhold its reply
                # from the service and kill only the service in this guest.
                self.identity = dest.stat().st_ino
                self.kill()
                return True
            if sid == "n-b" and self.cut == "prepare":
                assert dest.stat().st_ino == self.identity
                self.reused = True
            return False

        def observe(self, frame):
            super().observe(frame)
            if frame.get("type") == "snapshot":
                w = frame["worker"]
                if w.get("exit_detail") == "hibernated" and w["state"] == "exited":
                    self.exited = w["worker_epoch"]

        def api(self, sid, tag, **kwargs):
            data = dict(session=sid, tag=tag, **kwargs)
            return self.request("/accounts/fixture/v1/commands", json.dumps(data))

        def create(self, sid):
            result = self.api(sid, "create", operation="create-"+sid, provider="codex",
                              project="demo", first=sid)
            assert result["tag"] == "accepted" and result["operation"] == "create-"+sid, result
            print("Create receipt", sid, result, file=sys.stderr)

        def choose(self, sid, choice):
            def held():
                self.state = self.api(sid, "history")
                return self.state["summary"].get("issue") or sid in calls(self.root)

            self.wait_for(held, 35)
            self.receive(1)
            page = self.api(sid, "history")
            print("before decision", page, self.starts, self.prompts, calls(self.root),
                  "ACP file count", (self.root/"file-count").read_text()
                  if (self.root/"file-count").exists() else None, file=sys.stderr)
            assert sid not in self.starts and sid not in self.prompts and sid not in calls(self.root)
            if not self.starts:
                assert not (self.root/"worker-pids").exists() and not calls(self.root)
            item, = page["items"]
            assert item["text"] == sid and page["summary"]["start"]["tag"] == "held"
            issue = page["summary"]["issue"]
            assert "worktree existed already and may be incomplete" in issue["reason"].lower()
            ticket = issue["input_id"]
            assert ticket.startswith("worktree-")
            self.decision = choice
            request = dict(operation="decision-"+sid, input_id=choice+":"+ticket)
            reply = self.api(sid, "reevaluate", **request)
            print("decision", choice, reply, file=sys.stderr)
            assert reply["tag"] == "accepted", reply

        def end(self, sid):
            def delivered():
                self.state = self.api(sid, "history")
                if not self.state["items"]:
                    return False
                assert self.state["summary"]["project"] == "demo", self.state
                item, = self.state["items"]
                assert item["text"] == sid
                if item["state"]["tag"] != "delivered":
                    return False
                assert item["state"]["reply"] == "answer " + sid
                self.target = self.state["summary"].get("worker") or {}
                return self.target.get("state") == "available"

            self.wait_for(delivered, 35)
            assert self.snapshot["session_id"] == sid
            self.epoch = self.snapshot["worker_epoch"]
            self.create(sid)
            self.wait_for(lambda: (self.destination(sid)/"draft").is_file())
            assert self.api(sid,"end_worker",operation="end-"+sid,
                            attempt_id=self.target["attempt_id"])["tag"] == "accepted"
            self.wait_for(lambda: getattr(self,"exited",None) == self.epoch, 35)
            self.wait_for(lambda: (self.api(sid,"history")["summary"].get("worker") or {}).get("state") == "ended")
            assert (self.destination(sid)/"draft").read_text() == sid and checkout() == self.before

        def story(self):
            choices = self.request("/v1/projects")
            assert choices["projects"] == [dict(name="demo", machine="fixture")], choices
            assert dict(scope="fixture",provider="codex",machine="fixture") in choices["accounts"]
            try:
                self.api("n-unknown", "create", operation="absent", provider="codex",
                         project="absent", first="never")
            except Refused as reason:
                assert str(reason) == "not accepted: project unavailable on this Machine", reason
                print("unknown project refused", reason, file=sys.stderr)
            else:
                raise AssertionError("unknown project accepted")
            assert self.request("/accounts/fixture/v1/commands", '{"tag":"list"}')["sessions"] == []
            assert not self.requests and not self.starts and not calls(self.root)
            assert not (TREES/"n-unknown").exists()
            self.create("n-a")
            self.end("n-a")
            self.create("n-b")
            self.wait_for(lambda: False, 35)

        def recover(self):
            assert self.driver.returncode == -signal.SIGKILL
            assert self.starts == self.prompts == ["n-a"]
            print("service killed before preparation reply", self.identity, file=sys.stderr)
            self.restarted = True
            self.reused = False
            self.ws.close()
            self.start()
            self.connect()
            self.wait_for(lambda: self.reused, 35)
            self.choose("n-b", "use")
            self.end("n-b")
            assert self.starts == self.prompts == ["n-a","n-b"]
            self.restart_machine()
            assert self.api("n-a","resume",operation="back")["tag"] == "accepted"
            self.wait_for(lambda: "restored-n-a" in calls(self.root),35)
            self.wait_for(lambda: self.snapshot and self.snapshot["session_id"] == "n-a" and self.snapshot["state"] == "running")
            self.check()
            assert self.starts == ["n-a","n-b","n-a"] and self.prompts == ["n-a","n-b"]
            assert not (self.root/"overlap").exists() and not self.requests
            assert checkout() == self.before
            roots = [line[9:] for line in git("worktree","list","--porcelain").splitlines()
                     if line.startswith("worktree ")]
            assert sorted(roots) == sorted(map(str,[SOURCE,TREES/"n-a",TREES/"n-b"]))
            for sid in ("n-a","n-b"):
                assert (self.destination(sid)/"draft").read_text() == sid and calls(self.root).count(sid) == 1
            print("project recovery",roots,calls(self.root),file=sys.stderr)

    return Projects


def roots_refusal(trial, upgrade):
    # The advertised parent passes placement. Only the Machine knows
    # that this subdirectory cannot yet be canonicalized.
    path = SOURCE/"absent"
    expected = f"session workspace is outside this Machine's trusted roots: {path}"
    trial.order = ["start", "start", "first"]
    if upgrade:
        cfg = trial.root/"config"
        data = json.loads(cfg.read_text())
        assert data["account"]["policy"]["limits"]["sessions_at_once"] == 1
    trial.call("create", "one", first="one", provider="codex")
    trial.wait_for(lambda: trial.refusal)
    trial.pump(1)
    print("pre-broker refusal", trial.refusal, trial.state, file=sys.stderr)
    assert trial.welcomes == 1 and trial.refusal == expected and not trial.snapshot
    if upgrade:
        assert trial.state["sessions"][0]["start"]["tag"] == "unknown"
        trial.ready.clear()
        trial.driver.kill()
        trial.driver.wait(timeout=8)
        trial.ws.close()
        trial.service_binary = "/etc/as-service"
        trial.start()
        trial.connect()
        trial.pump(1)
        print("first start after upgrade", trial.state, trial.writes, calls(trial.root), file=sys.stderr)
    summary, = trial.state["sessions"]
    item, = trial.state["items"]
    assert summary["start"] == dict(tag="refused", reason=expected)
    assert expected in summary["issue"]["reason"]
    assert item["text"] == "one" and expected in item["state"]["reason"]
    path.mkdir()
    trial.pump(1)
    assert trial.writes == ["start"] and not (trial.root/"worker-pids").exists()
    assert not calls(trial.root)
    trial.call("resume", "fixed")
    trial.until(lambda: trial.state["items"][0]["state"]["tag"] == "delivered")
    assert trial.snapshot["launch"]["cwd"] == str(path) and trial.welcomes == 1 + upgrade
    assert [w.split()[0] for w in trial.writes] == trial.order
    assert calls(trial.root) == ["initialize","initialize","session/new","first"]
    print("corrected directory, explicit Resume", trial.writes, calls(trial.root), file=sys.stderr)

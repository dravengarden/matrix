"""A worker Machine without files serves projects on two other Machines.

Truth is what the files hold: every command leaves a mark, and a repeat would
leave another. Lines are cut in both directions and every part is killed once.
"""
import contextlib
import hashlib
import http.client
import json
import os
from pathlib import Path
import queue
import random
import socket
import subprocess
import sys
import threading
import time

sys.path.insert(0, "/etc")
sys.argv = sys.argv[:1]
from driver import (NAME, SERVICE, Line, USER, World, directory, done, install, paths, root, sha,  # noqa: E402
                    until, user, write)

FAR, NEAR = "11111111-1111-4111-8111-111111111111", "22222222-2222-4222-8222-222222222222"
content, pack = Path(paths["content"]), Path(paths["session"])
HEAD, ONE, TWO = "head", "one", "two"
PROVIDER = paths["provider"]
GOOGLE = PROVIDER == "antigravity"


def tree(path):
    """The digest of a plugin directory, as digests.py prints it."""
    digest = hashlib.sha256()
    for file in sorted(path.iterdir()):
        for data in (file.name.encode(), file.read_bytes()):
            digest.update(len(data).to_bytes(8, "big") + data)
    return digest.hexdigest()


class Wire(Line):
    """A line with a distance. Bytes keep their order."""
    delay = 0

    def pump(self, source, target):
        waiting = queue.Queue()

        def late():
            with contextlib.suppress(OSError):
                while (row := waiting.get()) is not None:
                    time.sleep(max(0, row[0] - time.monotonic()))
                    target.sendall(row[1])
            for one in (source, target):
                with contextlib.suppress(OSError):
                    one.shutdown(socket.SHUT_RDWR)

        threading.Thread(target=late, daemon=True).start()
        with contextlib.suppress(OSError):
            while data := source.recv(65536):
                waiting.put((time.monotonic() + self.delay, data))
        waiting.put(None)


class Heads(World):
    def __init__(self):
        super().__init__()
        self.lines = {name: Wire() for name in (HEAD, ONE, TWO)}
        self.enrolled = set()

    def configure(self):
        directory(root)
        for name in ("workspace", "auth", "auth/persons", "backups", "provider", "page", "manifest", *self.lines):
            directory(root / name)
        for name in ("alpha", "beta"):
            source = root / "source" / name
            user("git", "init", "-q", source)
            user("git", "-C", source, "-c", "user.name=fixture", "-c", "user.email=test@example.invalid",
                 "commit", "-qm", "initial", "--allow-empty")
        for name in ("index.html", "app.js", "app.css"):
            write(root / "page" / name, name.encode())
        self.release = release = json.loads((content / "plugin-release.json").read_text())
        self.contract = json.loads((content / "package.cowboy-provider").read_text())["manifest"]
        manifest = Path("/etc/manifest.json").read_bytes()
        write(root / "manifest/manifest.json", manifest)
        import base64
        encoded = lambda name: base64.b64encode((content / name).read_bytes()).decode()
        key = " ".join((content / "publisher.pub").read_text().split()[:2])
        files = {"manifest.json": manifest, "program.json": Path("/etc/program.json").read_bytes(),
                 "release.json": json.dumps(dict(
                     release=release, publisher_public_key=key, package_base64=encoded("package.cowboy-plugin"),
                     host_bundle_base64=encoded("plugin-hostbundle.json"))).encode()}
        grant = dict(id=PROVIDER, publisher=release["publisher"], public_key=key, rights=["start_worker", "login"])
        for name, data in files.items():
            write(root / "provider" / name, data)
            grant[name.replace(".json", "_sha256")] = "sha256:" + sha(data)
        write(root / "grant", grant)
        write(root / "client", Path("/etc/client.json").read_bytes())
        executor = "sha256:" + json.loads(Path("/etc/execution.json").read_text())["executor"]["sha256"]
        digests = tree(pack), tree(root / "manifest")
        self.config = dict(
            listen="127.0.0.1:8081", public_name=NAME, service_id=SERVICE, scope="main",
            signin=dict(issuer="https://issuer.test/oauth2/v4", client_id="AQEBAQEBAQEBAQEBAQEBAQ",
                        owner="person", account_epoch=5, key_generation=3, capability_generation=2,
                        public_origin="https://" + NAME, client_secret_file=str(root / "client"),
                        session_seconds=43200, state_dir=str(root / "auth")),
            ledger=str(root / "ledger"), witness=str(root / "witness"), page=str(root / "page"),
            backup=str(root / "backups"),
            plugins=[
                dict(directory=str(pack), digest=digests[0], replay="/etc/replay.jsonl",
                     effects=dict(start_worker="lookup", write_prompt="lookup", stop="never_repeat",
                                  answer_permission="never_repeat", notify="never_repeat")),
                dict(directory=str(root / "manifest"), digest=digests[1],
                     effects=dict(start_worker="lookup", login="never_repeat"))],
            provider_kinds={digests[1]: PROVIDER},
            machines={name: sha((name + "-token").encode()) for name in self.lines},
            projects=[dict(name="alpha", machine=ONE, source_path=str(root / "source/alpha")),
                      dict(name="beta", machine=TWO, source_path=str(root / "source/beta"))],
            trash=True, delete_permanently=True,
            heads={HEAD: dict(providers=[PROVIDER], hands={ONE: executor, TWO: executor})},
            floors={HEAD: dict(path="/etc/guest-floor", digest=sha(Path("/etc/guest-floor").read_bytes()))},
            accounts=dict(far=self.account_on(HEAD, FAR)))
        self.save()

    def account_on(self, machine, account):
        place = dict(machine=machine, exit="192.0.2.10", network="ipv4_only_v1")
        policy = json.loads(Path("/etc/policy.json").read_text())
        policy.update(places=[place], own_login_allowed=True,
                      # The service is killed more often here than any account allows.
                      brake_crashes=16, brake_window_ms=1000)
        policy["limits"].update(sessions_at_once=4, turns_at_once=4)
        return dict(
            policy=policy, plugin=json.loads(Path("/etc/account.json").read_text()) | dict(limits=policy["limits"]),
            place=place, admitted=True, provider=PROVIDER,
            provider_account_id=account, provider_version=self.release["plugin_version"],
            provider_generation_digest=self.release["artifact_digest"], generation="fixture",
            cwd=str(root / "workspace"), provider_directory=str(root / "provider"),
            provider_policy=str(root / "grant"),
            auth_contract_fingerprint=self.contract["compatibility"]["auth_contract_fingerprint"])

    def package(self, machine):
        """The approved package on a worker Machine."""
        state = root / machine / "state"
        if not state.exists():
            directory(state)
        if machine == HEAD:
            for name in ("identity_ed25519", "identity_ed25519.pub"):
                write(state / name, Path("/run/fixture-identity", name).read_bytes())
        digest = self.release["artifact_digest"]
        package = state / "plugins" / PROVIDER
        generation = "generations/" + digest.removeprefix("sha256:")
        user("mkdir", "-p", package / generation)
        user("ln", "-s", content, package / generation / "content")
        user("ln", "-s", generation, package / "active")
        return state

    def installed(self, machine, account):
        """The package and one synthetic sign-in."""
        state, digest = self.package(machine), self.release["artifact_digest"]
        native = state / "provider-auth/accounts" / account / "providers" / PROVIDER / "native"
        home = native / "generations/1"
        user("mkdir", "-p", "-m", "700", home)
        place = native if GOOGLE else home
        user("mkdir", "-m", "700", place / "home")
        for credential in self.contract["authentication"]["credential_files"]:
            user("mkdir", "-p", (place / "home" / credential["relative_path"]).parent)
            write(place / "home" / credential["relative_path"], b"{}")
        identity = dict(authority="fixture", subject=account, tenant=None)
        write(native / "identity.json", identity)
        write(home / "profile.json", dict(
            schema=1, account=account, provider=PROVIDER, generation=1, request="login-1", identity=identity,
            contract=self.contract["compatibility"]["auth_contract_fingerprint"], version=self.release["plugin_version"],
            digest=digest, method="google-subscription" if GOOGLE else "chatgpt-subscription", leader_exited=True, process_tree_exited=True,
            login_succeeded=True))
        user("chmod", "-R", "go-rwx", state / "provider-auth")

    def machine(self, name):
        state = root / name
        if not (state / "state").exists():
            directory(state / "state")
        for left in ("broker", "usage"):
            (state / left).unlink(missing_ok=True)
        args = [paths["machine"], "--no-browser", "--machine-id", name, "--service-id", SERVICE,
                "--socket", state / "broker", "--provider-usage-socket", state / "usage",
                "--state-dir", state / "state", "--spawn-mode", "systemd-user", "--desired-generation", "fixture",
                "--worker-command", paths["worker"], "--max-sessions", 4,
                "--controller-url", f"http://127.0.0.1:{self.lines[name].port}"]
        if name == HEAD:
            args += ["--workspace", f"fixture={root}/workspace", "--machine-floor", "/etc/guest-floor"]
        else:
            # Files for the head and workers of its own, in one program.
            source = str(root / "source" / ("alpha" if name == ONE else "beta"))
            args += ["--workspace", f"root-{sha(source.encode())[:24]}={source}", "--execution-config", "/etc/execution.json"]
            args += ["--workspace", f"fixture={root}/workspace"]
        if name not in self.enrolled:
            args += ["--enrollment-token", name + "-token"]
        self.machines[name] = self.spawn("machine-" + name, [*USER, *args])
        if name not in self.enrolled:
            self.connected(name)
            self.enrolled.add(name)

    def explain(self):
        for name in ("service", *("machine-" + n for n in self.lines)):
            log = root / (name + ".log")
            if log.exists():
                print("---", name, "\n", log.read_text()[-5000:])
        with contextlib.suppress(Exception):
            print(json.dumps(self.request("/v1/commands", dict(tag="list")))[:6000])
        print(*(str(p) for p in root.rglob("proof*")), self.units())

    # What one person does.
    def signed_in(self, scope, account):
        """Take over the synthetic sign-in of the Machine and lift the first hold."""
        ask = lambda **body: self.request(f"/v1/account/{scope}", body)
        user(install / "bin/service", "account", root / "service.json", "--scope", scope, "open", 1, "guest")
        until(lambda: self.ask(f"/v1/account/{scope}", dict(tag="adopt", account_id=account, generation=1, request_id="login-1"))[0] == 200,
              15, lambda: (ask(tag="status"), ask(tag="login_status")))
        until(lambda: ask(tag="login_status")["login_confirmed"], 20, lambda: ask(tag="login_status"))
        for hold in ask(tag="status")["holds"]:
            ask(tag="release", id=hold["id"], reason=hold["reason"])
        assert not ask(tag="status")["holds"], ask(tag="status")

    def begin(self, session, project, text, scope="far"):
        body = self.command("create", session, provider=PROVIDER, project=project, first=text)
        status, data = self.ask(f"/accounts/{scope}/v1/commands", body)
        assert status == 200 and json.loads(data)["tag"] == "accepted", (status, data)

    def answer(self, session, prompt, seconds=60):
        """The state of a prompt and what it was answered."""
        def over():
            row, = [r for r in self.items(session) if r["text"] == prompt] or [None]
            return row and row["state"]["tag"] in ("delivered", "ended", "unknown", "failed") and row
        return until(over, seconds, lambda: (self.view(session), self.items(session)[-2:]))

    def heard(self, session, text, seconds=60):
        until(lambda: text in self.raw(session), seconds, lambda: self.raw(session)[-1500:])

    def raw(self, session):
        return json.dumps(self.page(session))

    def turns(self):
        return (root / "turns").read_text().splitlines()


def marks(machine, name):
    """Every copy of a file below one Machine."""
    return [p.read_text() for p in (root / machine).rglob(name)]


def places(w):
    offer = w.request("/v1/projects")
    row, = [a for a in offer["accounts"] if a["scope"] == "far"]
    assert row["machine"] == HEAD and row["hands"] == [ONE, TWO], row
    w.begin("n-alpha", "alpha", "append proof-a")
    w.begin("n-beta", "beta", "append proof-b")
    for session, name in (("n-alpha", "proof-a"), ("n-beta", "proof-b")):
        w.heard(session, name + "=x")
    assert marks(ONE, "proof-a") == ["x"] and marks(TWO, "proof-b") == ["x"]
    assert not marks(HEAD, "proof-*") and not marks(ONE, "proof-b") and not marks(TWO, "proof-a")
    assert not list((root / "source").rglob("proof-*")), "the source of a project changed"
    done("one head, two Machines with files: each command ran once, in the worktree of its own project")
    # No sign-in of the provider on the side of the files.
    for machine in (ONE, TWO):
        assert not list((root / machine).rglob("auth.json")) and not list((root / machine).rglob("provider-auth/accounts/*"))
    done("no credential of the account on a Machine with files")


def cut(w, what, name, action):
    """A command runs while a part goes away. It may be unknown, never repeated."""
    session, machine = "n-alpha", ONE
    w.do("prompt", session, text="slow " + name)
    until(lambda: marks(machine, name) == ["begin\n"], 30, lambda: (w.raw(session)[-3000:], marks(machine, name)))
    action()
    until(lambda: marks(machine, name) == ["begin\nend\n"], 40, lambda: marks(machine, name))
    w.connected()
    row = w.answer(session, "slow " + name, 120)
    time.sleep(3)
    assert marks(machine, name) == ["begin\nend\n"], ("repeated", marks(machine, name))
    assert w.turns().count("slow " + name) == 1, w.turns()
    print("PASS", what, "| command ran once | prompt", row["state"]["tag"], "| issue", w.issue(session).get("state"),
          w.issue(session).get("reason"), "| said", "exit 0" in w.raw(session), flush=True)


def still_works(w, session, name, machine):
    w.do("prompt", session, text="append " + name)
    w.heard(session, name + "=x")
    assert marks(machine, name) == ["x"]


def held(w):
    """One Machine with files is gone. Its session says so, the other works."""
    w.kill_machine(ONE)
    until(lambda: "offline" in (w.issue("n-alpha").get("reason") or "").lower(), 60, lambda: w.view("n-alpha"))
    print("held:", w.issue("n-alpha"), flush=True)
    still_works(w, "n-beta", "proof-alone", TWO)
    w.machine(ONE)
    w.connected()
    until(lambda: not w.issue("n-alpha"), 60, lambda: w.view("n-alpha"))
    still_works(w, "n-alpha", "proof-again", ONE)
    done("without its Machine a session is held and says why, others go on, and it goes on afterwards")


def stop(w):
    prompt = w.do("prompt", "n-beta", text="slow stopped")
    until(lambda: marks(TWO, "stopped") == ["begin\n"], 30, "no command to stop")
    w.do("stop", "n-beta", prompt=prompt)
    w.answer("n-beta", "slow stopped", 30)
    time.sleep(9)
    assert marks(TWO, "stopped") == ["begin\n"], ("the command went on", marks(TWO, "stopped"))
    still_works(w, "n-beta", "after-stop", TWO)
    done("Stop ends the command on the Machine with the files")


def lost(w):
    """The process that keeps the workspace dies with a command inside, as in a
    power cut. What it did stays unknown until a person looks."""
    prompt = w.do("prompt", "n-alpha", text="slow lost")
    until(lambda: marks(ONE, "lost") == ["begin\n"], 30, lambda: (w.raw("n-alpha")[-2000:]))
    rows = user("systemctl", "--user", "list-units", "--plain", "--no-legend", "cowboy-execution-*").splitlines()
    for unit in [row.split()[0] for row in rows if str(root / ONE) in
                 user("systemctl", "--user", "show", "-p", "ExecStart", "-p", "Description", row.split()[0])] or [
                     row.split()[0] for row in rows]:
        user("systemctl", "--user", "kill", "-s", "KILL", unit)
    until(lambda: w.issue("n-alpha").get("state") == "held", 90, lambda: w.raw("n-alpha")[-2000:])
    print("held:", w.issue("n-alpha"), flush=True)
    time.sleep(10)
    assert marks(ONE, "lost") == ["begin\n"], ("repeated", marks(ONE, "lost"))
    assert w.turns().count("slow lost") == 1
    done("a lost command is held as unknown and never repeated")
    for _ in range(8):
        issue = until(lambda: w.issue("n-alpha") or dict(none=1), 5, "")
        if "none" in issue:
            break
        print("issue:", issue, flush=True)
        if issue["input_id"].startswith("recover:"):
            if prompt:
                # Refused where the program already ended its turn itself.
                w.ask("/v1/commands", w.command("stop", "n-alpha", prompt=prompt))
                prompt = None
            leave(w, "n-alpha")
            w.do("reevaluate", "n-alpha", input_id=issue["input_id"])
        else:
            w.ask("/v1/commands", w.command("dismiss", "n-alpha", input_id=issue["input_id"]))
        time.sleep(4)
    w.ask("/v1/commands", w.command("resume", "n-alpha"))
    # The worker of Google also keeps the lost command in a record of its own.
    until(lambda: (w.page("n-alpha")["summary"].get("worker") or {}).get("state") == "available", 60, lambda: w.raw("n-alpha")[-1500:])
    time.sleep(5)
    if (w.issue("n-alpha").get("input_id") or "").startswith("uncertain:"):
        print("issue:", w.issue("n-alpha"), flush=True)
        leave(w, "n-alpha")
        w.ask("/v1/commands", w.command("resume", "n-alpha"))
    still_works(w, "n-alpha", "after-loss", ONE)
    assert marks(ONE, "lost") == ["begin\n"] and marks(ONE, "proof-a") == ["x"]
    done("after a person looked, the session goes on in the same worktree")


def leave(w, session):
    """End the worker. A command whose end nobody saw becomes uncertain a few
    seconds after the turn. The person then decides once more, as in the page."""
    worker = lambda: w.page(session)["summary"].get("worker") or {}
    state = lambda: worker().get("state", "ended")
    for _ in range(6):
        if state() != "ended":
            w.ask("/v1/commands", w.command("end_worker", session, attempt_id=worker()["attempt_id"]))
        end = time.monotonic() + 15
        while state() != "ended" and time.monotonic() < end:
            time.sleep(.2)
        if state() == "ended":
            return
        print("still ending:", worker(), w.issue(session), flush=True)
    raise AssertionError((w.view(session), w.raw(session)[-3000:]))


def slept(w):
    """A new worker on the head finds the same worktree and conversation."""
    leave(w, "n-beta")
    w.restart()
    w.do("resume", "n-beta")
    still_works(w, "n-beta", "after-sleep", TWO)
    assert marks(TWO, "proof-b") == ["x"]
    done("a resumed session works in its old worktree")


def unheard(w):
    """Stop is on its way to the head and never arrives. Then the head is gone."""
    prompt = w.do("prompt", "n-beta", text="slow unheard")
    until(lambda: marks(TWO, "unheard") == ["begin\n"], 30, lambda: w.raw("n-beta")[-2000:])
    w.lines[HEAD].delay = 60
    w.do("stop", "n-beta", prompt=prompt)
    time.sleep(1)
    w.kill_machine(HEAD)
    w.lines[HEAD].delay = 0
    w.lines[HEAD].cut()
    until(lambda: "were stopped" in (w.issue("n-beta").get("reason") or ""), 7, lambda: (marks(TWO, "unheard"), w.view("n-beta")))
    time.sleep(9)
    assert marks(TWO, "unheard") == ["begin\n"], ("the command went on", marks(TWO, "unheard"))
    w.machine(HEAD)
    w.connected()
    w.answer("n-beta", "slow unheard", 60)
    settle(w, "n-beta")
    still_works(w, "n-beta", "after-unheard", TWO)
    done("Stop ends the command although the worker Machine went away while it was sent")


def away(w):
    """The head is gone. What it asked for still obeys a person."""
    prompt = w.do("prompt", "n-beta", text="slow away")
    until(lambda: marks(TWO, "away") == ["begin\n"], 30, lambda: w.raw("n-beta")[-2000:])
    w.kill_machine(HEAD)
    time.sleep(1)
    w.do("stop", "n-beta", prompt=prompt)
    until(lambda: "were stopped" in (w.issue("n-beta").get("reason") or ""), 7, lambda: w.view("n-beta"))
    w.do("prompt", "n-alpha", text="append proof-waited")
    time.sleep(9)
    assert marks(TWO, "away") == ["begin\n"], ("the command went on", marks(TWO, "away"))
    print("waiting without the head:", [r["state"] for r in w.items("n-alpha")][-1], w.issue("n-alpha"), flush=True)
    w.machine(HEAD)
    w.connected()
    w.heard("n-alpha", "proof-waited=x", 90)
    w.answer("n-beta", "slow away", 60)
    settle(w, "n-beta")
    still_works(w, "n-beta", "after-away", TWO)
    assert marks(TWO, "away") == ["begin\n"] and marks(ONE, "proof-waited") == ["x"]
    done("Stop ends the command on the Machine with the files while the worker Machine is away")


def alive(name):
    return subprocess.run(["pgrep", "-f", f"echo t >>{name}"], capture_output=True).returncode == 0


def ticking(w, session, name):
    """A new session whose command does not end by itself."""
    w.begin(session, "beta", "tick " + name)
    until(lambda: marks(TWO, name), 60, lambda: w.raw(session)[-2000:])
    row, = w.items(session)
    return row["prompt"]


def wanted(w, how, session, prompt):
    """A person presses Stop or End until it is accepted. The answer may not
    let them think that the command has ended."""
    def press():
        if how == "stop":
            return w.ask("/v1/commands", w.command("stop", session, prompt=prompt), reads="stopping")
        worker = w.page(session)["summary"].get("worker") or {}
        return w.ask("/v1/commands", w.command("end_worker", session, attempt_id=worker.get("attempt_id", "a" * 64)), reads="stopping")
    answers = []
    until(lambda: answers.append(press()) or answers[-1][0] == 200, 30, lambda: (answers[-1], w.view(session)))
    return json.loads(answers[-1][1]).get("stopping")


def gone(w, session, name, seconds):
    """Until the command is gone the page says that it may run."""
    begin = time.monotonic()
    while alive(name):
        said = w.issue(session).get("reason") or ""
        assert "has not confirmed" in said or not alive(name), ("the page is silent", said)
        assert time.monotonic() < begin + seconds, ("the command goes on", marks(TWO, name), w.view(session))
        time.sleep(.2)
    took = round(time.monotonic() - begin, 1)
    until(lambda: "has not confirmed" not in (w.issue(session).get("reason") or ""), 15, lambda: w.view(session))
    assert marks(TWO, name)[0].count("b") == 1, ("started twice", marks(TWO, name))
    return took


def cuts(w, count):
    """Something breaks near a Stop or an End. The accepted wish still arrives."""
    random.seed(11)
    parts = ("hands program", "hands line", "both lines", "head line", "service")
    for turn in range(2 * count):
        how, part = ("stop", "end")[turn % 2], parts[turn // 2 % len(parts)]
        session, name = f"n-cut-{turn}", f"cut-{turn}"
        prompt = ticking(w, session, name)
        time.sleep(random.choice([0, .5, 1, 3, 7]))
        if part == "hands program":
            w.kill_machine(TWO)
        elif part == "service":
            w.restart(hard=True)
        else:
            for line in dict([("hands line", [TWO]), ("both lines", [HEAD, TWO]), ("head line", [HEAD])])[part]:
                w.lines[line].cut()
        time.sleep(random.choice([0, .05, .3, 2, 6]))
        running = alive(name)
        answer = wanted(w, how, session, prompt)
        # An answer without the word is right only if the end is confirmed.
        assert answer and "has not confirmed" in answer or not alive(name), answer
        if part == "hands program":
            time.sleep(random.choice([0, 2, 8, 20]))
            assert alive(name) and "has not confirmed" in w.issue(session)["reason"], w.view(session)
            w.machine(TWO)
        w.connected()
        print("CUT", turn, how, part, "| ran before", running, "| gone", gone(w, session, name, 20), "s after all was back",
              "| issue", w.issue(session).get("reason"), flush=True)
        settle(w, session)
        leave(w, session)
    done(f"{count} times Stop and {count} times End near a cut: each accepted one ended the command on the Machine with the files")


def headless(w):
    """The head is gone and the service began anew. It still ends the command."""
    for turn, (how, hands) in enumerate([("stop", True), ("end", True), ("stop", False), ("end", False)]):
        session, name = f"n-less-{turn}", f"less-{turn}"
        prompt = ticking(w, session, name)
        w.kill_machine(HEAD)
        if not hands:
            w.kill_machine(TWO)
        time.sleep(1)
        w.restart(hard=True)
        if hands:
            w.connected(ONE, TWO)
        answer = wanted(w, how, session, prompt)
        assert answer and "has not confirmed" in answer, answer
        if not hands:
            time.sleep(3)
            assert alive(name) and "has not confirmed" in w.issue(session)["reason"], w.view(session)
            w.machine(TWO)
            w.connected(ONE, TWO)
        print("WITHOUT THE HEAD", how, "| files there", hands, "| gone", gone(w, session, name, 20), "s |", w.issue(session), flush=True)
        w.machine(HEAD)
        w.connected()
        w.answer(session, "tick " + name, 60)
        settle(w, session)
        leave(w, session)
    done("without the head and after a restart of the service Stop and End reach the command")


def unworked(w):
    """Only the worker on the head dies. Its command obeys End, also after a restart."""
    for turn, again in enumerate([False, True]):
        session, name = f"n-dead-{turn}", f"dead-{turn}"
        prompt = ticking(w, session, name)
        assert subprocess.run(["pkill", "-KILL", "-f", "session-id " + session]).returncode == 0
        if again:
            w.restart(hard=True)
            w.connected()
        until(lambda: w.issue(session), 30, lambda: w.view(session))
        assert alive(name)
        wanted(w, "end", session, prompt)
        print("WITHOUT THE WORKER | restarted", again, "| gone", gone(w, session, name, 20), "s |", w.issue(session), flush=True)
        # Its end is proven by nobody. A person frees the place.
        press = lambda: w.ask("/v1/commands", w.command("end_anyway", session, end_id=w.issue(session).get("input_id", "none")))
        answers = []
        until(lambda: answers.append(press()) or answers[-1][0] == 200, 120, lambda: (answers[-1], w.view(session)))
        until(lambda: (w.page(session)["summary"].get("worker") or {}).get("state", "ended") == "ended", 15, lambda: w.view(session))
    done("without its worker End reaches the command")


def settle(w, session):
    """A person looks at each command whose end nobody knows."""
    for _ in range(4):
        time.sleep(3)
        issue = w.issue(session)
        if not issue:
            return
        print("issue:", issue, flush=True)
        if issue["input_id"].startswith("uncertain:"):
            leave(w, session)
            w.ask("/v1/commands", w.command("resume", session))
        else:
            w.ask("/v1/commands", w.command("dismiss", session, input_id=issue["input_id"]))


def removed(w):
    """A project that is taken out holds its own sessions, and no other ones."""
    w.stop()
    kept = json.loads(json.dumps(w.config))
    w.config["projects"] = [p for p in w.config["projects"] if p["name"] != "alpha"]
    w.save()
    w.start()
    w.connected()
    still_works(w, "n-beta", "proof-without-alpha", TWO)
    print("held:", w.issue("n-alpha"), flush=True)
    assert w.issue("n-alpha")["state"] == "held"
    w.stop()
    w.config = kept
    w.save()
    w.start()
    w.connected()
    until(lambda: not w.issue("n-alpha"), 60, lambda: w.view("n-alpha"))
    still_works(w, "n-alpha", "proof-alpha-back", ONE)
    done("a removed project holds only its own sessions, and they go on once it is back")


def keepers():
    return user("systemctl", "--user", "list-units", "--plain", "--no-legend", "cowboy-execution-*").split("\n")


def erased(w):
    """Deleted for good: nothing of it goes on at the files."""
    before = len(keepers())
    w.begin("n-gone", "beta", "append proof-gone")
    w.heard("n-gone", "proof-gone=x")
    assert len(keepers()) == before + 1
    leave(w, "n-gone")
    w.request("/v1/commands", w.command("trash", "n-gone"))
    for turn in range(10):
        # Only a page that says it reads them gets the numbers of a deletion.
        line = http.client.HTTPConnection("127.0.0.1", 8081, timeout=15)
        line.request("POST", "/v1/commands", json.dumps(dict(tag="list")), {
            "Host": NAME, "Content-Type": "application/json", "Origin": "https://" + NAME,
            "Cookie": "__Host-session=synthetic", "matrix-reads": "trash_kept"})
        row, = [r for r in json.loads(line.getresponse().read())["sessions"] if r["session"] == "n-gone"]
        assert "trash_kept" not in row, row
        answer = w.request("/v1/trash", dict(tag="erase", operation=f"erase-{turn}", sessions=[
            dict(session="n-gone", version=row["trash_version"], content=row["trash_content"])]))
        print("erase", turn, answer, flush=True)
        # The end of its worker may still be written down. A person looks again.
        if answer["done"] or "changed since" not in answer["kept"][0]["reason"]:
            break
        time.sleep(1)
    assert answer["done"], answer
    assert len(keepers()) == before, keepers()
    assert w.view("n-gone") is None
    still_works(w, "n-beta", "after-erase", TWO)
    done("a session deleted for good leaves no process on the Machine with the files")


def back(w):
    """The release before this one never runs such a session somewhere else."""
    prompt = ticking(w, "n-open", "open")
    w.kill_machine(TWO)
    wanted(w, "stop", "n-open", prompt)
    w.stop()
    settings = json.loads(json.dumps(w.config))
    for head in w.config.pop("heads"):
        for scope in [s for s, a in w.config["accounts"].items() if a["place"]["machine"] == head]:
            w.config["accounts"].pop(scope)
    w.save()
    w.start(Path(paths["previous"]) / "bin/service")
    w.machine(TWO)
    w.connected()
    assert "proof-a=x" in w.raw("n-alpha")
    status, data = w.ask("/v1/commands", w.command("prompt", "n-alpha", text="append proof-old"))
    print("previous release:", status, data[:300], flush=True)
    time.sleep(8)
    assert not any(marks(machine, "proof-old") for machine in w.lines), "ran somewhere else"
    if not GOOGLE:
        still_works(w, "n-near", "proof-previous", TWO)
    w.stop()
    w.config = settings
    w.save()
    assert alive("open"), "the previous release ends nothing"
    w.start()
    w.connected()
    print("forward again: gone", gone(w, "n-open", "open", 20), "s", flush=True)
    settle(w, "n-open")
    leave(w, "n-open")
    w.ask("/v1/commands", w.command("resume", "n-beta"))
    still_works(w, "n-beta", "proof-forward", TWO)
    done("the previous release opens the ledger, keeps such sessions readable and runs nothing for them")


def both(w):
    """The same Machine serves files for the head and runs workers of its own."""
    w.stop()
    w.kill_machine(TWO)
    w.installed(TWO, NEAR)
    w.config["accounts"]["near"] = w.account_on(TWO, NEAR)
    w.save()
    w.start()
    w.machine(TWO)
    w.connected()
    w.signed_in("near", NEAR)
    w.begin("n-near", "beta", "append proof-near", scope="near")
    w.heard("n-near", "proof-near=x")
    still_works(w, "n-beta", "proof-far", TWO)
    assert marks(TWO, "proof-near") == ["x"]
    done("one Machine ran its own worker and the commands of the head side by side")


def measure(w):
    for ms in (0, 30, 180):
        # A whole round trip between the service and a Machine with files. The
        # head stands beside the service.
        for name in (ONE, TWO):
            w.lines[name].delay = ms / 2000
            w.lines[name].cut()
        w.connected()
        until(lambda: not w.issue("n-alpha"), 60, lambda: w.view("n-alpha"))
        w.do("prompt", "n-alpha", text=f"bench far-{ms}.json")
        until(lambda: (root / f"far-{ms}.json").exists(), 120, lambda: w.raw("n-alpha")[-1500:])
        print("MEASURE round trip", ms, "ms:", (root / f"far-{ms}.json").read_text(), flush=True)
    for name in (ONE, TWO):
        w.lines[name].delay = 0
        w.lines[name].cut()
    time.sleep(2)
    w.connected()
    until(lambda: not w.issue("n-alpha"), 60, lambda: w.view("n-alpha"))
    if GOOGLE:
        return
    w.do("prompt", "n-near", text="bench near.json")
    until(lambda: (root / "near.json").exists(), 60, lambda: w.raw("n-near")[-1500:])
    print("MEASURE without a relay:", (root / "near.json").read_text(), flush=True)


def main():
    w = Heads()
    w.configure()
    w.installed(HEAD, FAR)
    user(install / "bin/service", "--init", root / "service.json")
    w.start()
    try:
        for name in w.lines:
            w.machine(name)
        w.connected()
        w.signed_in("far", FAR)
        places(w)
        cut(w, "line of the files cut", "cut-hands", lambda: w.lines[ONE].cut())
        still_works(w, "n-alpha", "after-hands", ONE)
        cut(w, "line of the head cut", "cut-head", lambda: w.lines[HEAD].cut())
        still_works(w, "n-alpha", "after-head", ONE)
        cut(w, "service killed", "cut-service", lambda: w.restart(hard=True))
        still_works(w, "n-alpha", "after-service", ONE)
        held(w)
        stop(w)
        slept(w)
        if not GOOGLE:
            # The network rule of this guest names one Machine, the head.
            both(w)
        away(w)
        unheard(w)
        leave(w, "n-beta")
        leave(w, "n-alpha")
        cuts(w, int(paths["cuts"]))
        headless(w)
        unworked(w)
        for session in ("n-alpha", "n-beta"):
            w.do("resume", session)
        removed(w)
        erased(w)
        measure(w)
        lost(w)
        back(w)
        print("PASS heads", flush=True)
    except BaseException:
        w.explain()
        raise


if __name__ == "__main__":
    main()

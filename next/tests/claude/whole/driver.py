"""The whole way of one moved account, from the frozen first service to daily
use, cuts, refusals and the way back. Root only starts and stops programs.

Truth is what the endpoint counted, never what a program says about itself.
Clocks move only between services, in a time namespace of this VM.
"""
import base64
import contextlib
import hashlib
import http.client
import json
import os
from pathlib import Path
import signal
import socket
import sqlite3
import subprocess
import threading
import time

NAME = "service.invalid"
SERVICE = "svc-0123456789abcdef0123456789abcdef"
# The state of the moved Machine belongs to the service that enrolled it first.
FIRST = "svc-fedcba9876543210fedcba9876543210"
ACCOUNT = "11111111-1111-4111-8111-111111111111"
LOGIN = "login-1"
FRESH = 3700
NEW = dict(provider="claude-code", project="project")
paths = json.loads(Path("/etc/guest.json").read_text())
root = Path("/run/user/1000/story")
messages = Path("/run/user/1000/messages")
install = Path(paths["installation"])
content = Path(paths["content"])
assert __debug__ and os.getuid() == 0 and Path("/run/real-program-guest").is_file()
subprocess.run(["systemd-detect-virt", "--vm"], check=True, stdout=subprocess.DEVNULL)
assert set(os.listdir("/sys/class/net")) == {"lo", "offline"}

USER = ["setpriv", "--reuid=1000", "--regid=100", "--init-groups"]
ENV = dict(HOME="/home/fixture", USER="fixture", LOGNAME="fixture", PATH="/run/current-system/sw/bin",
           XDG_RUNTIME_DIR="/run/user/1000", DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/1000/bus")


def done(text):
    print("PASS", text, flush=True)


def user(*args, **more):
    return subprocess.run([*USER, *map(str, args)], env=ENV, text=True, check=True,
                          stdout=subprocess.PIPE, **more).stdout


def sha(data):
    return hashlib.sha256(data).hexdigest()


def write(path, data, mode=0o600):
    path = Path(path)
    path.write_bytes(data if isinstance(data, bytes) else json.dumps(data).encode())
    path.chmod(mode)
    os.chown(path, 1000, 100)


def directory(path):
    Path(path).mkdir(mode=0o700)
    os.chown(path, 1000, 100)
    return Path(path)


def until(check, seconds=30, why="condition"):
    end = time.monotonic() + seconds
    while not (found := check()):
        assert time.monotonic() < end, why() if callable(why) else why
        time.sleep(.05)
    return found


class Line:
    """Forwards the bytes of one Machine unchanged, except for the name."""

    def __init__(self):
        self.up, self.open = True, []
        self.server = socket.create_server(("127.0.0.1", 0))
        self.port = self.server.getsockname()[1]
        threading.Thread(target=self.accept, daemon=True).start()

    def accept(self):
        while True:
            peer, _ = self.server.accept()
            threading.Thread(target=self.serve, args=(peer,), daemon=True).start()

    def serve(self, peer):
        host = None
        with contextlib.suppress(OSError):
            if not self.up:
                return peer.close()
            head = b""
            while b"\r\n\r\n" not in head:
                part = peer.recv(65536)
                if not part:
                    return
                head += part
            lines = head.split(b"\r\n")
            lines = [b"Host: " + NAME.encode() if x.lower().startswith(b"host:") else x for x in lines]
            host = socket.create_connection(("127.0.0.1", 8081))
            host.sendall(b"\r\n".join(lines))
            self.open += [peer, host]
            back = threading.Thread(target=self.pump, args=(host, peer), daemon=True)
            back.start()
            self.pump(peer, host)
        for one in (peer, host):
            if one:
                one.close()

    def pump(self, source, target):
        with contextlib.suppress(OSError):
            while data := source.recv(65536):
                target.sendall(data)
        for one in (source, target):
            with contextlib.suppress(OSError):
                one.shutdown(socket.SHUT_RDWR)

    def cut(self):
        for one in self.open:
            with contextlib.suppress(OSError):
                one.shutdown(socket.SHUT_RDWR)
        self.open = []


class World:
    service = None

    def __init__(self):
        self.ahead = 0
        self.lines = dict(worker=Line(), code=Line())
        self.machines = {}
        self.number = 0

    # The installation of this service, configured as an operator would.
    def configure(self):
        directory(root)
        for name in ("workspace", "auth", "auth/persons", "backups", "ledger", "worker", "code", "provider"):
            directory(root / name)
        (root / "ledger").rmdir()
        source = root / "source"
        user("git", "init", "-q", source)
        user("git", "-C", source, "-c", "user.name=fixture", "-c", "user.email=test@example.invalid",
             "commit", "-qm", "initial", "--allow-empty")
        self.release = release = json.loads((content / "plugin-release.json").read_text())
        contract = json.loads((content / "package.cowboy-provider").read_text())["manifest"]
        share = install / "share/matrix-next"
        digests = {name: hash for hash, name in
                   (row.split() for row in (share / "digests").read_text().splitlines())}
        manifest = (share / "provider-claude/manifest.json").read_bytes()
        assert json.loads(manifest)["version"] == release["plugin_version"]
        key = " ".join((content / "publisher.pub").read_text().split()[:2])
        read = lambda name: base64.b64encode((content / name).read_bytes()).decode()
        files = {
            "manifest.json": manifest,
            "program.json": (install / "share/matrix-next/claude/program.json").read_bytes(),
            "release.json": json.dumps(dict(
                release=release, publisher_public_key=key, package_base64=read("package.cowboy-plugin"),
                host_bundle_base64=read("plugin-hostbundle.json"))).encode()}
        grant = dict(id="claude-code", publisher=release["publisher"], public_key=key,
                     rights=["start_worker", "login"])
        for name, data in files.items():
            write(root / "provider" / name, data)
            grant[name.replace(".json", "_sha256")] = "sha256:" + sha(data)
        write(root / "grant", grant)
        write(root / "client", Path("/etc/client.json").read_bytes())
        policy = json.loads((share / "claude/policy.json").read_text())
        execution = json.loads(Path("/etc/execution.json").read_text())["executor"]
        policy["places"] = [dict(machine="worker", exit="192.0.2.10", network="ipv4_only_v1")]
        write(root / "policy", policy)
        self.config = dict(
            listen="127.0.0.1:8081", public_name=NAME, service_id=SERVICE, scope="fixture",
            signin=dict(issuer="https://issuer.test/oauth2/v4", client_id="AQEBAQEBAQEBAQEBAQEBAQ",
                        owner="person", account_epoch=5, key_generation=3, capability_generation=2,
                        public_origin="https://" + NAME, client_secret_file=str(root / "client"),
                        session_seconds=43200, state_dir=str(root / "auth")),
            ledger=str(root / "ledger"), witness=str(root / "witness"), page=str(share / "page"),
            backup=str(root / "backups"),
            plugins=[
                dict(directory=str(share / "session"), digest=digests["session"], replay=str(share / "replay.jsonl"),
                     effects=dict(start_worker="lookup", write_prompt="lookup", stop="never_repeat",
                                  answer_permission="never_repeat", notify="never_repeat")),
                dict(directory=str(share / "provider-claude"), digest=digests["provider-claude"],
                     effects=dict(start_worker="lookup", login="never_repeat"))],
            provider_kinds={digests["provider-claude"]: "claude"},
            machines={name: sha((name + "-token").encode()) for name in ("worker", "code")},
            # Other work of this service has projects, so a session names its own.
            projects=[dict(name="elsewhere", machine="code", source_path=str(root / "elsewhere"))],
            floors=dict(worker=dict(path="/etc/guest-floor", anthropic=True,
                                    digest=sha(Path("/etc/guest-floor").read_bytes()))),
            execution=dict(service=SERVICE, worker_service=FIRST, worker="worker", code="code", workspace="project",
                           source_path=str(source), executor_digest="sha256:" + execution["sha256"]),
            account=dict(
                policy=policy, plugin=json.loads((share / "claude/account.json").read_text()), place=policy["places"][0],
                admitted=False, provider="claude-code", provider_account_id=ACCOUNT,
                provider_version=release["plugin_version"], provider_generation_digest=release["artifact_digest"],
                generation="fixture", cwd=str(root / "workspace"), provider_directory=str(root / "provider"),
                provider_policy=str(root / "grant"),
                auth_contract_fingerprint=contract["compatibility"]["auth_contract_fingerprint"]))
        self.save()

    def save(self):
        write(root / "service.json", self.config)

    def installed(self):
        """Machine state after the approved package and one old native login."""
        state = directory(root / "worker/state")
        for name in ("identity_ed25519", "identity_ed25519.pub"):
            write(state / name, Path("/run/fixture-identity", name).read_bytes())
        # It was enrolled before, under the same name, by the first service.
        write(state / "machine-id", b"worker\n")
        digest = self.release["artifact_digest"].removeprefix("sha256:")
        package = state / "plugins/claude-code"
        user("mkdir", "-p", package / "generations" / digest)
        user("ln", "-s", content, package / "generations" / digest / "content")
        user("ln", "-s", "generations/" + digest, package / "active")
        # The package of the sign-in stays beside it, as after an update.
        old = Path(paths["earlier"])
        before = json.loads((old / "plugin-release.json").read_text())
        folder = package / "generations" / before["artifact_digest"].removeprefix("sha256:")
        user("mkdir", "-p", folder)
        user("ln", "-s", old, folder / "content")
        contract = json.loads((content / "package.cowboy-provider").read_text())["manifest"]
        native = state / "provider-auth/accounts" / ACCOUNT / "providers/claude-code/native"
        home = native / "generations/1"
        user("mkdir", "-p", "-m", "700", home / "home/.claude")
        identity = dict(authority="claude-ai", subject="fixture", tenant="fixture")
        write(home / "home/.claude/.credentials.json", b"{}")
        write(native / "identity.json", identity)
        # The sign-in is older than this package, so its receipt names another.
        self.receipt = dict(
            account_id=ACCOUNT, provider_id="claude-code", request_id=LOGIN, generation=1, identity=identity,
            method="claude-subscription", provider_version=before["plugin_version"],
            generation_digest=before["artifact_digest"],
            auth_contract_fingerprint=contract["compatibility"]["auth_contract_fingerprint"])
        write(home / "profile.json", dict(
            schema=1, account=ACCOUNT, provider="claude-code", generation=1, request=LOGIN, identity=identity,
            contract=self.receipt["auth_contract_fingerprint"], version=self.receipt["provider_version"],
            digest=self.receipt["generation_digest"], method="claude-subscription", leader_exited=True,
            process_tree_exited=True, login_succeeded=True))
        user("chmod", "-R", "go-rwx", state / "provider-auth")

    def spawn(self, name, args, **more):
        log = (root / (name + ".log")).open("ab")
        return subprocess.Popen(list(map(str, args)), env=ENV, stdout=log, stderr=log,
                                start_new_session=True, cwd=root, **more)

    def machine(self, name):
        state = root / name
        first = not (state / "enrolled").exists()
        if not (state / "state").exists():
            directory(state / "state")
        # The user manager removes the runtime folder of a program that ended.
        for left in ("broker", "usage"):
            (state / left).unlink(missing_ok=True)
        args = [paths["machine"], "--no-browser", "--machine-id", name,
                "--service-id", FIRST if name == "worker" else SERVICE,
                "--socket", state / "broker", "--provider-usage-socket", state / "usage",
                "--state-dir", state / "state", "--spawn-mode", "systemd-user", "--desired-generation", "fixture",
                "--worker-command", paths["worker"], "--max-sessions", 1,
                "--controller-url", f"http://127.0.0.1:{self.lines[name].port}"]
        if name == "worker":
            args += ["--machine-floor", "/etc/guest-floor", "--workspace", f"fixture={root}/workspace"]
        else:
            args += ["--workspace", f"project={root}/source", "--execution-config", "/etc/execution.json"]
        if first:
            args += ["--enrollment-token", name + "-token"]
        self.machines[name] = self.spawn("machine-" + name, [*USER, *args])
        if first:
            self.connected(name)
            (state / "enrolled").touch()

    def kill_machine(self, name):
        os.killpg(self.machines.pop(name).pid, signal.SIGKILL)

    def start(self, binary=None, wait=True):
        # A signed-in person. The record of the sign-in is synthetic.
        write(root / "auth/persons" / sha(b"synthetic"), dict(
            issuer=self.config["signin"]["issuer"], subject="person", expires=int(time.time()) + 40000))
        binary = binary or install / "bin/service"
        self.service = self.spawn("service", [
            "unshare", "--time", f"--boottime={self.ahead}", "--fork", "--kill-child", *USER,
            binary, "--config", root / "service.json"])
        if wait:
            until(lambda: self.healthy(), 40, lambda: (root / "service.log").read_text()[-2000:])

    def healthy(self):
        assert self.service.poll() is None, (root / "service.log").read_text()[-2000:]
        try:
            return self.request("/healthz")
        except OSError:
            return None

    def stop(self, hard=False):
        os.killpg(self.service.pid, signal.SIGKILL if hard else signal.SIGTERM)
        self.service.wait(20)
        until(self.free, 20, "port still in use")

    @staticmethod
    def free():
        with contextlib.suppress(OSError):
            socket.create_connection(("127.0.0.1", 8081)).close()
            return False
        return True

    def restart(self, later=0, hard=False):
        self.stop(hard)
        if later:
            self.ahead += later
            subprocess.run(["date", "-s", f"+{later} seconds"], check=True, stdout=subprocess.DEVNULL)
        self.start()
        self.connected()

    def connected(self, *names):
        away = lambda: self.request("/healthz")["machine_away_since_ms"]
        until(lambda: all(away()[n] is None for n in names or self.machines), 60, away)

    # HTTP as the browser of the signed-in person, or as a program.
    def ask(self, path, body=None, token=None, reads=None):
        client = http.client.HTTPConnection("127.0.0.1", 8081, timeout=15)
        who = {"Authorization": "Bearer " + token} if token else {"Cookie": "__Host-session=synthetic"}
        if reads:
            who["matrix-reads"] = reads
        try:
            client.request("POST" if body else "GET", path, json.dumps(body) if body else None, {
                "Host": NAME, "Content-Type": "application/json", "Origin": "https://" + NAME, **who})
            reply = client.getresponse()
            return reply.status, reply.read()
        finally:
            client.close()

    def request(self, path, body=None):
        status, data = self.ask(path, body)
        assert status == 200, (path, body, status, data[:400])
        return json.loads(data)

    def refused(self, path, body, token=None):
        status, data = self.ask(path, body, token)
        assert status in (400, 401, 403, 409, 422), (body, status, data[:300])
        return data.decode()

    def account(self, **body):
        return self.request("/v1/account", body or dict(tag="status"))

    def holds(self):
        """What stops the account, without the open prompts of the first service."""
        return [hold for hold in self.account()["holds"] if not hold["id"].startswith("earlier-")]

    def local(self, *args):
        result = subprocess.run([*USER, str(install / "bin/service"), "account", str(root / "service.json"), *map(str, args)],
                                env=ENV, capture_output=True, text=True)
        return result.returncode, result.stdout + result.stderr

    def command(self, tag, session, **fields):
        self.number += 1
        return dict(tag=tag, session=session, operation=f"op-{self.number}", **fields)

    def do(self, tag, session, **fields):
        body = self.command(tag, session, **fields)
        reply = self.request("/v1/commands", body)
        assert reply["tag"] == "accepted", reply
        return body["operation"]

    def view(self, session):
        rows = [s for s in self.request("/v1/commands", dict(tag="list"))["sessions"] if s["session"] == session]
        return rows[0] if rows else None

    def page(self, session):
        return self.request("/v1/commands", dict(tag="history", session=session))

    def items(self, session):
        return self.page(session)["items"]

    def issue(self, session):
        return (self.view(session) or {}).get("issue") or {}

    # Evidence outside the service.
    def requests(self):
        log = messages / "requests"
        return len(log.read_text().splitlines()) if log.exists() else 0

    def launches(self, program=None):
        log = root / "launches"
        rows = [json.loads(x) for x in log.read_text().splitlines()] if log.exists() else []
        return [r for r in rows if program in (None, r["program"])]

    def units(self):
        rows = user("systemctl", "--user", "list-units", "--plain", "--no-legend", "--all")
        return [r.split()[0] for r in rows.splitlines() if "session" in r and "cowboy" in r]

    def quiet(self, count, seconds=6):
        """Nothing reaches the endpoint by itself."""
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            assert self.requests() == count, "duplicate request"
            time.sleep(.1)

    def mode(self, name):
        write(messages / "mode", name.encode())

    def explain(self):
        print(subprocess.run(["journalctl", "-o", "cat", "-n", "60", "--no-pager", "_UID=1000"],
                             capture_output=True, text=True).stdout)
        for name in ("service", "machine-worker", "machine-code", "endpoint"):
            log = root / (name + ".log")
            if log.exists():
                print("---", name, "\n", log.read_text()[-3000:])
        with contextlib.suppress(Exception):
            print(json.dumps(self.request("/v1/commands", dict(tag="list")))[:3000])
            print(self.account())
        print(self.requests(), [(r["program"], r["what"]) for r in self.launches()], self.units())


def export(world):
    """The real transfer tool on copies of a synthetic first service."""
    place = directory(root / "cutover")
    old = sqlite3.connect(place / "main")
    # The fixture of the tool, told for this account, this Machine and the
    # sign-in that the Machine really has.
    text = Path("/etc/old.sql").read_text()
    for name, value in dict(key=ACCOUNT, fixture="claude-code", node="worker").items():
        text = text.replace(f"'{name}'", f"'{value}'").replace(f'"{name}"', f'"{value}"')
    text = text.replace("login-id", LOGIN).replace("VALUES('owner','%s','worker',2)" % ACCOUNT,
                                                   "VALUES('owner','%s','worker',1)" % ACCOUNT)
    old.executescript(text)
    old.execute("UPDATE provider_login_operations SET value=json_set(value,'$.native_completion.profile',json(?),"
                "'$.input.method',?)", [json.dumps(world.receipt), world.receipt["method"]])
    old.commit()
    old.close()
    write(place / "actors", (place / "main").read_bytes())
    write(place / "main", (place / "main").read_bytes())
    # The scope of the service, not a name of the account.
    out = user(paths["cutover"], "export", place / "main", place / "actors", "owner", ACCOUNT, "worker",
               "fixture", 1, place / "review", cwd=place)
    hash = out.split()[0]
    user(paths["cutover"], "check", place / "review", hash, cwd=place)
    return hash, json.loads((place / "review").read_text())


def handover(world):
    """T11 and T13. Each missing part of the record keeps the account closed."""
    hash, review = export(world)
    step = lambda **body: world.local("handover", 1, json.dumps(body))
    good = lambda **body: (lambda r: r[0] == 0 or (_ for _ in ()).throw(AssertionError(r)))(step(**body))
    for wrong in (dict(step="enabled"), dict(step="turns_ended", proof="end"),
                  dict(step="disabled", proof="by hand"), dict(step="own_login", approval="yes")):
        assert step(**wrong)[0], wrong
    assert world.local("open", 1, "yes")[0] and world.local("login", "another")[0]
    good(step="disabled", proof="cutover:" + hash)
    good(step="turns_ended", proof="exit evidence")
    good(step="uncertain", items=review["uncertain"])
    closed(world, "half of the record")
    run = lambda: user(paths["cutover"], "import", root / "cutover/review", hash, "fixture", 1,
                       root / "ledger", root / "witness", root / "policy", cwd=root / "cutover")
    try:
        run()
    except subprocess.CalledProcessError:
        done("T11 the import refuses a running service")
    else:
        raise AssertionError("two owners of one ledger")
    assert step(step="recorded", carried={})[0], "recorded without an import"
    done("T11 nothing is recorded without the import")
    world.stop()
    run()
    world.start()
    world.connected()
    assert world.account()["owner"] == "moving"
    told = dict(step="recorded", carried=dict(holds=[]))
    assert step(**told)[0], "a restriction was told away"
    good(step="recorded", carried={})
    closed(world, "record without its end")
    good(step="enabled")
    state = world.account()
    assert state["owner"] == "new" and state["holds"], state
    done(f"T11 T13 whole record imported once, {len(state['holds'])} restrictions wait for a person")


def closed(world, why):
    before = world.requests(), len(world.launches()), world.units()
    body = world.command("create", "n-early", **NEW, first="early")
    world.refused("/v1/commands", body)
    assert world.view("n-early") is None, why
    time.sleep(1)
    assert (world.requests(), len(world.launches()), world.units()) == before, why
    print("closed", why, flush=True)


def release(world):
    """Only the signed-in person lifts what stops the account."""
    for hold in world.holds():
        code, text = world.local("release", hold["id"], hold["reason"])
        assert code and "signed-in person" in text, text
        world.account(tag="release", id=hold["id"], reason=hold["reason"])
    if world.account()["brake_unseen"]:
        assert world.local("brake-seen")[0]
        world.account(tag="brake_seen")
    assert not world.holds()


def adopt(world):
    world.refused("/v1/account", dict(tag="begin_login", operation="another"))
    assert not world.account()["login_confirmed"]
    for generation, request in ((2, LOGIN), (1, "another")):
        world.refused("/v1/account", dict(tag="adopt", account_id=ACCOUNT, generation=generation, request_id=request))
    world.account(tag="adopt", account_id=ACCOUNT, generation=1, request_id=LOGIN)
    until(lambda: world.account(tag="login_status")["login_confirmed"], 20, lambda: world.account(tag="login_status"))
    done("T11 the existing login adopted by its receipt, no program of the account ran")
    assert not world.launches("claude")


def ready(world, session, count):
    until(lambda: world.requests() == count, 60, lambda: ("request missing", world.view(session), world.requests()))
    until(lambda: settled(world, session), 30, lambda: world.items(session))
    world.quiet(count, 2)


def settled(world, session):
    rows = world.items(session)
    return rows and all(r["state"]["tag"] in ("delivered", "ended", "unknown", "failed") for r in rows)


def create(world, session, text):
    """After a restart the Machine first shows its exit address again."""
    body = world.command("create", session, **NEW, first=text)
    def accepted():
        status, data = world.ask("/v1/commands", body)
        assert status == 200 or b"Machine route not confirmed" in data, (session, data)
        return status == 200
    until(accepted, 60, "no confirmed route")


def fresh(world, session, text, count, later=FRESH):
    """A new session by a person, after every spacing and limit has passed."""
    world.restart(later)
    create(world, session, text)
    ready(world, session, count)


def leave(world, session):
    """End the worker, as the page does before the next session."""
    worker = lambda: world.page(session)["summary"].get("worker") or {}
    if world.units():
        target = until(lambda: worker().get("attempt_id"), 20, lambda: world.page(session))
        world.do("end_worker", session, attempt_id=target)
    until(lambda: not world.units(), 40, lambda: (world.units(), world.page(session)["summary"]))
    until(lambda: worker().get("state", "ended") == "ended", 20, lambda: world.page(session)["summary"])


def launch(world):
    """T9. The start equals the signed package and nothing repeats inside it."""
    row, = world.launches("claude-agent-acp")[-1:]
    env = row["environment"]
    assert "CLAUDE_CODE_RETRY_WATCHDOG" not in env, "duplicate request setting"
    assert env["COWBOY_CLAUDE_ACP_V2"] == "1" and row["argv"] == []
    names = {n for n in env if n.startswith(("ANTHROPIC_", "CLAUDE_"))}
    # The worker counts requests through the official telemetry, on this host.
    assert env["CLAUDE_CODE_DISABLE_BACKGROUND_TASKS"] == "1"
    assert names == {"CLAUDE_CODE_DISABLE_BACKGROUND_TASKS", "CLAUDE_CODE_EXECUTABLE", "CLAUDE_SECURESTORAGE_CONFIG_DIR", "CLAUDE_CODE_ENABLE_TELEMETRY"}, names
    targets = [v for n, v in env.items() if n.startswith("OTEL_") and "ENDPOINT" in n]
    assert targets and all(v.startswith("http://127.0.0.1:") for v in targets), targets
    assert not {n for n in env if n.upper().endswith("_PROXY")}
    assert str(content.resolve()) in str(Path(env["CLAUDE_CODE_EXECUTABLE"]).resolve())
    done("T9 launch equals the signed package, no proxy, no retry setting")


def first(world):
    """The send of a person waits for the hour that nobody could vouch for."""
    listed = world.request("/v1/projects")
    assert dict(name="project", machine="worker") in listed["projects"], listed
    world.refused("/v1/commands", world.command("create", "n-none", provider="claude-code", first="file"))
    world.refused("/v1/commands", world.command("create", "n-elsewhere", **NEW | dict(project="elsewhere"), first="file"))
    world.do("create", "n-first", **NEW, first="file")
    world.quiet(0, 5)
    assert not world.units()
    world.restart(FRESH)
    # The service forgot that it was asked. Time alone sends nothing.
    world.quiet(0, 20)
    assert not world.units() and not world.launches()
    issue = until(lambda: world.issue("n-first"), 20, lambda: world.view("n-first"))
    assert issue["input_id"].startswith("unsent:"), issue
    done("T5 a waiting send stays unsent after a restart, although the hour has passed")
    token = user(install / "bin/service", "credentials", root / "service.json", "issue", "session", "n-agent").strip()
    world.refused("/v1/commands", world.command("reevaluate", "n-first", input_id=issue["input_id"]), token)
    world.refused("/v1/commands", world.command("create", "n-child", **NEW, first="x"), token)
    world.quiet(0, 2)
    assert world.view("n-child") is None
    world.do("reevaluate", "n-first", input_id=issue["input_id"])
    ready(world, "n-first", 1)
    assert [r["what"] for r in world.launches("claude")] == ["file"]
    proof = list((root / "code").rglob("proof"))
    assert [p.read_text() for p in proof] == ["once"]
    assert not list((root / "worker").rglob("proof")) and not (root / "source/proof").exists()
    done("T8 T10 a person's Retry sent it once, the file changed on the code Machine only, a program was refused")
    launch(world)
    world.refused("/v1/commands", world.command("prompt", "n-first", text="agent"), token)
    world.do("prompt", "n-first", text="two")
    ready(world, "n-first", 2)
    world.refused("/v1/commands", world.command("create", "n-second", **NEW, first="x"))
    done("T6 one open session, a second one is refused")
    leave(world, "n-first")


def cuts(world, count):
    """T5. Each part is lost while the answer is on its way. Nothing repeats."""
    for name in ("service", "worker line", "code line", "worker Machine", "code Machine"):
        session = "n-" + name.replace(" ", "-").lower()
        write(messages / "wait", b"")
        world.restart(FRESH)
        create(world, session, "cut")
        count += 1
        until(lambda: world.requests() == count, 60, lambda: world.view(session))
        side = name.split()[0]
        if name == "service":
            world.stop(hard=True)
        elif name.endswith("line"):
            world.lines[side].cut()
        else:
            world.kill_machine(side)
        (messages / "wait").unlink()
        time.sleep(1)
        if name == "service":
            world.start()
        elif name.endswith("Machine"):
            world.machine(side)
        world.connected()
        world.quiet(count, 8)
        world.restart(FRESH)
        world.quiet(count, 8)
        until(lambda: settled(world, session), 30, lambda: (world.view(session), world.items(session)))
        states = [r["state"]["tag"] for r in world.items(session)]
        done(f"T5 {name} lost during the answer, one request, {states}")
        finish(world, session)
    return count


def crash(world, count):
    """T5, T13. Nobody can prove how a killed worker ended, so the account closes."""
    write(messages / "wait", b"")
    world.restart(FRESH)
    create(world, "n-worker", "cut")
    count += 1
    until(lambda: world.requests() == count, 60, lambda: world.view("n-worker"))
    for unit in world.units():
        user("systemctl", "--user", "kill", "--signal=KILL", unit)
    (messages / "wait").unlink()
    until(lambda: world.holds(), 30, "no hold after a lost worker")
    world.quiet(count, 8)
    until(lambda: not world.units(), 20, world.units)
    world.restart(FRESH)
    held, = world.items("n-worker")
    assert held["state"]["tag"] in ("held", "unknown"), held
    for hold in world.holds():
        world.account(tag="release", id=hold["id"], reason=hold["reason"])
    worker = until(lambda: world.page("n-worker")["summary"].get("worker"), 20, lambda: world.page("n-worker"))
    world.do("end_worker", "n-worker", attempt_id=worker["attempt_id"])
    time.sleep(65)
    # Even now a second worker could meet the first one.
    for session in ("n-first", "n-other"):
        tag, more = ("create", dict(NEW, first="x")) if session == "n-other" else ("prompt", dict(text="x"))
        world.refused("/v1/commands", world.command(tag, session, **more))
    world.quiet(count, 3)
    done("T5 T13 a killed worker: one request, nothing again, the account stays closed without a proven end")


class Page:
    """The real sender of the page in a process that can be killed."""

    def __init__(self, world):
        self.world, self.journal, self.child = world, root / "journal", None

    def open(self, *words):
        args = [*USER, paths["bun"], "/etc/chain.js", "http://127.0.0.1:8081", NAME, self.journal]
        self.child = self.world.spawn("page", args + list(words))

    def kill(self):
        if self.child and self.child.poll() is None:
            os.killpg(self.child.pid, signal.SIGKILL)
            self.child.wait(10)


def silence(world):
    """Nothing of the last cell runs any more."""
    for name in list(world.machines):
        world.kill_machine(name)
    if world.service.poll() is None:
        world.stop(hard=True)
    for unit in world.units():
        subprocess.run([*USER, "systemctl", "--user", "kill", "--signal=KILL", unit], env=ENV, stderr=subprocess.DEVNULL)

    def gone():
        subprocess.run([*USER, "systemctl", "--user", "reset-failed"], env=ENV, check=True)
        return not world.units()
    until(gone, 20, world.units)


PARTS = ("nothing", "page", "service", "worker line", "code line", "worker Machine", "code Machine", "worker")
MOMENTS = ("pressed", "accepted", "worker started", "adapter started", "handed over", "answered")


def cell(world, moment, part, body):
    """One press, one cut, every copy that can follow. Returns the hand-overs."""
    session, text = body["session"], body["first"]
    handed = lambda: [r["what"] for r in world.launches("claude")].count(text)
    before = world.requests()
    page = Page(world)
    if moment != "answered":
        write(messages / "wait", b"")
    page.open(json.dumps(body))
    reached = dict(zip(MOMENTS, (
        page.journal.exists, lambda: world.view(session), world.units,
        lambda: len(world.launches("claude-agent-acp")) > world.adapters,
        lambda: world.requests() > before,
        # A session that waits for its first prompt looks settled as well.
        lambda: world.requests() > before and settled(world, session))))[moment]
    until(reached, 60, lambda: (moment, world.view(session), world.issue(session)))
    side = part.split()[0]
    if part == "page":
        page.kill()
    elif part == "service":
        world.stop(hard=True)
    elif part.endswith("line"):
        world.lines[side].cut()
    elif part.endswith("Machine"):
        world.kill_machine(side)
    elif part == "worker":
        for unit in world.units():
            user("systemctl", "--user", "kill", "--signal=KILL", unit)
    time.sleep(.5)
    (messages / "wait").unlink(missing_ok=True)
    if part == "service":
        world.start()
    elif part.endswith("Machine"):
        world.machine(side)
    world.connected()
    # The page of before goes on by itself. A new one finds its journal, and
    # the same bytes come twice more, as from a slow line.
    time.sleep(1.5)
    page.kill()
    page.open(*(["again", json.dumps(body)] if paths["scenario"] == "chain-control" else []))
    for _ in range(2):
        world.ask("/v1/commands", body)
    if part == "nothing":
        until(handed, 60, lambda: world.view(session))
    time.sleep(5)
    # Neither a restart nor an hour lets anything go.
    world.restart(FRESH, hard=True)
    world.ask("/v1/commands", body)
    time.sleep(3)
    page.kill()
    count, asked = handed(), world.requests() - before
    assert count == asked and count <= 1, (moment, part, "duplicate hand-over", count, asked)
    assert count or moment not in ("handed over", "answered"), (moment, part, "the cut came too early")
    issue = world.issue(session)
    if count == 0 and str(issue.get("input_id", "")).startswith("unsent:"):
        # What was never sent is another press of the person, once more.
        status, _ = world.ask("/v1/commands", world.command("reevaluate", session, input_id=issue["input_id"]))
        if status != 200:
            return "0 by the press, Retry refused"
        until(lambda: handed() or world.holds(), 60, lambda: world.view(session))
        time.sleep(3)
        count, asked = handed(), world.requests() - before
        assert count == asked and count <= 1, (moment, part, "duplicate after Retry", count, asked)
        return f"0 by the press, {count} by the person's Retry"
    return str(count) if count else "0, shown as " + json.dumps(issue)[:160]


def chain(world):
    """Page, service, Machine, worker and program. One press never gives two."""
    silence(world)
    # Every cell begins with the same accounts, ledger, witness and Machines.
    kept = Path("/var/lib/kept")
    subprocess.run(["cp", "-a", root, kept], check=True)
    world.adapters = len(world.launches("claude-agent-acp"))
    table, only = {}, paths["cells"]
    for moment in MOMENTS:
        for part in PARTS:
            if only and only not in f"{moment}/{part}" or part == "worker" and moment in ("pressed", "accepted"):
                continue
            subprocess.run(["rm", "-rf", root], check=True)
            subprocess.run(["cp", "-a", kept, root], check=True)
            world.start()
            for name in ("worker", "code"):
                world.machine(name)
            world.restart(FRESH)
            until(lambda: b"Machine route not confirmed" not in world.ask(
                "/v1/commands", world.command("prompt", "n-first", text="closed"))[1], 60, "no confirmed route")
            body = world.command("create", "n-chain", **NEW, first=f"{moment} {part}")
            table[moment, part] = found = cell(world, moment, part, body)
            done(f"chain {moment}, {part} lost: {found}")
            assert part != "nothing" or found == "1", "without a cut it is sent once"
            silence(world)
    assert table
    print("PASS chain", len(table), "cells, no press gave two hand-overs", flush=True)


def finish(world, session):
    for hold in world.holds():
        if hold["releasable"]:
            world.account(tag="release", id=hold["id"], reason=hold["reason"])
    leave(world, session)


def refusals(world, count):
    """T1 to T3. The account stops at once, also after a restart."""
    for mode, reason in (("verification", "verification_required"), ("held", "account_on_hold"),
                         ("disabled", "unknown_refusal"), ("region", "unknown_refusal"), ("unknown", "unknown_refusal"),
                         ("429", "rate_limit"), ("529", "unknown_refusal"), ("login", "login_rejected")):
        session = "n-" + mode
        world.mode(mode)
        world.restart(FRESH)
        create(world, session, mode)
        count += 1
        until(lambda: world.requests() == count, 60, lambda: world.view(session))
        holds = until(lambda: world.holds(), 20, "no hold")
        assert reason in [h["reason"] for h in holds], (mode, holds)
        world.mode("normal")
        for _ in range(2):
            for text in (dict(tag="prompt", session=session, text="again"),
                         dict(tag="create", session="n-other", **NEW, first="again")):
                body = world.command(text.pop("tag"), text.pop("session"), **text)
                world.refused("/v1/commands", body)
            world.restart(FRESH)
            assert reason in [h["reason"] for h in world.holds()], "a hold ended by itself"
        world.quiet(count, 3)
        done(f"T1 T2 T3 {mode}: one request, held as {reason} until a person acts")
        if reason == "login_rejected":
            hold, = [h for h in world.holds() if h["reason"] == reason]
            assert not hold["releasable"]
            leave(world, session)
            break
        finish(world, session)
    return count


def empty(world, count):
    """T14 with fakes. The worker itself must not send an empty turn again."""
    world.mode("empty")
    fresh(world, "n-empty", "empty", count + 1)
    world.quiet(count + 1, 6)
    world.mode("normal")
    assert [r["what"] for r in world.launches("claude")].count("empty") == 1
    # Read the same worker frames the signed-in page renders as turn_end.
    transcript = world.request("/v1/transcript", dict(session="n-empty"))
    events = [json.loads(row["frame"])["frame"]["event"] for row in transcript["events"]]
    reason, = [e["stop_reason"] for e in events if e["event"] == "turn_ended"]
    assert reason.startswith("error:") and "stream ended without receiving any events" in reason.lower(), reason
    done("T14 an empty answer leaves one request and a visible failure")
    finish(world, "n-empty")
    return count + 1


def floor(world):
    """T7. Without the approved route nothing starts, although all else is open."""
    before = world.requests()
    link = Path("/etc/guest-floor")
    target = os.readlink(link)
    link.unlink()
    world.restart(FRESH)
    time.sleep(3)
    world.refused("/v1/commands", world.command("create", "n-floor", **NEW, first="x"))
    world.quiet(before, 3)
    link.symlink_to(target)
    done("T7 a missing floor closes the account")


def back(world, count):
    """T12. Way back to the first service, then the previous release."""
    assert not world.units()
    give = lambda: world.local("handover", 1, json.dumps(dict(step="given_back")))
    assert give()[0], "given back while open"
    world.config["account"]["admitted"] = False
    world.save()
    world.restart()
    assert give()[0], "given back while its Machine runs"
    machine = world.machines.pop("worker")
    os.killpg(machine.pid, signal.SIGTERM)
    machine.wait(20)
    until(lambda: world.request("/healthz")["machine_away_since_ms"]["worker"], 20, "Machine still connected")
    assert not world.units() and not subprocess.run(["pgrep", "-f", str(content)]).stdout
    # What the first service left open. Only a person settles it.
    items = [hold for hold in world.account()["holds"] if hold["id"].startswith("earlier-")]
    assert any("flight:turn-one" in item["reason"] for item in items), items
    for item in items:
        assert give()[0], "given back with an unsettled prompt of the first service"
        code, text = world.local("release", item["id"], item["reason"])
        assert code and "signed-in person" in text, text
        assert give()[0], "a program settled it"
        world.account(tag="release", id=item["id"], reason=item["reason"])
    world.quiet(count, 3)
    done("T12 an imported prompt with an unknown outcome waits for a person")
    code, text = give()
    assert not code, text
    done("T12 back only after the close, the stop of the Machine and the end of each worker")
    assert world.account()["owner"] == "old"
    world.restart(FRESH)
    world.refused("/v1/commands", world.command("create", "n-back", **NEW, first="x"))
    world.quiet(count, 3)
    world.stop()
    previous = Path(paths["previous"]) / "bin/service"
    result = subprocess.run([*USER, str(previous), "--config", str(root / "service.json")], env=ENV,
                            capture_output=True, text=True, timeout=20)
    assert result.returncode and "configuration field" in result.stderr, result.stderr
    config = json.loads(json.dumps(world.config))
    for key in ("account", "execution", "floors"):
        config.pop(key)
    # The first provider of the service stays, as on an installed host.
    share = install / "share/matrix-next"
    digest = next(line.split()[0] for line in (share / "digests").read_text().splitlines()
                  if line.split()[1] == "provider")
    config["provider_kinds"] = {digest: "codex"}
    config["plugins"][1].update(directory=str(share / "provider"), digest=digest)
    write(root / "service.json", config)
    world.start(previous)
    assert world.items("n-first"), "history lost"
    world.quiet(count, 3)
    done("T12 given back, closed, and the previous release reads the same ledger without the account")


def placements(world):
    """A configuration that would run work on the wrong side never starts."""
    def wrong(change, words):
        config = json.loads(json.dumps(world.config))
        change(config)
        write(root / "wrong", config)
        result = subprocess.run([*USER, str(install / "bin/service"), "--config", str(root / "wrong")],
                                env=ENV, capture_output=True, text=True, timeout=20)
        assert result.returncode and words in result.stderr, (words, result.stderr)
    other = json.loads(json.dumps(world.config["account"]))
    other["place"]["machine"] = "code"
    wrong(lambda c: c.update(accounts=dict(other=other)), "Anthropic Machine mismatch")
    for value in ("svc-1", SERVICE):
        wrong(lambda c: c["execution"].update(worker_service=value), "invalid execution route")
    wrong(lambda c: c.pop("execution"), "Execution route required")
    policy = lambda c: c["account"]["policy"]
    wrong(lambda c: policy(c).update(start_gap_ms=1), "changed account policy")
    wrong(lambda c: policy(c)["limits"].update(sessions_at_once=2), "changed account policy")
    wrong(lambda c: c.update(floors={}), "Anthropic Machine mismatch")
    done("T6 T7 a wrong placement or a softer policy stops the service before it starts")


def main():
    world = World()
    world.configure()
    world.installed()
    environment = dict(ENV)
    subprocess.run([*USER, "/etc/guest-python", "/etc/endpoint.py"], env=environment, check=True)
    world.mode("normal")
    world.spawn("endpoint", [*USER, "/etc/guest-python", "/etc/local.py"])
    # A closed release refuses the very same configuration.
    previous = subprocess.run([*USER, str(Path(paths["previous"]) / "bin/service"), "--config", str(root / "service.json")],
                              env=environment, capture_output=True, text=True, timeout=20)
    assert previous.returncode and "configuration field" in previous.stderr, previous.stderr
    done("an ordinary release refuses the configuration")
    placements(world)
    user(install / "bin/service", "--init", root / "service.json")
    world.start()
    try:
        for name in ("worker", "code"):
            world.machine(name)
        world.connected()
        closed(world, "no record")
        handover(world)
        closed(world, "not admitted by the operator")
        adopt(world)
        world.config["account"]["claude_handover"] = 1
        world.config["account"]["admitted"] = True
        world.save()
        world.restart()
        closed(world, "restrictions of the first service")
        release(world)
        if paths["scenario"] in ("empty", "shared"):
            # Identical probe. Only the shared control restores the retry flag.
            return empty(world, 0)
        first(world)
        if paths["scenario"] in ("chain", "chain-control"):
            return chain(world)
        if paths["scenario"] == "crash":
            return crash(world, 2)
        if paths["scenario"] == "cuts":
            return cuts(world, 2)
        count = empty(world, 2)
        floor(world)
        count = refusals(world, count)
        back(world, count)
        print("PASS whole way", world.requests(), "requests", flush=True)
    except BaseException:
        world.explain()
        raise


if __name__ == "__main__":
    main()

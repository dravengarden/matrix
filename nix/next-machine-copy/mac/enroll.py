"""Whole life of the laptop's Machine in a disposable mac-matrix sandbox.

Real launchd, real staged programs and the owner's own commands, against a
loopback stand-in for the service. Scripted ACP peer, throwaway signing key,
invented login. Nothing here reaches an account or a real service.
"""
import base64
import hashlib
from http.server import BaseHTTPRequestHandler, HTTPServer
import io
import json
import os
from pathlib import Path
import platform
import plistlib
import queue
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, sys.argv[2])  # verified pure Python wheel
from websockets.sync.server import serve

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE))
import projects
import guest  # existing Machine guest challenge, welcome and runtime controller

SERVICE = "svc-" + "3" * 32
MACHINE = "portable"
TOKEN = secrets.token_hex(32)
ACCOUNT = "22222222-2222-4222-8222-222222222222"
LEGACY = "xyz.stormbird.matrix-machine"  # stand-in for the connection in use
NAMESPACE = "cowboy-provider-auth-v1"

ADAPTER = r"""
import json, os, sys, time
from pathlib import Path
folder = Path(__file__).parent
(folder / ("peer-" + str(os.getpid()))).touch()
for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    method = request["method"]
    if method == "initialize":
        result = {"protocolVersion": 1, "agentCapabilities": {}}
    elif method == "session/new":
        with (folder / "started").open("a") as log:
            print(os.getppid(), os.getpid(), file=log)
        result = {"sessionId": "fixture-thread"}
        (folder / "ready").write_text(request["params"]["cwd"])
    elif method == "session/prompt":
        with (folder / "prompts").open("a") as log:
            print(json.dumps(request["params"]["prompt"]), file=log)
        while not (folder / "finish").exists():
            time.sleep(.1)
        result = {"stopReason": "end_turn"}
    else:
        raise RuntimeError("unexpected ACP request " + method)
    print(json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}), flush=True)
"""


# --- the service's sealed login, as next/crates/provider-plugins/src/seal.rs

def x25519(scalar, point=(9).to_bytes(32, "little")):
    p = 2 ** 255 - 19
    k = int.from_bytes(scalar, "little") & ((1 << 254) - 8) | (1 << 254)
    u = int.from_bytes(point, "little") & ((1 << 255) - 1)
    a, b, c, d, swap = 1, 0, u, 1, 0
    for t in reversed(range(255)):
        bit = k >> t & 1
        if swap ^ bit:
            a, c, b, d = c, a, d, b
        swap = bit
        e, f = (a + b) % p, (a - b) % p
        g, h = (c - d) * e % p, (c + d) * f % p
        c, d = pow(g + h, 2, p), u * pow(g - h, 2, p) % p
        aa, bb = e * e % p, f * f % p
        a, b = aa * bb % p, (aa - bb) * (aa + 121665 * (aa - bb)) % p
    if swap:
        a, b = c, d
    return (a * pow(b, p - 2, p) % p).to_bytes(32, "little")


def words(data):
    return [int.from_bytes(data[i:i + 4], "little") for i in range(0, len(data), 4)]


def rounds(state):
    s = list(state)

    def quarter(a, b, c, d):
        for x, y, z, n in ((a, b, d, 16), (c, d, b, 12), (a, b, d, 8), (c, d, b, 7)):
            s[x] = s[x] + s[y] & 0xffffffff
            s[z] ^= s[x]
            s[z] = (s[z] << n | s[z] >> 32 - n) & 0xffffffff
    for _ in range(10):
        for i in range(4):
            quarter(i, 4 + i, 8 + i, 12 + i)
        for i in range(4):
            quarter(i, 4 + (i + 1) % 4, 8 + (i + 2) % 4, 12 + (i + 3) % 4)
    return s


def joined(values):
    return b"".join(v.to_bytes(4, "little") for v in values)


def xchacha(key, nonce, plain, aad):
    head = words(b"expand 32-byte k")
    sub = rounds(head + words(key) + words(nonce[:16]))
    sub = sub[:4] + sub[12:]

    def block(counter):
        start = head + sub + [counter, 0] + words(nonce[16:])
        return joined(a + b & 0xffffffff for a, b in zip(rounds(start), start))
    stream = b"".join(block(1 + i) for i in range(len(plain) // 64 + 1))
    cipher = bytes(a ^ b for a, b in zip(plain, stream))
    one = block(0)
    r = int.from_bytes(one[:16], "little") & 0x0ffffffc0ffffffc0ffffffc0fffffff
    pad = lambda d: d + bytes(-len(d) % 16)
    text = pad(aad) + pad(cipher) + len(aad).to_bytes(8, "little") + len(cipher).to_bytes(8, "little")
    tag = 0
    for i in range(0, len(text), 16):
        tag = (tag + int.from_bytes(text[i:i + 16] + b"\1", "little")) * r % (2 ** 130 - 5)
    tag = (tag + int.from_bytes(one[16:], "little")) % 2 ** 128
    return cipher + tag.to_bytes(16, "little")


def signing_key(path):
    subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "", "-f", str(path)], check=True)
    return path


def sealed(key, recipient, generation, action, login):
    auth = json.loads((HERE.parents[2] / "plugins/codex/provider.json").read_bytes())["authentication"]
    # Same rule as portable_contract.rs: native sign-in recipes are not part.
    auth["methods"] = [m for m in auth["methods"] if "native_identity" not in m]
    contract = "sha256:" + hashlib.sha256(
        json.dumps(auth, separators=(",", ":"), ensure_ascii=False).encode()).hexdigest()
    b64 = lambda data: base64.b64encode(data).decode()
    plain = b"" if action == "wipe" else json.dumps(dict(
        portable_schema=auth["portable_schema"], method_id="chatgpt",
        values=dict(auth_json=b64(json.dumps(login).encode())))).encode()
    secret, nonce = secrets.token_bytes(32), secrets.token_bytes(24)
    shared = x25519(secret, base64.b64decode(recipient))
    derived = hashlib.sha256(b"cowboy-provider-auth-seal-v1\0" + shared).digest()
    route = ["codex", str(generation), contract, auth["projection_schema"], action]
    aad = "".join(f + "\n" for f in ["2", *route, ACCOUNT]).encode()
    last = [b64(x25519(secret)), b64(nonce), b64(xchacha(derived, nonce, plain, aad))]
    proof = b"cowboy-provider-auth-envelope-v1\n" + b"".join(
        b"%d:%s\n" % (len(f), f.encode()) for f in ["2", *route, *last, ACCOUNT])
    done = subprocess.run(["ssh-keygen", "-Y", "sign", "-q", "-f", str(key), "-n", NAMESPACE],
                          input=proof, capture_output=True, check=True)
    return dict(envelope_schema=2, provider_id="codex", account_id=ACCOUNT, auth_generation=generation,
                auth_contract_fingerprint=contract, projection_schema=auth["projection_schema"],
                action=action, ephemeral_public_key=last[0], nonce=last[1], ciphertext=last[2],
                service_public_key=key.with_suffix(".pub").read_text().strip(),
                signature=b64(done.stdout))


# --- the stand-in service

class Register(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        assert self.path == "/api/machine/enroll"
        size = int(self.headers["Content-Length"])
        assert 0 < size < 8192
        req = json.loads(self.rfile.read(size))
        assert req["token"] == TOKEN and req["public_key"] and req["encryption_public_key"]
        self.server.keys.append(req["encryption_public_key"])
        data = json.dumps(dict(service_id=SERVICE, machine_id=MACHINE, fingerprint="fixture")).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


class Road:
    """The network between laptop and service. `cut` loses a line silently:
    both ends stay open and nobody is told, as when a lid closes."""

    def __init__(self):
        self.front = socket.create_server(("127.0.0.1", 0))
        self.url = "http://127.0.0.1:" + str(self.front.getsockname()[1])
        self.ports, self.age, self.held = {}, 0, []
        threading.Thread(target=self.accept, daemon=True).start()

    def accept(self):
        while True:
            near, _ = self.front.accept()
            threading.Thread(target=self.join, args=(near, self.age), daemon=True).start()

    def join(self, near, age):
        try:
            first = near.recv(65536)
            far = socket.create_connection(("127.0.0.1", self.ports[first[:4] == b"POST"]))
        except (OSError, KeyError):
            near.close()
            return
        self.held.append((near, far))
        far.sendall(first)
        for a, b in ((near, far), (far, near)):
            threading.Thread(target=self.carry, args=(a, b, age), daemon=True).start()

    def carry(self, a, b, age):
        try:
            while data := a.recv(65536):
                if age != self.age:
                    return  # swallowed; both sockets stay open
                b.sendall(data)
        except OSError:
            pass
        if age == self.age:
            for end in (a, b):
                try:
                    end.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass

    def cut(self):
        self.age += 1


frames, events = [], queue.Queue()


def controller(ws):
    class Observe:
        def __getattr__(self, name):
            return getattr(ws, name)

        def __iter__(self):
            for raw in ws:
                data = json.loads(raw)
                event = data.get("event", {})
                if event.get("event") in ("adapter_response", "provider_auth_receipt"):
                    events.put(event)
                if data.get("type") == "runtime":
                    frames.append(data["frame"])
                yield raw

    guest.controller(Observe())


def alive(pid):
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False


def until(test, detail, seconds=20):
    limit = time.monotonic() + seconds
    while not test():
        if time.monotonic() >= limit:
            raise AssertionError(detail)
        time.sleep(.1)


def passed(*words):
    print("PASS", *words, flush=True)


class Life:
    def __init__(self, root, binary, road, keys):
        self.root, self.binary, self.road, self.keys = root, binary, road, keys
        self.home = root / "home"
        self.repo = self.home / "repo"
        self.laptop = projects.Laptop(self.home)
        self.base = self.laptop.root
        adapter = root / "npx"
        adapter.write_text("#!" + sys.executable + " -I\n" + ADAPTER)
        adapter.chmod(0o700)
        self.env = dict(COWBOY_ACP_CODEX_CMD=str(adapter))
        self.sums = hashlib.sha256((binary.parent / "SHA256SUMS").read_bytes()).hexdigest()
        self.wanted = ["install", "--package", str(binary.parent), "--sums", self.sums,
                       "--url", road.url, "--service", SERVICE, "--machine", MACHINE,
                       "--project", str(self.repo)]

    def operator(self, *words, token=""):
        """One of the owner's commands. Returns its exit code or refusal."""
        sys.stdin = io.StringIO(token)
        try:
            return projects.main(list(words), self.env)
        except SystemExit as stop:
            return str(stop)
        finally:
            sys.stdin = sys.__stdin__

    def line(self, seconds=60):
        info, self.ws, replies = guest.connections.get(timeout=seconds)
        assert info["machine_id"] == MACHINE and info["challenge_signature"]
        assert info["encryption_public_key"] == self.keys[0] and len(self.keys) == 1
        assert [w["canonical_path"] for w in info["workspaces"]] == [str(self.repo)]
        return info, replies

    def ask(self, **command):
        self.ws.send(json.dumps(dict(type="command", command=command)))

    def core(self, **command):
        self.ws.send(json.dumps(dict(type="runtime", frame=dict(type="core_command", command=command))))

    def answer(self, name):
        found = events.get(timeout=20)
        assert found["request_id"] == name, found
        return found

    def snapshot(self, sid):
        return [f["worker"] for f in frames if f["type"] == "snapshot" and f["worker"]["session_id"] == sid][-1]

    def ended(self, turn):
        return {(f["worker_epoch"], f["runtime_seq"]) for f in frames if f["type"] == "worker_event"
                and f["event"]["event"] == "turn_ended" and f["event"]["turn_id"] == turn}

    def prompts(self):
        path = self.root / "prompts"
        return path.read_text().splitlines() if path.exists() else []


def refusals(life):
    bad = life.wanted.copy()
    bad[4] = "0" * 64
    assert "not the approved one" in life.operator(*bad)
    assert "registration code" in life.operator(*life.wanted)
    for folder in (life.home, life.root, life.home / "alias", life.home / "plain"):
        try:
            answer = life.operator(*life.wanted[:-1], str(folder), token=TOKEN)
        except ValueError:
            continue
        raise AssertionError((folder, answer))
    assert not life.base.exists() and not life.laptop.loaded()
    passed("wrong package, missing code and whole home directory refused; nothing written")


def enrolled(life):
    assert life.operator(*life.wanted, token=TOKEN) == 0
    info, replies = life.line()
    assert info.get("browser") is None
    assert not (life.base / "config/enroll.once").exists()
    assert not life.laptop.workers(), life.laptop.processes()
    life.ask(command="browser", request_id="query",
             browser=dict(kind="query", account_id="11111111-1111-4111-8111-111111111111"))
    answer = replies.get(timeout=10)
    assert answer["accepted"] is False and answer["detail"] == "browser disabled"
    life.ask(command="adapter_request", request_id="outside", adapter="workspace",
             payload=dict(session_id="n-outside", root=str(life.home)))
    answer = life.answer("outside")
    assert not answer["accepted"] and "not an advertised Machine root" in answer["detail"], answer
    life.ws.close()
    life.line()
    passed("install, registration, reconnect; only the listed project is offered")


def sleeping(life):
    """One prompt runs over the sleep, a second one is sent during it."""
    sid = "n-scripted"
    life.ask(command="adapter_request", request_id="tree", adapter="workspace",
             payload=dict(session_id=sid, root=str(life.repo)))
    answer = life.answer("tree")
    assert answer["accepted"], answer
    made = [p for p in (life.base / "worktrees").rglob(".git") if p.is_file()]
    assert len(made) == 1, (answer, made)
    tree = made[0].parent
    generation = (life.binary.parent / "worker-generation").read_text().strip()
    life.core(command="ensure_session", session=dict(
        session_id=sid, provider="codex", cwd=str(tree), generation=generation))
    until(lambda: (life.root / "ready").exists() and (life.root / "ready").read_text() == str(tree),
          "no ACP session in the worktree")
    life.worker, life.adapter = map(int, (life.root / "started").read_text().split())
    until(lambda: life.snapshot(sid)["state"] in ("ready", "running", "idle"), "worker not ready")
    life.epoch = life.snapshot(sid)["worker_epoch"]

    def prompt(number):
        life.core(command="prompt", session_id=sid, command_id="c-%d" % number, turn_id="t-%d" % number,
                  content=[dict(type="text", text="question %d" % number)], cmid="m-%d" % number,
                  expected_worker_epoch=life.epoch)

    prompt(1)
    until(lambda: len(life.prompts()) == 1, "first prompt not delivered")
    resident = life.laptop.pid()
    asleep = [resident, life.worker, life.adapter]
    for pid in asleep:
        os.kill(pid, signal.SIGSTOP)
    life.road.cut()
    (life.root / "finish").touch()
    prompt(2)  # lost on the dead line, as the service has not noticed yet
    time.sleep(50)  # longer than the worker heartbeat limit
    for pid in asleep:
        os.kill(pid, signal.SIGCONT)
    woke = time.monotonic()
    life.line(90)
    print("back on line after %.0f s" % (time.monotonic() - woke), flush=True)
    assert life.laptop.pid() == resident and alive(life.worker) and alive(life.adapter)
    life.ws.send(json.dumps(dict(type="runtime", frame=dict(
        type="replay", session_id=sid, worker_epoch=life.epoch, after_runtime_seq=0))))
    prompt(1)  # the service cannot know whether these two arrived
    prompt(2)
    until(lambda: life.ended("t-1") and life.ended("t-2"), "turns did not end after waking", 40)
    prompt(2)
    time.sleep(3)
    assert [json.loads(p)[0]["text"] for p in life.prompts()] == ["question 1", "question 2"], life.prompts()
    assert len(life.ended("t-1")) == len(life.ended("t-2")) == 1
    assert life.snapshot(sid)["worker_epoch"] == life.epoch
    passed("sleep and wake: same session, both prompts ran exactly once, answers arrived")


def shared_login(life):
    key = signing_key(life.root / "service-key")
    login = dict(token="invented-" + secrets.token_hex(8))

    def give(name, **change):
        envelope = sealed(key, life.keys[0], change.pop("generation", 1), change.pop("action", "apply"), login)
        life.ask(command="apply_provider_auth", request_id=name, envelope=dict(envelope, **change))
        return life.answer(name)

    answer = give("forged", auth_generation=7)
    assert answer["replica_state"] == "failed", answer
    answer = give("first")
    assert answer["replica_state"] == "current" and answer["account_id"] == ACCOUNT, answer
    assert answer["materialization_state"] == "not_installed", answer
    files = [p for p in (life.base / "state").rglob("*") if p.is_file()]
    assert not any(login["token"].encode() in p.read_bytes() for p in files), "login stored in the clear"
    assert any(p.name == "replica-current.json" and ACCOUNT in str(p) for p in files)
    other = signing_key(life.root / "other-key")
    envelope = sealed(other, life.keys[0], 2, "apply", login)
    life.ask(command="apply_provider_auth", request_id="stranger", envelope=envelope)
    answer = life.answer("stranger")
    assert answer["replica_state"] == "failed", answer
    life.give = give
    passed("shared sign-in opened and kept sealed; forged and foreign ones refused")


def crash(life):
    before = life.laptop.pid()
    sockets = [life.base / "run" / n for n in ("broker", "usage")]
    os.kill(before, signal.SIGKILL)
    until(lambda: not alive(before), "resident survived")
    assert all(s.is_socket() for s in sockets), "expected stale names"
    # The Machine alone refuses them: without the launcher it stays away forever.
    args = (life.base / "matrix-next-machine").read_text()
    assert 'rm -- "$socket"' in args
    control = life.root / "control"
    for name in ("state", "trees"):
        (control / name).mkdir(parents=True)
    done = subprocess.run([str(life.binary), "--no-browser", "--spawn-mode", "direct", "--service-id", SERVICE,
                           "--machine-id", "control", "--controller-url", life.road.url,
                           "--worker-command", "/usr/bin/false", "--desired-generation", "control",
                           "--state-dir", str(control / "state"), "--worktree-root", str(control / "trees"),
                           "--socket", str(sockets[0]), "--provider-usage-socket", str(control / "usage")],
                          text=True, capture_output=True, timeout=10)
    assert done.returncode and "already occupied" in done.stderr + done.stdout, done
    life.line(60)
    assert life.laptop.pid() not in (None, before)
    kept = alive(life.worker)
    time.sleep(2)
    assert len(life.prompts()) == 2, "a prompt ran again"
    passed("crash: launchd brought it back over stale sockets; worker kept:", kept)
    answer = life.give("wipe", generation=2, action="wipe")
    assert answer["replica_state"] == "current", answer
    passed("sign-in survived the restart and was wiped")


def stopped(life):
    sid = "n-scripted"
    life.core(command="stop_session", session_id=sid, command_id="finish")
    until(lambda: any(f["type"] == "command_ack" and f["command_id"] == "finish" for f in frames), "no stop ack")
    until(lambda: not alive(life.worker) and not alive(life.adapter), "worker or adapter survived Stop")
    until(lambda: not life.laptop.workers(), "worker left")
    passed("session stopped, worker and its program gone")


def updated(life):
    newer = life.root / "newer"
    shutil.copytree(life.binary.parent, newer)
    job = newer / "template.plist"
    job.write_bytes(job.read_bytes() + b"\n")
    names = ["matrix-acp-worker", "next-machine-copy", "template.plist", "worker-generation"]
    sums = "".join("%s  %s\n" % (hashlib.sha256((newer / n).read_bytes()).hexdigest(), n) for n in names)
    (newer / "SHA256SUMS").write_text(sums)
    args = life.wanted.copy()
    args[2], args[4] = str(newer), hashlib.sha256(sums.encode()).hexdigest()
    first = life.laptop.program()
    assert life.operator(*args) == 0
    life.line()
    assert life.laptop.program() == args[4][:20] != first and life.laptop.program("previous") == first
    assert life.operator("previous") == 0
    life.line()
    assert life.laptop.program() == first
    passed("update and return to the earlier program, same registration")


def plugin(life):
    source, copy = life.root / "plugins", life.root / "copied"
    release = source / "codex/generations/abc/content"
    release.mkdir(parents=True)
    (release / "program").write_text("same bytes")
    (source / "codex/active").symlink_to("generations/abc")
    (source / "trust").mkdir()
    (source / "trust/publisher.pub").write_text("key")
    for _ in range(2):  # again after an interrupted install
        projects.copy_codex(source, copy)
    assert (copy / "codex/active/content/program").read_text() == "same bytes"
    assert [p.name for p in (copy / "trust").iterdir()] == ["publisher.pub"]
    passed("signed Codex release copied from the connection in use, without its logins")


def gone(life):
    assert life.operator("check") == 0
    assert life.operator("off") == 0
    assert not life.laptop.loaded() and not life.laptop.plist.exists() and not life.laptop.processes()
    assert (life.base / "state/machine-id").read_text().strip() == MACHINE
    assert life.operator("start") == 0
    life.line()
    assert life.operator("off") == 0 and not life.laptop.processes()
    passed("way back leaves no process and keeps the registration; start needs no new code")


def check(root, binary):
    home = root / "home"
    repo = home / "repo"
    (home / "plain").mkdir(parents=True)
    repo.mkdir()
    (home / "alias").symlink_to(repo)
    git = ["git", "-C", str(repo), "-c", "user.name=t", "-c", "user.email=t@localhost"]
    for words in (["init", "-q", "-b", "main"], ["commit", "-q", "--allow-empty", "-m", "first"]):
        subprocess.run(git + words, check=True)
    os.environ["HOME"] = str(home)
    guest.connections = queue.Queue()
    road = Road()
    register = HTTPServer(("127.0.0.1", 0), Register)
    register.keys = []
    threading.Thread(target=register.serve_forever, daemon=True).start()
    life = Life(root, binary, road, register.keys)
    legacy = root / "legacy.plist"
    legacy.write_bytes(plistlib.dumps(dict(
        Label=LEGACY, ProgramArguments=["/bin/sleep", "3600"], RunAtLoad=True)))
    domain = life.laptop.domain
    print("launchd domain", domain.split("/")[0], flush=True)
    subprocess.run(["launchctl", "bootstrap", domain, str(legacy)], check=True)
    try:
        other = life.laptop.neighbours()[LEGACY]
        assert other != "-"
        with serve(controller, "127.0.0.1", 0, ping_interval=None, close_timeout=2) as server:
            road.ports = {True: register.server_port, False: server.socket.getsockname()[1]}
            threading.Thread(target=server.serve_forever, daemon=True).start()
            for step in (refusals, enrolled, sleeping, shared_login, crash, stopped, updated, plugin, gone):
                step(life)
            server.shutdown()
        peers = [int(p.name[5:]) for p in root.glob("peer-*")]
        until(lambda: not any(map(alive, peers)), "ACP negotiation child survived")
        assert life.laptop.neighbours()[LEGACY] == other
        passed("no leftover process; the connection in use kept its process throughout")
    except BaseException:
        log = life.base / "logs/machine.log"
        if log.exists():
            print("--- machine log\n" + log.read_text()[-4000:], flush=True)
        raise
    finally:
        for name in (projects.LABEL, LEGACY):
            subprocess.run(["launchctl", "bootout", domain + "/" + name], capture_output=True)
        for path in root.glob("peer-*"):
            if alive(int(path.name[5:])):
                os.kill(int(path.name[5:]), signal.SIGKILL)
        for pid in life.laptop.processes():
            os.kill(pid, signal.SIGKILL)


if __name__ == "__main__":
    if not __debug__ or platform.system() != "Darwin" or platform.machine() != "arm64":
        raise SystemExit("requires an arm64 Mac sandbox with assertions")
    os.umask(0o077)
    with tempfile.TemporaryDirectory(dir="/private/tmp", prefix="mac-") as temp:
        check(Path(temp).resolve(), Path(sys.argv[1]).resolve(strict=True))
    passed("whole life of the laptop's Machine")

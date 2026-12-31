"""Loopback-only registration in a disposable mac-matrix sandbox. Real staged worker, scripted ACP peer, no account."""
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import platform
import plistlib
import queue
import secrets
import subprocess
import sys
import tempfile
import time
import threading

sys.path.insert(0, sys.argv[2])  # verified pure Python wheel
from websockets.sync.server import serve

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE))
import projects
import guest  # existing Machine guest challenge, welcome and runtime controller

SERVICE = "svc-" + "3" * 32
MACHINE = "fixture-mac"
TOKEN = secrets.token_hex(32)


class Register(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        assert self.path == "/api/machine/enroll"
        size = int(self.headers["Content-Length"])
        assert 0 < size < 8192
        req = json.loads(self.rfile.read(size))
        assert req["token"] == TOKEN and req["public_key"] and req["encryption_public_key"]
        self.server.key = req["encryption_public_key"]
        data = json.dumps(dict(service_id=SERVICE, machine_id=MACHINE, fingerprint="fixture")).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def agent(root, binary, endpoint, token):
    template = binary.parent / "template.plist"
    job = plistlib.loads(template.read_bytes())
    job["Label"] += "." + SERVICE
    job["ProgramArguments"] = [
        str(binary), "--no-browser", "--spawn-mode", "direct", "--max-sessions", "1",
        "--service-id", SERVICE, "--machine-id", MACHINE, "--controller-url", endpoint,
        "--worker-command", str(binary.parent / "matrix-acp-worker"),
        "--desired-generation", (binary.parent / "worker-generation").read_text().strip(),
        "--workspace-config", str(root / "projects.json"),
        "--state-dir", str(root / "state"), "--worktree-root", str(root / "worktrees"),
        "--socket", str(root / "broker"), "--provider-usage-socket", str(root / "usage"),
        "--enrollment-token-file", str(token),
    ]
    plist = root / (job["Label"] + ".plist")
    plist.write_bytes(plistlib.dumps(job))
    subprocess.run(["plutil", "-lint", str(plist)], check=True)
    # Execute the rendered arguments without loading any job into launchd.
    return plistlib.loads(plist.read_bytes())["ProgramArguments"]


def fixture(root):
    adapter = root / "npx"
    adapter.write_text("#!" + sys.executable + " -I\n" + r"""
import json, os, sys
from pathlib import Path
folder = Path(__file__).parent
# Negotiation can use a separate process. Only session/new counts as a start.
(folder / ("peer-" + str(os.getpid()))).touch()
def started():
    with (folder / "started").open("x") as log:
        print(os.getppid(), os.getpid(), file=log)
for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    method = request["method"]
    if method == "initialize":
        result = {"protocolVersion": 1, "agentCapabilities": {}}
    elif method == "session/new":
        started()
        result = {"sessionId": "fixture-thread"}
        (folder / "ready").write_text(request["params"]["cwd"])
    else:
        raise RuntimeError("unexpected ACP request " + method)
    print(json.dumps({"jsonrpc":"2.0", "id":request["id"], "result":result}), flush=True)
""")
    adapter.chmod(0o700)
    return dict(HOME=str(root / "home"), PATH=str(root) + ":/usr/bin:/bin",
                TMPDIR=str(root), COWBOY_ACP_CODEX_CMD=str(adapter))


def alive(pid):
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False


def until(test, detail):
    limit = time.monotonic() + 15
    while not test():
        if time.monotonic() >= limit:
            raise AssertionError(detail)
        time.sleep(.1)


def exercise(root, repo, binary, ws, events):
    outside = root / "outside"
    outside.mkdir()
    ws.send(json.dumps(dict(type="command", command=dict(
        command="adapter_request", request_id="outside", adapter="workspace",
        payload=dict(session_id="n-outside", root=str(outside))))))
    answer = events.get(timeout=10)
    assert answer["request_id"] == "outside" and not answer["accepted"], answer
    assert "not an advertised Machine root" in answer["detail"], answer
    assert not (root / "started").exists()
    print("PASS Machine refused unlisted project", flush=True)

    def core(**cmd):
        ws.send(json.dumps(dict(type="runtime", frame=dict(type="core_command", command=cmd))))

    sid = "n-scripted"
    generation = (binary.parent / "worker-generation").read_text().strip()
    core(command="ensure_session", session=dict(session_id=sid, provider="codex",
                                               cwd=str(repo), generation=generation))
    until(lambda: (root / "ready").exists() and (root / "ready").read_text() == str(repo),
          "no ACP session in selected project")
    worker, adapter = map(int, (root / "started").read_text().split())
    assert alive(worker) and alive(adapter)
    command = subprocess.check_output(["/bin/ps", "-ww", "-p", str(worker), "-o", "command="], text=True)
    assert str(binary.parent / "matrix-acp-worker") in command and sid in command
    core(command="stop_session", session_id=sid, command_id="finish-fixture")
    ack = stop_results.get(timeout=12)
    assert ack["session_id"] == sid and ack["accepted"], ack.get("reason")
    until(lambda: not alive(worker) and not alive(adapter), "worker or adapter survived Stop")
    print("PASS staged worker and scripted ACP started and exited", flush=True)


def controller(ws):
    class Observe:
        def __getattr__(self, name):
            return getattr(ws, name)

        def __iter__(self):
            for raw in ws:
                data = json.loads(raw)
                event = data.get("event", {})
                if event.get("event") == "adapter_response":
                    adapter_events.put(event)
                if data.get("type") == "runtime":
                    frame = data["frame"]
                    if frame.get("type") == "command_ack" and frame.get("command_id") == "finish-fixture":
                        stop_results.put(frame)
                    worker = frame.get("worker", {})
                    print("runtime", frame.get("type"), worker.get("state"),
                          worker.get("exit_detail"), frame.get("reason"), flush=True)
                yield raw

    guest.controller(Observe())


adapter_events = queue.Queue()
stop_results = queue.Queue()


def check(root, binary):
    for name in ("state", "worktrees", "home"):
        (root / name).mkdir(mode=0o700)
    home = root / "home"
    repo = home / "repo"
    repo.mkdir()
    alias = home / "alias"
    alias.symlink_to(repo)
    old = dict(version=1, workspaces=["old=" + str(p) for p in (home, repo, alias)])
    assert len(projects.document(old, [str(repo)], home)["workspaces"]) == 1
    for denied in (home, alias, root):
        try:
            projects.document(old, [str(denied)], home)
        except ValueError:
            continue
        raise AssertionError("non-project root accepted")
    (root / "projects.json").write_text(json.dumps(projects.document(old, [str(repo)], home)))
    token = root / "enroll.once"
    token.write_text(TOKEN)
    guest.connections = queue.Queue()
    with HTTPServer(("127.0.0.1", 0), Register) as http:
        endpoint = "http://127.0.0.1:" + str(http.server_port)
        args = agent(root, binary, endpoint, token)
        env = fixture(root)
        proc = subprocess.Popen(args, env=env, cwd=root, stdin=subprocess.DEVNULL)
        try:
            http.timeout = 20
            http.handle_request()
            assert getattr(http, "key", None), "no enrollment"
            with serve(controller, sock=http.socket.dup(), ping_interval=None) as server:
                thread = threading.Thread(target=server.serve_forever, daemon=True)
                thread.start()
                try:
                    info, ws, replies = guest.connections.get(timeout=20)
                    assert info["machine_id"] == MACHINE
                    assert info["encryption_public_key"] == http.key
                    assert info["challenge_signature"] and info.get("browser") is None
                    assert [w["canonical_path"] for w in info["workspaces"]] == [str(repo)]
                    assert not token.exists() and (root / "state/machine-id").read_text().strip() == MACHINE
                    ws.send(json.dumps(dict(type="command", command=dict(
                        command="browser", request_id="query",
                        browser=dict(kind="query", account_id="11111111-1111-4111-8111-111111111111")))))
                    answer = replies.get(timeout=10)
                    assert answer["request_id"] == "query" and answer["accepted"] is False
                    assert answer["detail"] == "browser disabled"
                    # A transport drop models the link loss during sleep, not a reboot.
                    ws.close()
                    back, second, _ = guest.connections.get(timeout=25)
                    assert second is not ws and back["machine_id"] == MACHINE
                    assert back["encryption_public_key"] == http.key
                    assert back["challenge_signature"] and proc.poll() is None
                    assert not token.exists() and back["workspaces"] == info["workspaces"]
                    print("PASS enrollment and reconnect with one project", flush=True)
                    exercise(root, repo, binary, second, adapter_events)
                    second.close()
                finally:
                    server.shutdown()
                    thread.join(timeout=5)
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()
            assert not alive(proc.pid)
            if (root / "started").exists():
                assert not any(alive(int(p)) for p in (root / "started").read_text().split())
            peers = [int(p.name[5:]) for p in root.glob("peer-*")]
            until(lambda: not any(map(alive, peers)), "ACP negotiation child survived")
            print("PASS test processes gone, ACP peers:", len(peers), flush=True)


if __name__ == "__main__":
    if not __debug__ or platform.system() != "Darwin" or platform.machine() != "arm64":
        raise SystemExit("requires an arm64 Mac sandbox with assertions")
    os.umask(0o077)
    with tempfile.TemporaryDirectory(dir="/private/tmp", prefix="mac-") as temp:
        check(Path(temp).resolve(), Path(sys.argv[1]).resolve(strict=True))
    print("PASS enrollment, Machine hello, consumed token and disabled browser")

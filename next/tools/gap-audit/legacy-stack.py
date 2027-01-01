#!/usr/bin/env python3
"""A legacy Controller and Machine with the scripted agent, on loopback only.

usage: legacy-stack.py INPUTS.json WEB_ROOT STATE
INPUTS names controller, machine, worker and pack. Run it with `isolated.sh`,
which gives it its own network, /tmp and /run/user. It writes STATE/ready with
the address and the sign-in, and ends when STATE/stop appears.
"""
import base64
import hashlib
import http.client
import http.server
import json
import os
from pathlib import Path
import shutil
import signal
import socket
import subprocess
import sys
import threading
import time

PROVIDER = "deepseek-harness"
PASSWORD = "Fixture-correct-Horse-2026!"


def require(value, message):
    if not value:
        raise RuntimeError(message)


def wait(check, label, seconds=90):
    until = time.monotonic() + seconds
    last = None
    while time.monotonic() < until:
        try:
            result = check()
            if result:
                return result
        except (OSError, ValueError, RuntimeError, KeyError) as error:
            last = error
        time.sleep(0.2)
    raise RuntimeError(f"{label} timed out ({last})")


class Line:
    """The line from the Machine to the Controller. It can be cut and joined."""

    def __init__(self, port):
        self.port, self.cut, self.pairs = port, False, []
        self.server = socket.create_server(("127.0.0.1", 0))
        self.own = self.server.getsockname()[1]
        threading.Thread(target=self.accept, daemon=True).start()

    def accept(self):
        while True:
            near, _ = self.server.accept()
            if self.cut:
                near.close()
                continue
            try:
                far = socket.create_connection(("127.0.0.1", self.port))
            except OSError:
                near.close()
                continue
            self.pairs += [near, far]
            for a, b in ((near, far), (far, near)):
                threading.Thread(target=self.pump, args=(a, b), daemon=True).start()

    def pump(self, a, b):
        try:
            while data := a.recv(65536):
                b.sendall(data)
        except OSError:
            pass
        for side in (a, b):
            try:
                side.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass

    def drop(self, cut):
        self.cut = cut
        if cut:
            for side in self.pairs:
                try:
                    side.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass
            self.pairs = []


def main():
    inputs = json.loads(Path(sys.argv[1]).read_text())
    web, root = Path(sys.argv[2]).resolve(), Path(sys.argv[3]).resolve()
    require([name for _, name in socket.if_nameindex()] == ["lo"], "use isolated.sh")
    root.mkdir(parents=True, exist_ok=False, mode=0o700)
    home = root / "home"
    home.mkdir(mode=0o700)
    env = {name: os.environ[name] for name in ("PATH", "SSL_CERT_FILE", "NIX_SSL_CERT_FILE") if name in os.environ}
    env.update(HOME=str(home), TMPDIR=str(home), XDG_CONFIG_HOME=str(home / "config"), XDG_CACHE_HOME=str(home / "cache"),
               XDG_DATA_HOME=str(home / "data"), RUST_LOG="info")
    children = []

    def run(*command):
        result = subprocess.run([str(v) for v in command], env=env, stdin=subprocess.DEVNULL, capture_output=True, timeout=120)
        require(result.returncode == 0, "fixture command failed: " + result.stderr.decode()[-1500:])

    def write(path, value):
        path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        path.write_text(json.dumps(value))
        path.chmod(0o600)

    adapter = root / "fixture-agent"
    source_text = Path(__file__).with_name("fake-agent.py").read_text().replace('KINDS = ""', f"KINDS = {os.environ.get('KINDS', '')!r}", 1)
    adapter.write_text(f"#!{sys.executable}\n" + source_text.split("\n", 1)[1])
    adapter.chmod(0o700)
    data = adapter.read_bytes()

    class Artifacts(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            self.send_response(200)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def log_message(self, *_args):
            pass

    artifacts = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Artifacts)
    threading.Thread(target=artifacts.serve_forever, daemon=True).start()
    source = json.loads(Path("plugins/codex/provider.json").read_text())
    source.update(id=PROVIDER, version="1.0.0", publisher="gap-audit", configuration_presets=[
        {"id": "standard", "name": "Standard", "detail": "Small model", "is_default": True, "values": {"model": "small"}}])
    source["runtime"].update(entrypoint="fixture-agent", arguments=[], environment={}, remove_environment=[], remove_environment_prefixes=[],
        dependencies=[{"id": "fixture-agent", "version": "1.0.0", "source": "https://example.invalid/fixture",
                       "integrity": "sha512-" + base64.b64encode(hashlib.sha512(data).digest()).decode(), "private": True}],
        platforms=[{"os": "linux", "architecture": "x86_64", "payload_digest": "", "launch_command": "fixture-agent",
                    "private_components": [{"kind": "provider_adapter", "slot": "fixture", "dependency": "fixture-agent", "command": "fixture-agent"}]}])
    source["runtime"]["behavior"].update(permission="portable_v1", configuration="portable_v1", default_preferences={})
    source["runtime"]["behavior"].pop("execution", None)
    source["runtime"]["required_capabilities"] = [name for name in source["runtime"]["required_capabilities"] if "execution" not in name]
    source["authentication"] = json.loads(Path(f"plugins/{PROVIDER}/provider.json").read_text())["authentication"]
    source["host"] = {"schema_version": 1}
    manifest = json.loads(Path("plugins/codex/plugin.json").read_text())
    manifest.update(id=PROVIDER, version="1.0.0", publisher="gap-audit")
    write(root / "plugin/provider.json", source)
    write(root / "plugin/plugin.json", manifest)
    catalog = root / "catalog"
    catalog.mkdir()
    package = catalog / f"{PROVIDER}.cowboy-plugin"
    release = package.with_suffix(".release.json")
    run(inputs["pack"], "build", root / "plugin", package, "https://example.invalid/fixture.cowboy-plugin")
    write(root / "runtime.json", [{"os": "linux", "architecture": "x86_64", "components": [{
        "kind": "agent_adapter", "slot": "fixture", "dependency": "fixture-agent", "version": "1.0.0", "command": "fixture-agent",
        "artifact_url": f"http://127.0.0.1:{artifacts.server_port}/fixture-agent", "artifact_digest": "sha256:" + hashlib.sha256(data).hexdigest(),
        "artifact_format": "raw", "entrypoint": None, "probe": {"args": ["--version"], "timeout_ms": 5000}}]}])
    run(inputs["pack"], "bind-runtime", package, release, root / "runtime.json")
    run("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", root / "publisher")
    run(inputs["pack"], "sign", package, release, root / "publisher")
    (catalog / "trusted-publishers").mkdir()
    shutil.copyfile(root / "publisher.pub", catalog / "trusted-publishers/gap-audit.pub")
    signed = json.loads(release.read_text())
    project = root / "project"
    (project / "src").mkdir(parents=True)
    (project / "src/main.rs").write_text("fn main() {}\n")
    (project / "README.md").write_text("# Fixture\n\nA small project.\n")
    run("git", "init", "--initial-branch=main", project)
    run("git", "-C", project, "add", ".")
    run("git", "-C", project, "-c", "user.name=Fixture", "-c", "user.email=fixture@invalid", "commit", "-m", "fixture")
    write(root / "security.json", {"schema": "dravengarden.cowboy.core-security/v1", "passkeys": {"namespace_id": "passkey", "source": "fresh"}})
    port = int(os.environ.get("LEGACY_PORT", "8090"))
    inner, origin = f"http://127.0.0.1:{port}", f"https://127.0.0.1:{port + 1}"
    env["COWBOY_PUBLIC_ORIGIN"] = origin
    sys.path.insert(0, "tools")
    from execution_fixture_device import FixtureDevice
    device = FixtureDevice(root, env, port, origin)
    run("openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes", "-days", "2", "-subj", "/CN=fixture",
        "-addext", "subjectAltName=IP:127.0.0.1", "-keyout", root / "key.pem", "-out", root / "cert.pem")
    (root / "Caddyfile").write_text("{\n admin off\n auto_https off\n}\n" + f"{origin} {{\n tls {root}/cert.pem {root}/key.pem\n reverse_proxy 127.0.0.1:{port}\n}}\n")
    cookies = {}

    def call(method, path, body=None):
        client = http.client.HTTPConnection("127.0.0.1", port, timeout=60)
        headers = {"Origin": origin, "Content-Type": "application/json", "X-Forwarded-Proto": "https",
                   "x-cowboy-browser-proof": device.proof(method, path), "Cookie": "; ".join(f"{k}={v}" for k, v in cookies.items())}
        client.request(method, path, None if body is None else json.dumps(body), headers)
        response = client.getresponse()
        text = response.read(8 * 1024 * 1024)
        for key, value in response.getheaders():
            if key.lower() == "set-cookie":
                name, value = value.split(";", 1)[0].split("=", 1)
                cookies[name] = value
        client.close()
        try:
            return response.status, json.loads(text)
        except ValueError:
            return response.status, text.decode(errors="replace")

    made = {}

    def start(name, *command):
        log = (root / f"{name}.log").open("ab")
        child = subprocess.Popen([str(v) for v in command], env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log, start_new_session=True)
        made[name] = (child, command)
        children.append(child)

    def end(name, how=signal.SIGTERM):
        child, command = made[name]
        os.killpg(child.pid, how)
        child.wait(60)
        children.remove(child)
        return command

    line = Line(port)

    config = root / "controller/config/matrix-service.toml"
    config.parent.mkdir(parents=True, exist_ok=True)
    config.write_text("schema = 1\n[accounts]\nnative_claude_sessions = true\n")
    try:
        start("controller", inputs["controller"], "serve", "--bind", f"127.0.0.1:{port}", "--data-dir", root / "controller",
              "--database-url", f"sqlite://{root}/controller/store.sqlite3", "--workspace-root", root, "--web-root", web,
              "--plugin-catalog-dir", catalog, "--core-security-config", root / "security.json", "--product-auth-enabled", "true")
        start("edge", inputs["caddy"], "run", "--adapter", "caddyfile", "--config", root / "Caddyfile")
        wait(lambda: call("GET", "/healthz")[0] == 200, "Controller")
        setup = next((root / "controller").glob("*setup*token*"))
        for path, body in (("setup", {"token": setup.read_text().strip()}), ("register", {"account": "fixture-owner", "password": PASSWORD}),
                           ("login", {"account": "fixture-owner", "password": PASSWORD})):
            status, answer = call("POST", "/api/auth/" + path, body)
            require(status == 200, f"fixture {path} refused: {status} {answer}")
        status, enrollment = call("POST", "/api/machines/enrollment", {"machine_id": "hawk", "display_name": "Hawk"})
        require(status == 200, f"enrollment refused: {status} {enrollment}")
        token = root / "token"
        token.write_text(enrollment["token"])
        token.chmod(0o600)
        state = root / "machine"
        start("machine", inputs["machine"], "--controller-url", f"http://127.0.0.1:{line.own}", "--service-id", (root / "controller/service-id").read_text().strip(),
              "--machine-id", "hawk", "--display-name", "Hawk", "--local", "--state-dir", state, "--socket", state / "broker",
              "--provider-usage-socket", state / "usage", "--workspace-config", state / "absent", "--workspace", f"fixture={project}",
              "--spawn-mode", "direct", "--worker-command", inputs["worker"], "--desired-generation", "gap-audit",
              "--plugin-operation-admission", "--max-sessions", "64", "--enrollment-token-file", token)
        wait(lambda: call("GET", "/api/machines/hawk/deployment-health")[1].get("connected"), "Machine")
        status, answer = call("POST", f"/api/machines/hawk/plugins/{PROVIDER}",
                              {"operation_id": "gap-audit-install", "version": "1.0.0", "digest": signed["artifact_digest"]})
        require(status < 300, f"installation failed: {status} {answer}")
        status, registry = call("GET", "/api/provider-accounts")
        status, account = call("PUT", "/api/provider-accounts", {"operation": "fixture-account", "dataset": registry["dataset"]["dataset_id"],
            "expected_revision": registry["registry"]["revision"], "change": {"type": "create", "provider_id": PROVIDER, "label": "Pika"}})
        require(status == 200, f"account refused: {status} {account}")
        account = account["account_id"]
        status, answer = call("POST", f"/api/provider-accounts/{account}/credentials", {"method": "api-key", "secret": "sk-gap-audit-fixture"})
        require(status < 300, f"credential refused: {status} {answer}")
        def agents():
            rows = call("GET", "/api/agents")[1]["agents"]
            (root / "agents.json").write_text(json.dumps([rows, call("GET", "/api/machines"), call("GET", "/api/plugins")[1].get("providers")], indent=1))
            return rows

        agent = wait(lambda: next((row for row in agents() if row["account_id"] == account and row["usable"]), None), "Agent")
        write(root / "ready", {"origin": origin, "account": "fixture-owner", "password": PASSWORD, "agent": agent["id"],
                               "provider": PROVIDER, "provider_account": account, "cookies": cookies})
        print("ready", origin, flush=True)
        while not (root / "stop").exists():
            time.sleep(0.2)
            line.drop((root / "away").exists()) if line.cut != (root / "away").exists() else None
            if (root / "restart").exists():
                kill = "kill" in (root / "restart").read_text()
                command = end("controller", signal.SIGKILL if kill else signal.SIGTERM)
                time.sleep(8)
                start("controller", *command)
                wait(lambda: call("GET", "/healthz")[0] == 200, "Controller again")
                (root / "restart").unlink()
            if (root / "reboot").exists():
                command = end("machine", signal.SIGKILL)
                subprocess.run(["pkill", "-KILL", "-f", "fixture-agent|matrix-acp-worker|cowboy-acp-worker|execution-host"], check=False)
                time.sleep(5)
                start("machine", *command)
                (root / "reboot").unlink()
    finally:
        for child in reversed(children):
            try:
                os.killpg(child.pid, signal.SIGTERM)
                child.wait(15)
            except (ProcessLookupError, subprocess.TimeoutExpired):
                os.killpg(child.pid, signal.SIGKILL)


if __name__ == "__main__":
    main()

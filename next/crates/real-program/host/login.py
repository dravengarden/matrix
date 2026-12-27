"""Machine-only native profile exchange in a fresh offline guest."""
import base64
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile

from provider import guest_only

URL = "https://auth.openai.com/codex/device"
CODE = "DEMO-ONLY"
MARKER = "offline-fixture-not-a-secret"


def package(source, target, provider="codex"):
    guest_only()
    target.mkdir()
    runtime = target/"runtime"
    runtime.mkdir()
    for name in ("package.cowboy-plugin", "package.cowboy-provider", "plugin-hostbundle.json"):
        shutil.copyfile(source/name, target/name)
    # Every worker command must resolve inside its exact generation.
    for name in ("host", "runtime/acp_runtime-node", "runtime/provider_adapter-"+provider):
        if provider == "antigravity":
            shutil.copytree(source/name, target/name)
        else:
            (target/name).symlink_to(source/name)
    if provider == "antigravity":
        proxy = "provider_adapter-antigravity-proxy"
        shutil.copytree(source/"runtime"/proxy, runtime/proxy)
    release = json.loads((source/"plugin-release.json").read_bytes())
    assert release["plugin_id"] == provider
    release.update(signature="", artifact_url="https://fixture.invalid/test.cowboy-plugin")
    artifacts = release["runtime_artifacts"]
    platform, = [p for p in artifacts if p["os"] == "linux" and p["architecture"] == "x86_64"]
    cli, = [c for c in platform["components"] if c["command"] == provider]
    meta = json.loads((source/"runtime/metadata.json").read_bytes())
    command = meta["commands"][provider]
    exe = target/command["executable"]
    archive = target/command["artifact"]
    assert exe == runtime/f"provider_cli-{provider}/content"/cli["entrypoint"]
    assert archive == runtime/f"provider_cli-{provider}/artifact.tar.gz"
    exe.parent.mkdir(parents=True)
    # Same shape as native_identity.rs's fresh subscription test.
    identity = {"sub":"fixture", "https://api.openai.com/auth":{
        "chatgpt_user_id":"fixture-user", "chatgpt_account_id":"fixture-space"}}
    payload = base64.urlsafe_b64encode(json.dumps(identity).encode()).decode().rstrip("=")
    data = dict(auth_mode="chatgpt", tokens=dict(id_token="e30."+payload+".test",
                account_id="fixture-space", access_token=MARKER, refresh_token="unused"))
    exe.write_text(f"""#!{sys.executable}
import sys, time
from pathlib import Path
assert sys.argv[1:] == ["login", "--device-auth"]
directory = Path.home()/".codex"
directory.mkdir(exist_ok=True)
(directory/"began").touch(exist_ok=False)
print("{URL} {CODE}", flush=True)
time.sleep(1)
(directory/"auth.json").write_text({json.dumps(data)!r})
""")
    if provider == "antigravity":
        exe.write_text(f"""#!{sys.executable}
import sys
from pathlib import Path
assert sys.argv[1:] == ["acp", "--login", "--disable-telemetry"]
directory = Path.home()/".gemini/antigravity-cli"
directory.mkdir(parents=True, exist_ok=True)
(directory/"began").touch(exist_ok=False)
print("https://accounts.google.com/o/oauth2/auth?state=offline", flush=True)
assert input() == "synthetic-response"
(directory/"antigravity-oauth-token").write_text("{{}}")
""")
    exe.chmod(0o700)
    with tarfile.open(archive, "w:gz") as output:
        output.add(exe, arcname=cli["entrypoint"])
    digest = "sha256:"+hashlib.sha256(archive.read_bytes()).hexdigest()
    cli.update(artifact_digest=digest, artifact_url=f"https://fixture.invalid/{provider}.tar.gz")
    command["artifact_digest"] = digest
    (runtime/"metadata.json").write_text(json.dumps(meta))
    # PluginRelease::{computed_artifact_digest,proof} at 68e580ad7ad.
    # The unmodified Machine validates the package and the disposable signature.
    identity = {key: value for key, value in release.items()
                if key not in ("signature", "artifact_digest", "artifact_url")}
    canonical = json.dumps(identity, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
    release["artifact_digest"] = "sha256:"+hashlib.sha256(canonical.encode()).hexdigest()
    namespace = "cowboy-plugin-release-v1"
    fields = ("plugin_id", "plugin_version", "package_digest", "artifact_digest",
              "publisher", "contract_fingerprint", "component_release")
    proof = (namespace+"\n").encode()
    for name in fields:
        value = release[name].encode()
        proof += str(len(value)).encode()+b":"+value+b"\n"
    private = target.parent/"disposable"
    subprocess.run(["ssh-keygen","-q","-t","ed25519","-N","","-f",private], check=True)
    private.with_suffix(".pub").rename(target/"publisher.pub")
    try:
        signature = subprocess.check_output(
            ["ssh-keygen","-q","-Y","sign","-f",private,"-n",namespace], input=proof)
    finally:
        private.unlink()
    release["signature"] = base64.b64encode(signature).decode()
    (target/"plugin-release.json").write_text(json.dumps(release))
    return target


def exercise(installed, base, source):
    class Login(installed):
        def native_profile(self):
            self.frames = []
            self.receipts = []
            self.challenges = []
            self.observed = []

        def machine_only(self, packet):
            # Test the Machine independently while the host login API is pending.
            event = packet.get("event", {})
            kind = event.get("event", "")
            if kind == "login_challenge":
                assert event["verification_url"] == URL and event["user_code"] == CODE
                self.challenges.append(event["request_id"])
            elif kind == "native_profile_completed":
                self.receipts.append(event["profile"])
            elif kind == "native_profile_observed":
                assert event["request_id"] == "lookup"
                self.observed.append(event["profile"])
            elif kind == "login_state":
                detail = event.get("detail") or ""
                stages = ("preparation", "preflight", "cgroup", "containment", "spawn", "command",
                          "admission", "complete", "interrupted", "busy", "identity", "start",
                          "running", "failed", "reserved", "unavailable", "exit", "account")
                print("phase", event["state"], [s for s in stages if s in detail], file=sys.stderr)
                assert event["request_id"] == "login-1" and event["provider"] == "codex"
                assert event["state"] == "pending", "native login rejected"
            elif not kind.startswith("login_"):
                return False
            self.frames.append(kind)
            print("Machine", kind, file=sys.stderr)
            return True

        def story(self):
            plugin, = [p for p in self.inventory if p["plugin_id"] == "codex"]
            assert plugin["state"] == "active" and plugin["generation_digest"] == self.digest
            spec = dict(generation=1, method="chatgpt-subscription",
                        provider_version=self.release["plugin_version"], generation_digest=self.digest)
            def command(name, request, **values):
                self.ws.send(json.dumps(dict(type="command", command=dict(
                    command=name, request_id=request, provider="codex", account_id=self.account, **values))))
            command("begin_native_login", "login-1", spec=spec)
            self.wait_for(lambda: self.receipts)
            assert self.challenges == ["login-1"]
            receipt, = self.receipts
            assert all(receipt[key] == value for key, value in spec.items())
            assert receipt["request_id"] == "login-1" and receipt["account_id"] == self.account
            assert receipt["provider_id"] == "codex"
            assert all(word not in json.dumps(receipt) for word in (MARKER, URL, CODE))
            command("query_native_profile", "lookup", generation=1, login_request_id="login-1")
            self.wait_for(lambda: self.observed)
            assert self.observed == [receipt]
            assert self.frames == ["login_state", "login_challenge", "native_profile_completed",
                                   "login_state", "native_profile_observed"]
            for file in self.path.parent.glob(self.path.name+"*"):
                contents = file.read_bytes()
                assert not any(value.encode() in contents for value in (MARKER, URL, CODE))
            assert not self.writes and not (self.root/"worker-pids").exists()

    trial = Login(base/"codex", None, False, "normal")
    trial.account = "11111111-1111-4111-8111-111111111111"
    trial.provider = "codex"
    trial.content = package(source, base/"test-package")
    trial.run()

"""Use the Machine's actual package verifier in an offline guest."""
import hashlib
import json
import os
import secrets
import shutil
import subprocess
import time
from pathlib import Path
import sys
import traceback

sys.path.insert(0, "/etc")
from guest import BASE, Host, guest_only
from story import check_frame


class Observation:
    prefix = "matrix.egress_facts.v1:"

    def __init__(self, trial):
        self.trial = trial
        self.nonce = None
        self.epoch = None
        self.peer = trial.ws

    def challenge(self, peer):
        assert self.epoch and not self.nonce
        self.nonce = secrets.token_hex(16)
        peer.ping((self.prefix + self.nonce).encode())

    def consume(self, raw):
        if not raw.startswith(self.prefix):
            packet = json.loads(raw)
            if packet["type"] == "hello":
                self.epoch = packet["hello"]["challenge_id"]
            return False
        assert self.nonce and raw != self.prefix, "Machine invalidated floor"
        reply = json.loads(raw[len(self.prefix):])
        assert reply["challenge"] == self.nonce
        facts = reply["facts"]
        proof = json.dumps([self.prefix, self.epoch, self.nonce, facts], separators=(",", ":"))
        allowed = self.trial.root/"allowed"
        key = (self.trial.root/"state/identity_ed25519.pub").read_text()
        allowed.write_text("fixture " + key)
        signature = self.trial.root/"observation.sig"
        signature.write_text(reply["signature"])
        subprocess.run(["ssh-keygen", "-Y", "verify", "-f", allowed, "-I", "fixture",
                        "-n", "cowboy-machine-v1", "-s", signature], input=proof.encode(), check=True)
        assert facts["floor_file_digest"] == hashlib.sha256(Path("/etc/guest-floor").read_bytes()).hexdigest()
        assert facts["authorized"] == dict(google=True, anthropic=False)
        assert facts["ipv4_egress"] == "192.0.2.10"
        assert not facts["global_ipv6_route"]
        assert facts["boot_id"] == Path("/proc/sys/kernel/random/boot_id").read_text().strip()
        assert facts["confinement_capable"] and abs(time.time()*1000-facts["observed_at_ms"]) < 10000
        self.nonce = None
        assert self.peer is self.trial.ws
        self.trial.observed = self
        print("verified fresh signed Machine observation", file=sys.stderr)
        return True


class Installed(Host):
    def setup(self):
        super().setup()
        release = json.loads((self.content/"plugin-release.json").read_bytes())
        assert release["plugin_id"] == self.provider
        self.release = release
        path = self.root/"config"
        config = json.loads(path.read_text())
        config["account"].update(provider_version=release["plugin_version"],
                                 provider_generation_digest=self.digest,
                                 provider_account_id=self.account)
        path.write_text(json.dumps(config))
        package = self.root/"state/plugins"/self.provider
        generation = Path("generations")/self.digest.removeprefix("sha256:")
        (package/generation).mkdir(parents=True)
        (package/generation/"content").symlink_to(self.content)
        (package/"active").symlink_to(generation)
        print("installed",self.provider,release["plugin_version"],self.digest,file=sys.stderr)

        if self.mode == "normal":
            self.native_profile()
            if self.provider == "antigravity":
                self.machine_options = ("--machine-floor", "/etc/guest-floor")
                for name in ("identity_ed25519", "identity_ed25519.pub"):
                    shutil.copy(Path("/run/fixture-identity")/name, self.root/"state"/name)
                self.floor = lambda: Observation(self)
                self.observed = None

    def connect(self):
        super().connect()
        if self.floor:
            # Deliberately replace the authenticated connection. A witness
            # on the first socket must never count for the second.
            self.wait_for(lambda: self.observed and self.observed.peer is self.ws)
            first = self.observed
            first.peer.close()
            self.wait_for(lambda: self.ws is not first.peer and self.observed.peer is self.ws, 30)
            assert first.epoch != self.observed.epoch
            super().connect()

    def native_profile(self):
        # Based on machine_plugins/native_profile.rs tests::ready at 68e580ad7ad.
        # Synthetic metadata only. No secret or live profile.
        manifest = json.loads((self.content/"package.cowboy-provider").read_bytes())["manifest"]
        assert manifest["id"] == self.provider
        native = (self.root/"state/provider-auth/accounts"/self.account/
                  "providers"/self.provider/"native")
        directory = native/"generations/1"
        directory.mkdir(parents=True)
        home = native if self.provider == "antigravity" else directory
        (home/"home").mkdir(mode=0o700)
        for credential in manifest["authentication"]["credential_files"]:
            relative = Path(credential["relative_path"])
            assert not relative.is_absolute() and ".." not in relative.parts
            path = home/"home"/relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("{}")
        identity = dict(authority="fixture", subject="personal", tenant=None)
        profile = dict(schema=1, account=self.account, provider=self.provider,
                       generation=1, request="login-1", identity=identity,
                       contract=manifest["compatibility"]["auth_contract_fingerprint"],
                       version=manifest["version"], digest=self.digest,
                       method="chatgpt-subscription" if self.provider == "codex" else "google-subscription",
                       leader_exited=True, process_tree_exited=True, login_succeeded=True)
        (native/"identity.json").write_text(json.dumps(identity))
        (directory/"profile.json").write_text(json.dumps(profile))

    @property
    def digest(self):
        return self.release["artifact_digest"]

    def queued(self):
        super().queued()
        (self.root/"queued").touch()

    def verify_calls(self):
        pids = (self.root/"worker-pids").read_text().splitlines()
        assert len(pids) == 1 and pids[0].isdigit(), pids
        executable = Path("/proc")/pids[0]/"exe"
        assert executable.samefile("/etc/release-worker")
        assert executable.samefile(self.snapshot["executable"])
        events = self.state["events"]
        assert "ready" not in self.events()
        assert self.events()[:5] == ["update", "agent_session_id", "update", "config_options", "status"]
        assert events[0]["update"]["sessionUpdate"] == "cowboy_delivery_capabilities"
        assert events[1]["agent_session_id"] == "guest-thread-" + self.provider
        assert events[2]["update"]["sessionUpdate"] == "cowboy_background_tasks"
        assert events[4]["state"] == "running"
        calls = (self.root/"provider-calls").read_text().splitlines()
        print("release worker", executable.resolve().name, "ACP", calls, file=sys.stderr)
        assert calls[:3] == ["initialize", "initialize", "session/new"]
        self.check_acp(calls)

    def check_acp(self, calls):
        assert calls[3:] == [w.split()[0] for w in self.writes[1:]], calls

    def story(self):
        plugin, = [p for p in self.inventory if p["plugin_id"] == self.provider]
        assert plugin["generation_digest"] == self.digest
        assert plugin["plugin_version"] == self.release["plugin_version"]
        print(self.provider, "hello", plugin["state"], plugin["replica_state"],
              plugin["materialization_state"], file=sys.stderr)
        assert plugin["state"] == "active"
        if self.mode == "normal":
            if self.local and sys.argv[3] == "startup":
                self.call("create", "one", first="one", provider=self.provider)
                self.until(lambda: self.snapshot and self.snapshot["state"] == "running"
                           and any(e["event"] == "status" and e["state"] == "running"
                                   for e in self.state["events"]))
                self.verify_calls()
                return
            super().story()
            self.check()
            print(self.provider, "worker verified", self.order, file=sys.stderr)
            return
        assert self.mode == "refusals"
        if not self.restarted:
            self.call("create", "one", first="one", provider=self.provider)
            self.wait_for(lambda: self.refusal, 30)
            expected = ("session Provider auth replica is missing" if self.provider == "codex"
                        else "machine_floor_missing_policy")
            assert self.refusal == expected, self.refusal
        self.pump(2)
        assert self.writes == ["start"] and not (self.root/"worker-pids").exists()
        assert len(self.state["attempts"]) == 1 and not self.events()
        assert [i["text"] for i in self.state["items"]] == ["one"]
        print(self.provider, "restarted", self.restarted,
              self.state["sessions"][0]["start"]["tag"], self.state["items"][0]["state"]["tag"],
              "one attempt, no calls", file=sys.stderr)
        if not self.restarted:
            self.kill()

    def observe(self, frame):
        if not frame.get("accepted", True):
            print(self.provider,"refused",frame.get("reason"),file=sys.stderr)
        if frame.get("type") == "worker_event":
            event = frame["event"]
            print("worker event", frame["runtime_seq"], event["event"],
                  event.get("state"), event.get("update", {}).get("sessionUpdate"), file=sys.stderr)
        if frame.get("type") == "snapshot":
            w = frame["worker"]
            print(self.provider,w["state"],w.get("exit_detail"),file=sys.stderr)

    def send(self, body):
        cmd = json.loads(body).get("frame",{}).get("command",{})
        if cmd.get("command") == "ensure_session":
            if self.floor:
                assert self.observed and self.observed.peer is self.ws
            launch = cmd["session"]
            assert launch["provider_account_id"] == self.account
            assert launch["provider_version"] == self.release["plugin_version"]
            print(self.provider,"start",bool(launch.get("provider_behavior")),file=sys.stderr)
        super().send(body)


if __name__ == "__main__":
    guest_only()
    for action, ident in [("stop_session", "end"), ("stop_session", "reset-end")]:
        try:
            check_frame({"type": "runtime", "frame": {"type": "core_command",
                        "command": {"command": action, "command_id": ident}}})
        except AssertionError:
            continue
        raise AssertionError("destructive command passed the relay")
    os.umask(0o077)
    BASE.mkdir()
    (BASE/"workspace").mkdir()
    failed = []
    if sys.argv[3] in ("codex-empty", "codex-empty-hold", "codex-workspace", "codex-projects", "codex-adapter", "codex-use", "codex-fresh", "codex-roots-refusal", "codex-timer", "codex-pressure", "codex-messages", "codex-pacing", "codex-start-loss", "codex-upgrade"):
        from projects import exercise
        exercise(Installed, BASE, Path(sys.argv[4]), sys.argv[3])
        sys.exit(0)
    if sys.argv[3] == "codex-seventy":
        from seventy import exercise
        exercise(Installed, BASE, Path(sys.argv[4]))
        sys.exit(0)
    if sys.argv[3] in ("codex-crash", "codex-frames", "codex-recovery", "codex-local-gap", "codex-uncertain", "codex-end"):
        from crash import exercise
        exercise(Installed, BASE, Path(sys.argv[4]), sys.argv[3])
        sys.exit(0)
    if sys.argv[3] == "codex-background":
        from background import exercise
        exercise(Installed, BASE, Path(sys.argv[4]))
        sys.exit(0)
    if sys.argv[3] in ("codex-reask", "codex-stop", "codex-drain", "codex-hold", "codex-resend"):
        from cuts import exercise
        exercise(Installed, BASE, Path(sys.argv[4]), sys.argv[3])
        sys.exit(0)
    if sys.argv[3] in ("codex-thread", "codex-number", "codex-control"):
        from conversation import exercise
        exercise(Installed, BASE, Path(sys.argv[4]), sys.argv[3] != "codex-control")
        sys.exit(0)
    if sys.argv[3] == "codex-login":
        from login import exercise
        exercise(Installed, BASE, Path(sys.argv[4]))
        sys.exit(0)
    if sys.argv[3] == "codex-refusals":
        from refusals import exercise
        exercise(Installed, BASE, Path(sys.argv[4]))
        sys.exit(0)
    providers = ("codex", "antigravity") if len(sys.argv) == 6 else ("codex",)
    for provider, content in zip(providers,sys.argv[4:],strict=True):
        case = sys.argv[3]
        if case == "startup" and provider != "codex":
            continue
        if case in ("codex", "antigravity") and case != provider:
            continue
        trial = Installed(BASE/provider,None,False,"refusals" if case == "refusals" else "normal")
        trial.provider = provider
        trial.content = Path(content)
        trial.account = "default" if provider == "codex" and case == "refusals" else "11111111-1111-4111-8111-111111111111"
        try:
            trial.run()
        except Exception:
            traceback.print_exc()
            failed.append(provider)
    assert not failed, failed

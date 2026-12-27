"""Use the Machine's actual package verifier in an offline guest."""
import json
from pathlib import Path
import sys
import traceback

sys.path.insert(0, "/etc")
from guest import BASE, Host, guest_only
from story import check_frame


class Installed(Host):
    def setup(self):
        super().setup()
        (self.root/"loss").touch()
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

    @property
    def digest(self):
        return self.release["artifact_digest"]

    def story(self):
        plugin, = [p for p in self.inventory if p["plugin_id"] == self.provider]
        assert plugin["generation_digest"] == self.digest
        assert plugin["plugin_version"] == self.release["plugin_version"]
        print(self.provider, "hello", plugin["state"], plugin["replica_state"],
              plugin["materialization_state"], file=sys.stderr)
        assert plugin["state"] == "active"
        if self.mode == "normal":
            return super().story()
        assert self.mode == "refusals"
        if not self.restarted:
            self.call("create", "one", first="one", provider=self.provider)
            self.wait_for(lambda: self.refusal, 30)
            expected = ("session Provider auth replica is missing" if self.provider == "codex"
                        else "machine_floor_missing_policy")
            assert self.refusal == expected, self.refusal
        self.pump(2)
        assert self.writes == ["start"] and not (self.root/"calls").exists()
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
        if frame.get("type") == "snapshot":
            w = frame["worker"]
            print(self.provider,w["state"],w.get("exit_detail"),file=sys.stderr)

    def send(self, body):
        cmd = json.loads(body).get("frame",{}).get("command",{})
        if cmd.get("command") == "ensure_session":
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
    BASE.mkdir()
    (BASE/"workspace").mkdir()
    failed = []
    for provider, content in zip(("codex","antigravity"),sys.argv[4:],strict=True):
        trial = Installed(BASE/provider,None,False,sys.argv[3])
        trial.provider = provider
        trial.content = Path(content)
        trial.account = "default" if provider == "codex" else "11111111-1111-4111-8111-111111111111"
        try:
            trial.run()
        except Exception:
            traceback.print_exc()
            failed.append(provider)
    assert not failed, failed

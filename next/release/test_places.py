"""Run the release preflight without a host, a service, or an account."""
import json
import time
from pathlib import Path
import subprocess
import tempfile
import unittest

KIT = Path(__file__).resolve().parent / "kit"


class Places(unittest.TestCase):
    def preflight(self, config, expected, approved=True):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            doc = json.loads(json.dumps(config))
            for row in [doc.setdefault("account", {}), *doc.get("accounts", {}).values()]:
                row.setdefault("place", {"machine": "first"})
                row["generation"] = "worker-test"
            slot = {"worker-test": "/nix/store/" + "a"*32 + "-worker/bin/matrix-acp-worker"}
            proof = dict(observed=time.time(), machines=dict.fromkeys(["first", "second", "other"],
                         dict(approved=slot, running=slot, candidate=slot)))
            for name in ("service.json", "candidate"):
                (root / name).write_text(json.dumps(doc))
            if approved:
                (root / "approved-provider-machines.json").write_text('["first", "second"]')
            result = subprocess.run(["bash", "-c", """
                source "$1/common.sh"
                HERE=$1 E=$2
                cmp() { return 0; }
                systemd-run() { echo checked; }
                preflight new "$2/candidate"
            """, "fixture", KIT, root], text=True, input=json.dumps(proof), capture_output=True)
            self.assertEqual(result.returncode, 0 if expected else 2, result)
            self.assertEqual("checked" in result.stdout, expected)
            if not expected:
                self.assertIn("provider placement", result.stdout)

    def test_return_warns_and_continues_without_approval(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root / "service.of-old.json").write_text('{"shared_provider_machines":["other"]}')
            result = subprocess.run(["bash", "-c", """
                source "$1/common.sh"
                HERE=$1 E=$2 OLD=old
                warn_places "$E/service.of-$OLD.json"
                echo continued
            """, "fixture", KIT, root], text=True, capture_output=True)
            self.assertEqual(result.returncode, 0)
            self.assertIn("warning:", result.stderr)
            self.assertIn("continued", result.stdout)

    def test_allowlist_is_independent_of_the_candidate(self):
        self.preflight({}, True, False)
        self.preflight(dict(shared_provider_machines=["other"]), False)
        self.preflight(dict(shared_provider_machines=["first"]), False, False)
        self.preflight(dict(account=dict(provider="codex")), True, False)

    def test_block_translation_requires_an_approved_machine(self):
        for machine, ok in [(None, False), ("", False), ("other", False), ("first", True)]:
            cfg = dict(translation_blocks={"machine_id": machine} if machine is not None else {})
            self.preflight(cfg, ok)
        self.preflight(dict(translation_blocks={"machine_id": "first"}), False, False)

    def test_every_place_is_checked(self):
        for name in ("antigravity", "grok", "matrix-pi-openai", "matrix-pi-deepseek", "claude-deepseek", "codex-deepseek", "deepseek-harness"):
            row = dict(provider=name, one_sign_in="account", place=dict(machine="first"), policy={}, plugin={})
            config = dict(shared_provider_machines=["first"], accounts=dict(account=row))
            self.preflight(config, True)
            for field in ("policy", "plugin"):
                row[field]["places"] = [dict(machine="second")]
                self.preflight(config, False)
                row[field].clear()
            row["place"]["machine"] = "other"
            self.preflight(config, False)
            row["place"]["machine"] = "first"
            row.pop("one_sign_in")
            self.preflight(config, name == "antigravity")


if __name__ == "__main__":
    unittest.main()

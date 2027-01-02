"""python3 -B next/install/paid/share-providers/test_share.py [FRESH [STALE]]

FRESH holds packages of next/plugins/repack.py and STALE their sources, both as
PROVIDER/active/content. Without them only the settings are checked."""
import copy
import json
import sys
import tempfile
import unittest
import uuid
from pathlib import Path

import share

TREES = [Path(p) for p in sys.argv[1:]]
ACCOUNT = "44444444-4444-4444-8444-444444444444"
MACHINES = ("hawk-next-01", "falcon-next-01")
FACTS = dict(digest="d" * 64, version="0.1.1043", artifact="sha256:a", fingerprint="sha256:f")


def config():
    place = {m: dict(machine=m, network=m + "-net", exit=m + "-exit") for m in MACHINES}

    def codex(m):
        return dict(provider="codex", provider_account_id="11111111-1111-4111-8111-111111111111", admitted=True,
                    place=place[m], cwd="/work/" + m, generation="worker-" + m, one_sign_in="codex",
                    service_signer="/signer", policy=dict(places=list(place.values())), plugin={})
    return dict(scope="codex", account=codex(MACHINES[0]), account_vault="/vault", machines=dict.fromkeys(MACHINES, "a" * 64),
                accounts={"codex-far": codex(MACHINES[1]),
                          "google": dict(provider="antigravity", place=place[MACHINES[0]], admitted=True,
                                         provider_account_id="22222222-2222-4222-8222-222222222222")},
                plugins=[dict(directory="/codex", digest="c" * 64, effects={})], provider_kinds={"c" * 64: "codex"})


def switched(cfg, provider, **more):
    return share.switch(cfg, provider, "extra", "extra-far", MACHINES, ACCOUNT, "/staged", FACTS, **more)


class Share(unittest.TestCase):
    def test_one_account_with_two_places(self):
        for provider in share.KINDS:
            before = config()
            after = switched(before, provider, title_request=True, name="Key")
            self.assertEqual(before, config())
            first, second = after["accounts"]["extra"], after["accounts"]["extra-far"]
            for key in ("policy", "plugin", "provider_account_id", "provider_generation_digest", "one_sign_in",
                        "service_signer", "admitted", "provider_directory"):
                self.assertEqual(first[key], second[key])
            self.assertEqual([a["place"]["machine"] for a in (first, second)], list(MACHINES))
            self.assertEqual(first["policy"]["places"], [first["place"], second["place"]])
            self.assertEqual((second["cwd"], second["generation"]), ("/work/falcon-next-01", "worker-falcon-next-01"))
            self.assertEqual(after["shared_provider_machines"], list(MACHINES))
            self.assertEqual(after.get("pi_openai"), True if provider == "matrix-pi-openai" else None)
            self.assertEqual(after["plugins"][-1]["effects"]["service_login"], "never_repeat")
            # Nothing that exists is changed.
            self.assertEqual({k: after["accounts"][k] for k in before["accounts"]}, before["accounts"])
            self.assertEqual((after["account"], after["plugins"][:-1]), (before["account"], before["plugins"]))

    def test_no_automatic_start_and_no_higher_limit(self):
        for provider in share.KINDS:
            policy = switched(config(), provider, title_request=True)["accounts"]["extra"]["policy"]
            self.assertLessEqual(policy["limits"]["starts_per_hour"], 12)
            self.assertEqual(policy["alone"]["restarts"] if provider in share.PI else 0, 0)

    def test_the_way_back_is_exact(self):
        for before in (config(), config() | dict(display_names=dict(machines={"a": "b"})),
                       config() | dict(shared_provider_machines=list(MACHINES), display_names=dict(accounts={"codex": "P"}))):
            for provider in share.KINDS:
                after = switched(before, provider, title_request=True, name="Key")
                self.assertEqual(share.back(after, before, "extra"), before)
                after["listen"] = "changed"
                with self.assertRaises(ValueError):
                    share.back(after, before, "extra")

    def test_closing_changes_only_the_admission(self):
        after = switched(config(), "matrix-pi-deepseek")
        closed = share.close(after, "extra")
        self.assertEqual([closed["accounts"][k]["admitted"] for k in ("extra", "extra-far")], [False, False])
        for k in ("extra", "extra-far"):
            closed["accounts"][k]["admitted"] = True
        self.assertEqual(closed, after)
        for scope in ("codex", "google", "extra-far", "none"):
            with self.assertRaises(ValueError):
                share.close(after, scope)

    def test_a_removed_account_leaves_only_the_kind_of_its_sessions(self):
        for provider in share.KINDS:
            before = config()
            after = share.close(switched(before, provider, title_request=True, name="Key"), "extra")
            gone = share.remove(after, "extra")
            self.assertEqual(gone["provider_kinds"], before["provider_kinds"] | {"d" * 64: share.KINDS[provider]})
            self.assertEqual(gone["display_names"], dict(accounts={}))
            left = {k: v for k, v in gone.items() if k not in ("provider_kinds", "display_names", "shared_provider_machines")}
            self.assertEqual(left, {k: v for k, v in before.items() if k != "provider_kinds"})
            for scope in ("codex", "google", "extra-far"):
                with self.assertRaises(ValueError):
                    share.remove(after, scope)

    def test_a_removed_account_can_be_staged_again_with_the_same_package(self):
        for provider in share.KINDS:
            gone = share.remove(switched(config(), provider, title_request=True), "extra")
            again = switched(gone, provider, title_request=True)
            self.assertEqual(again["provider_kinds"], gone["provider_kinds"])
            self.assertEqual([p["digest"] for p in again["plugins"]], ["c" * 64, "d" * 64])
            self.assertEqual(share.back(again, gone, "extra"), gone)
            newer = FACTS | dict(digest="e" * 64)
            # Back to the version whose kind is still there for its sessions.
            self.assertEqual(share.update(share.update(again, provider, "extra", "/newer", newer), provider, "extra", "/again", FACTS)
                             ["plugins"][-1]["digest"], "d" * 64)
        # The kind of another provider is never taken over.
        self.refused("matrix-pi-openai", cfg=gone)

    def test_an_update_keeps_the_account_and_its_sessions(self):
        after = switched(config(), "matrix-pi-deepseek")
        newer = FACTS | dict(digest="e" * 64, version="0.1.1044", artifact="sha256:b")
        result = share.update(after, "matrix-pi-deepseek", "extra", "/newer", newer)
        for scope in ("extra", "extra-far"):
            old, new = after["accounts"][scope], result["accounts"][scope]
            changed = {k for k in old if old[k] != new[k]}
            self.assertEqual(changed, {"provider_version", "provider_generation_digest", "provider_directory", "provider_policy"})
        self.assertEqual(result["provider_kinds"], after["provider_kinds"] | {"e" * 64: "deepseek"})
        self.assertEqual([p["digest"] for p in result["plugins"]], ["c" * 64, "e" * 64])
        for bad in (newer | dict(fingerprint="sha256:other"), FACTS):
            with self.assertRaises(ValueError):
                share.update(after, "matrix-pi-deepseek", "extra", "/newer", bad)
        with self.assertRaises(ValueError):
            share.update(after, "codex-deepseek", "extra", "/newer", newer)

    def refused(self, provider="matrix-pi-openai", cfg=None, **more):
        args = dict(scope="extra", second="extra-far", machines=MACHINES, account=ACCOUNT, target="/staged", facts=FACTS) | more
        with self.assertRaises((ValueError, KeyError)):
            share.switch(cfg or config(), provider, args.pop("scope"), args.pop("second"), args.pop("machines"),
                         args.pop("account"), args.pop("target"), args.pop("facts"), **args)

    def test_refusals(self):
        # Claude Code stays on its own Machine, and no subscription enters here.
        for provider in ("claude-deepseek", "claude-code", "matrix-pi-anthropic", "matrix-pi-gemini", "codex"):
            self.refused(provider)
        self.refused("grok")
        self.refused(scope="google")
        self.refused(scope="x", second="a")
        self.refused(machines=(MACHINES[0], MACHINES[0]))
        self.refused(machines=(MACHINES[0], "other"))
        self.refused(account="22222222-2222-4222-8222-222222222222")
        self.refused(target="relative")
        self.refused(facts=FACTS | dict(digest="c" * 64))
        self.refused(cfg=config() | dict(account_vault=None))
        self.refused(cfg=config() | dict(pi_anthropic=True))
        twice = switched(config(), "matrix-pi-openai")
        self.refused(cfg=twice, scope="more", second="more-far", account=str(uuid.uuid4()), facts=FACTS | dict(digest="e" * 64))

    @unittest.skipUnless(TREES, "needs packages")
    def test_packages(self):
        with tempfile.TemporaryDirectory() as tmp:
            cfg = config()
            for n, provider in enumerate(share.KINDS):
                fresh = TREES[0] / provider / "active/content"
                target = Path(tmp) / provider
                facts = share.prepare(provider, fresh, target)
                self.assertEqual(facts["digest"], share.pack_digest((target / "pack/manifest.json").read_bytes()))
                self.assertEqual(json.loads((target / "wrapper/manifest.json").read_bytes())["version"], facts["version"])
                self.assertEqual(target.stat().st_mode & 0o777, 0o700)
                cfg = share.switch(cfg, provider, f"p{n}", f"p{n}-far", MACHINES, str(uuid.uuid4()), target, facts, title_request=True)
                if len(TREES) > 1:
                    with self.assertRaises((ValueError, AssertionError)):
                        share.prepare(provider, TREES[1] / provider / "active/content", Path(tmp) / "stale")
                    self.assertFalse((Path(tmp) / "stale").exists())
            self.assertEqual(len(cfg["accounts"]), 2 + 2 * len(share.KINDS))
            self.assertEqual(cfg["shared_provider_machines"], list(MACHINES))


if __name__ == "__main__":
    unittest.main(argv=sys.argv[:1])

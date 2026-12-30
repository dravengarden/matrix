"""Offline, standard library only. No Cargo, browser or service starts."""
from collections import Counter
import itertools
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from release import require_green, run
from browser import complete, groups
from selection import CASES, CORE, LAYOUTS, LEAVES, plan_for, select, version_only

EXAMPLES = {
    "a": "next/gui/selection.ts",
    "b": "next/packs/session/view.ts",
    "c": "next/crates/service/src/join/folders.rs",
    "d": "next/crates/service/src/join/delivery.rs",
    "e": "bun.lock",
}


class Selection(unittest.TestCase):
    def test_floor(self):
        for tier, path in EXAMPLES.items():
            with self.subTest(tier=tier):
                plan = select([path])
                self.assertEqual(plan.tier, tier)
                self.assertTrue({"browser", "claude-guards"} <= set(plan.checks))
                self.assertTrue("stop" in plan.checks or "joined" in plan.checks)
                self.assertTrue({"legacyPrompt", "queuedEnd", "offlineTakeBack", "reload",
                                 "gap-codex-1-5-reload", "wholeCard", "signInSteps"} <= CORE <= plan.cases)
                self.assertEqual(plan.layouts, LAYOUTS if tier in "de" else LAYOUTS[:2])
                if tier in "de":
                    self.assertEqual(plan.cases, CASES)
                if tier in "cde":
                    self.assertTrue({"gate", "joined", "websocket"} <= set(plan.checks))
                if tier == "b":
                    self.assertTrue({"stories", "exchange", "replay"} <= set(plan.checks))

    def test_real_component_inputs(self):
        self.assertEqual(select([EXAMPLES["a"]]).components, ("web", "page"))
        self.assertEqual(select([EXAMPLES["b"]]).components, ("session", "installer"))
        self.assertEqual(select([EXAMPLES["c"]]).components, ("service",))
        self.assertEqual(select(["next/gui/dispatch.ts"]).components, ("web", "page"))
        self.assertEqual(select(["next/crates/session-core/src/lib.rs"]).components,
                         ("service", "session", "installer"))
        provider = "next/plugins/antigravity/manifest.json"
        self.assertEqual(select([provider], [provider]).components, ("service", "installer"))
        self.assertEqual(set(select([], full=True).components), {
            "service", "session", "installer", "workers", "isolated-worker", "machine", "web", "page"})

    def test_build_failure_stops_all_lanes(self):
        for tier, path in EXAMPLES.items():
            plan = select([path])
            self.assertEqual(plan.checks[0], "packages")
            with self.subTest(tier=tier), tempfile.TemporaryDirectory() as tmp:
                with (patch("release.prepare"), patch("release.browser") as browser,
                      patch("release.Path.unlink"), patch("release.subprocess.run",
                      side_effect=subprocess.CalledProcessError(1, "nix")) as command):
                    results = run(plan, "fake", Path(tmp), Path(tmp), None)
                    self.assertEqual(set(results), {"packages"})
                    self.assertFalse(results["packages"]["passed"])
                    browser.assert_not_called()
                    command.assert_called_once()
                    self.assertEqual(command.call_args.args[0][-1], "packages")

    def test_page_union(self):
        plan = select(["web/src/SessionFolderUi.tsx", "next/gui/selection.test.ts"])
        self.assertEqual(plan.tier, "a")
        self.assertTrue({"types", "adapter", "web", "parity"} <= set(plan.checks))
        self.assertTrue({"legacyFolder", "inspectorResult", "reviewPostBefore"} <= plan.cases)
        for group, cases in LEAVES.items():
            for leaf in group.split():
                self.assertTrue(set(cases.split()) <= select([f"next/gui/{leaf}.ts"]).cases)

    def test_unknown_or_combined(self):
        for paths in ([], ["new thing"], ["next/gui/mystery.ts"], ["web/src/App.tsx"],
                      ["next/Cargo.lock"], ["next/justfile"], ["next/crates/service/build.rs"],
                      ["next/gui/selection.ts", "next/gui/selection.ts\nsecond"],
                      [EXAMPLES["a"], EXAMPLES["b"]], [EXAMPLES["c"], EXAMPLES["d"]]):
            self.assertEqual(select(paths).tier, "e", paths)
        self.assertEqual(select([EXAMPLES["a"]], full=True).tier, "e")

    def test_delivery_dependencies(self):
        for path in ("next/gui/reviewSubmit.ts", "next/gui/line.ts", "next/gui/dispatch.ts",
                     "next/crates/service/src/join/summary.rs", "next/crates/service/src/join/skills.rs",
                     "next/crates/account-authority/src/rules.rs", "next/crates/ledger/src/database.rs",
                     "next/crates/machine-link/src/view.rs", "next/crates/signin/src/issuer.rs",
                     "next/packs/session/session.ts", "next/plugins/claude-code/manifest.json",
                     "src/worker/execution_launch.rs"):
            self.assertEqual(select([path]).cases, CASES, path)

    def test_rights_and_versions(self):
        old = b'{\n  "version": "1",\n  "requested_rights": []\n}'
        new = old.replace(b'"1"', b'"2"')
        self.assertTrue(version_only(old, new))
        self.assertFalse(version_only(old, new.replace(b'[]', b'["login"]')))
        self.assertFalse(version_only(old, b'{\n  "version": "2",\n  "version": "3",\n}'))
        path = "next/plugins/codex/manifest.json"
        self.assertEqual(select([path], [path]).tier, "b")
        self.assertEqual(select([path]).tier, "d")
        self.assertEqual(select([path, EXAMPLES["b"]], [path]).tier, "e")

    def test_inventory_and_outage_isolation(self):
        expected = {f"gap-{p}-{lead}-{away}-{how}" for p, lead, away, how in itertools.product(
            ("codex", "antigravity", "claude-code"), (1, 3, 8), (5, 30, 180), ("reload", "open"))}
        self.assertEqual({c for c in CASES if c.startswith("gap-")}, expected)
        for shards in (1, 2, 3, 4):
            cuts, pages, edge = groups(select([], full=True), shards)
            self.assertEqual(len(cuts), 216)
            self.assertTrue(all(len(labels) == 1 for _, labels in cuts))
            want = Counter(f"{layout} {c}" for c in CASES for layout in LAYOUTS)
            want.update(f"{layout} updateInstalled" for layout in LAYOUTS)
            self.assertEqual(Counter(s for _, batch in cuts+pages+edge for s in batch), want)
            self.assertEqual([mode for mode, _ in edge], ["bundle", "offline", "off"])
            self.assertEqual(len({(s[0].split()[0], m) for m, s in cuts+pages+edge}), len(cuts+pages+edge))

    def test_missing_duplicate_substring_and_late_failures(self):
        good = "ok webkit-phone reload 1\n"
        labels = ["webkit-phone reload"]
        self.assertTrue(complete(good, labels))
        for bad in ("", good*2, good.replace("reload", "reloadOther"), good.replace("1", "2"),
                    good+"FAILED webkit-phone reload 1", good+"Asset privacy failure"):
            self.assertFalse(complete(bad, labels))

    def test_nightly_red_and_mismatched_head_block(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            key = "20261230T010000Z"
            (root / key).mkdir()
            commit = "a"*40
            (root / key / "result.json").write_text(json.dumps(
                dict(head=commit, passed=True, tier="e")))
            for state, rev in (("red", commit), ("running", commit), ("green", "b"*40)):
                (root / "latest").write_text(f"{state} {key} {rev}")
                with self.assertRaises(RuntimeError):
                    require_green(root, commit)
            (root / "latest").write_text(f"green {key} {commit}")
            with patch("release.git") as ancestry:
                self.assertEqual(require_green(root, commit), key)
                ancestry.assert_called_once_with("merge-base", "--is-ancestor", commit, commit)

    def test_real_git_rename_and_dependency(self):
        with tempfile.TemporaryDirectory() as tmp:
            def git(*args):
                return subprocess.check_output(["git", "-C", tmp, "-c", "user.name=test",
                                                "-c", "user.email=test@example.invalid", *args])
            def commit():
                git("add", "-A")
                git("commit", "-qm", "test")
                return git("rev-parse", "HEAD").decode().strip()
            git("init", "-q")
            src = Path(tmp) / "unknown\npath"
            src.write_text("one")
            a = commit()
            dst = Path(tmp) / EXAMPLES["a"]
            dst.parent.mkdir(parents=True)
            src.rename(dst)
            b = commit()
            dst.write_text("two")
            c = commit()
            dst.write_text('import "./line.ts"')
            d = commit()
            with patch("selection.git", git):
                paths, plan = plan_for(a, b)
                self.assertIn(src.name, paths)
                self.assertEqual(plan.tier, "e")
                self.assertEqual(plan_for(b, c)[1].tier, "a")
                self.assertEqual(plan_for(c, d)[1].tier, "e")
                self.assertEqual(plan_for(b, a)[1].tier, "e")


if __name__ == "__main__":
    unittest.main()

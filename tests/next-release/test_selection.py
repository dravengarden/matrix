"""Offline, standard library only. No Cargo, browser or service starts."""
from collections import Counter
import json
from pathlib import Path
import runpy
import subprocess
import tempfile
import sys
import unittest
from unittest.mock import patch

from release import run
from nightly_report import require_green
from browser import complete, groups
from selection import PAIRED, CASES, CORE, LAYOUTS, plan_for, select, version_only

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "next/crates/service"))
import check_guards
import guard_profiles
from merged import replacements

EXAMPLES = {
    "a": "next/gui/diagnostics.test.ts",
    "b": "next/packs/session/manifest.json",
    "c": "next/crates/service/src/host/translation/answer.rs",
    "d": "next/crates/service/src/join/delivery.rs",
    "e": "bun.lock",
}


class Selection(unittest.TestCase):
    def test_floor(self):
        for tier, path in EXAMPLES.items():
            with self.subTest(tier=tier):
                plan = select([path], [path])
                self.assertEqual(plan.tier, tier)
                self.assertTrue({"browser", "claude-guards"} <= set(plan.checks))
                self.assertTrue("stop" in plan.checks or "joined" in plan.checks)
                self.assertTrue({"legacyPrompt", "queuedEnd", "offlineTakeBack", "reload",
                                 "gap-codex-1-5-reload", "wholeCard", "signInSteps"} <= CORE <= plan.cases)
                self.assertEqual(plan.layouts, LAYOUTS if tier in "de" else LAYOUTS[:2])
                if tier in "de":
                    self.assertEqual(plan.cases, CASES)
                    self.assertIn("claude-extended", plan.checks)
                    self.assertIn("installer", plan.components)
                if tier in "cde":
                    self.assertTrue({"gate", "joined", "websocket", "rollback", "long-conversation"} <= set(plan.checks))
                if tier == "b":
                    self.assertTrue({"stories", "exchange", "replay"} <= set(plan.checks))

    def test_real_component_inputs(self):
        self.assertEqual(select([EXAMPLES["a"]], [EXAMPLES["a"]]).components, ("web", "page"))
        self.assertEqual(select([EXAMPLES["b"]], [EXAMPLES["b"]]).components, ("session", "installer"))
        self.assertEqual(select([EXAMPLES["c"]], [EXAMPLES["c"]]).components, ("service",))
        self.assertEqual(select(["next/gui/dispatch.ts"]).components, ("web", "page", "installer"))
        self.assertEqual(select(["next/crates/session-core/src/lib.rs"]).components,
                         ("service", "session", "installer"))
        provider = "next/plugins/antigravity/manifest.json"
        self.assertEqual(select([provider], [provider]).components, ("service", "installer"))
        self.assertEqual(set(select([], full=True).components), {
            "service", "session", "installer", "workers", "isolated-worker", "machine", "web", "page"})

    def test_build_failure_stops_all_lanes(self):
        for tier, path in EXAMPLES.items():
            plan = select([path], [path])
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
                    self.assertEqual(command.call_args.kwargs["env"]["TMPDIR"], tmp)
                    self.assertEqual(command.call_args.args[0][-1], "packages")

    def test_reviewed_bypasses(self):
        a = EXAMPLES["a"]
        self.assertTrue({"observeSessions", "evaluate"} <= select([a], [a]).cases)
        self.assertTrue({"types", "adapter", "web", "parity"} <= set(select([a], [a]).checks))
        for name in "library names folders skills activity selection".split():
            self.assertEqual(select([f"next/gui/{name}.ts"]).tier, "d")
        self.assertEqual(select(["web/src/SessionFolderUi.tsx"]).tier, "e")
        for name in "activity documents folder_defaults folders search".split():
            plan = select([f"next/crates/service/src/join/{name}.rs"])
            self.assertIn(plan.tier, "de")
            self.assertTrue({"rollback", "long-conversation", "pictures"} <= set(plan.checks))
        for path in ("service/src/host/protected", "service/src/host/config", "service/src/host/account",
                     "service/src/host/login", "service/src/join/provider", "service/src/join/person_send",
                     "machine-link/src/connection/floor", "account-authority/src/rules"):
            self.assertEqual(select([f"next/crates/{path}.rs"]).tier, "e")

    def test_mutation_witnesses_are_named(self):
        probes = runpy.run_path(str(check_guards.HERE / "test-claude-open-breaks.py"))
        names = check_guards.names("guards") + check_guards.names("extended")
        for *_, witness in probes["BREAKS"]:
            self.assertTrue(any(witness in name for name in names), witness)

    def test_profiles_and_ordinary_receipts(self):
        profiles = {name: profile for profile, lane, name in guard_profiles.profiles()}
        self.assertEqual(len(profiles), 113)
        for name in check_guards.names("guards") + check_guards.names("extended"):
            if "::" in name and not name.startswith(("acp::", "tests::")):
                self.assertIn(name, profiles)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            line = "        PASS [   0.123s] (  1/920) service test_name\n"
            for bad in ["", line * 2, line.replace("PASS", "SKIP"),
                        line.replace(" service ", " service::host ")]:
                (root / "gate.log").write_text(bad)
                with self.assertRaises(ValueError):
                    guard_profiles.reuse(root, "gate", "service", ["test_name"])

    def test_merged_witnesses(self):
        historical = subprocess.check_output(
            ["git", "show", "0b670d77b6:tests/next-release/cases.txt"], text=True)
        self.assertEqual(len(set(historical.splitlines()) - CASES), 53)
        for name in historical.splitlines():
            self.assertTrue(set(replacements(name, CASES)) <= CASES)
            self.assertTrue(replacements(name, CASES))

    def test_guard_receipts(self):
        for kind in ["guards", "extended"]:
            expected = check_guards.names(kind)
            if kind == "extended":
                expected = [n for n in expected if n not in check_guards.names("guards")]
            def receipt(n):
                if n.startswith("with background"):
                    return "ok 1 - " + n
                if n.startswith("claude_safety_tests:"):
                    return f"(pass) {n} [3.00ms]"
                if n.startswith("the strict"):
                    return n
                return f"test {n} ... ok"
            lines = list(map(receipt, expected))
            good = "\n".join(lines)
            self.assertEqual(check_guards.check(kind, good), len(expected))
            for line in lines:
                for bad in ("", line + " # SKIP", line.replace(" ... ok", " ... ignored")
                            if line.startswith("test ") else "skip " + line, line+" renamed", line+"\n"+line):
                    with self.subTest(kind=kind, line=line, bad=bad), self.assertRaises(ValueError):
                        check_guards.check(kind, good.replace(line, bad))

    def test_unknown_or_combined(self):
        for paths in ([], ["new thing"], ["next/gui/mystery.ts"], ["web/src/App.tsx"],
                      ["next/Cargo.lock"], ["next/justfile"], ["next/crates/service/build.rs"],
                      ["next/gui/selection.ts", "next/gui/selection.ts\nsecond"],
                      [EXAMPLES["a"], EXAMPLES["b"]], [EXAMPLES["c"], EXAMPLES["d"]]):
            self.assertEqual(select(paths, paths).tier, "e", paths)
        self.assertEqual(select([EXAMPLES["a"]], full=True).tier, "e")

    def test_delivery_dependencies(self):
        for path in ("next/gui/reviewSubmit.ts", "next/gui/line.ts", "next/gui/dispatch.ts",
                     "next/crates/service/src/join/summary.rs", "next/crates/service/src/join/skills.rs",
                     "next/crates/account-authority/src/rules.rs", "next/crates/ledger/src/database.rs",
                     "next/crates/machine-link/src/view.rs", "next/crates/signin/src/issuer.rs",
                     "next/packs/session/session.ts", "next/plugins/claude-code/manifest.json",
                     "src/worker/execution_launch.rs"):
            self.assertEqual(select([path], [path]).cases, CASES, path)

    def test_rights_and_versions(self):
        old = b'{\n  "version": "1",\n  "requested_rights": []\n}'
        new = old.replace(b'"1"', b'"2"')
        self.assertTrue(version_only(old, new))
        self.assertFalse(version_only(old, new.replace(b'[]', b'["login"]')))
        self.assertFalse(version_only(old, b'{\n  "version": "2",\n  "version": "3",\n}'))
        path = "next/plugins/codex/manifest.json"
        self.assertEqual(select([path], [path]).tier, "b")
        self.assertEqual(select([path]).tier, "e")
        self.assertEqual(select([path, EXAMPLES["b"]], [path]).tier, "e")

    def test_inventory_and_outage_isolation(self):
        expected = set("""gap-antigravity-3-30-reload gap-claude-code-3-30-open gap-claude-code-3-30-reload gap-codex-1-5-open gap-codex-1-5-reload gap-codex-3-30-open gap-codex-3-30-reload gap-codex-8-180-open""".split())
        self.assertEqual({c for c in CASES if c.startswith("gap-")}, expected)
        for shards in (1, 2, 3, 4):
            cuts, pages, edge = groups(select([], full=True), shards)
            self.assertEqual(len(cuts), 30)
            self.assertTrue(all(len(labels) == 1 for _, labels in cuts))
            self.assertEqual(len(PAIRED), 51)
            self.assertTrue(PAIRED <= CASES)
            want = Counter(f"{layout} {c}" for c in CASES
                           for layout in (LAYOUTS[:2] if c in PAIRED else LAYOUTS))
            want.update(f"{layout} updateInstalled" for layout in LAYOUTS[:2])
            self.assertEqual(want.total(), 988)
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

    def test_nightly_diagnostic_detects_red_and_mismatched_head(self):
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
            with patch("nightly_report.git") as ancestry:
                self.assertEqual(require_green(root, commit), key)
                ancestry.assert_called_once_with("merge-base", "--is-ancestor", commit, commit)

    def test_tree_boundaries(self):
        with tempfile.TemporaryDirectory() as tmp:
            def git(*args):
                return subprocess.check_output(["git", "-C", tmp, "-c", "user.name=test",
                                                "-c", "user.email=test@example.invalid", *args])
            def commit(path, contents):
                file = Path(tmp) / path
                file.parent.mkdir(parents=True, exist_ok=True)
                file.write_text(contents)
                git("add", "-A")
                git("commit", "-qm", "fixture")
                return git("rev-parse", "HEAD").decode().strip()
            git("init", "-q")
            previous = commit("base", "start")
            with patch("selection.git", git):
                for tier, path in EXAMPLES.items():
                    text = '{\n  "version": "1",\n  "default": false\n}' if tier == "b" else "value = 1"
                    added = commit(path, text)
                    self.assertEqual(plan_for(previous, added)[1].tier, "e", tier)
                    edited = commit(path, text.replace("1", "2"))
                    self.assertEqual(plan_for(added, edited)[1].tier, tier)
                    changed = commit(path, text.replace("false", "true") if tier == "b" else "default = true")
                    self.assertEqual(plan_for(edited, changed)[1].tier, "e", tier)
                    self.assertEqual(plan_for(changed, edited)[1].tier, "e", tier)
                    git("mv", path, path+".moved")
                    previous = commit(path+".moved", (Path(tmp)/ (path+".moved")).read_text())
                    self.assertEqual(plan_for(changed, previous)[1].tier, "e", tier)
                for tier, path in EXAMPLES.items():
                    old = commit(path, "const DEFAULT_LIMIT =\n  41;")
                    new = commit(path, "const DEFAULT_LIMIT =\n  42;")
                    self.assertEqual(plan_for(old, new)[1].tier, "e", tier)
                for dep in ["use super::*;", "crate::join::x();", "signin::x();", "super::x();"]:
                    old = commit(EXAMPLES["c"], dep+"\n1")
                    new = commit(EXAMPLES["c"], dep+"\n2")
                    self.assertIn(plan_for(old, new)[1].tier, "de")
                for risk in ["signIn", "rights", "socket", "delivery", "folder", "stop", "send"]:
                    old = commit(EXAMPLES["a"], risk+"\n1")
                    new = commit(EXAMPLES["a"], risk+"\n2")
                    self.assertIn(plan_for(old, new)[1].tier, "de")
                commit("next/gui/line.ts", 'import "./selection.ts"')
                for edge in ['import(variable)', 'import type { T } from "./diagnostics.test.ts"',
                             'export * from "./diagnostics.test.js"', 'import("@gui/diagnostics.test")']:
                    commit("next/gui/selection.ts", edge)
                    old = commit(EXAMPLES["a"], "one")
                    new = commit(EXAMPLES["a"], "two")
                    self.assertEqual(plan_for(old, new)[1].tier, "d")
                commit("next/gui/selection.ts", 'import "report"')
                commit("next/tsconfig.json", '{"compilerOptions":{"paths":{"report":["./gui/diagnostics.test.ts"]}}}')
                old = commit(EXAMPLES["a"], "first")
                new = commit(EXAMPLES["a"], "last")
                self.assertEqual(plan_for(old, new)[1].tier, "d")
                for provider in ("codex", "antigravity"):
                    path = f"next/plugins/{provider}/manifest.json"
                    src = '{\n  "version": "1",\n  "requested_rights": [], "machine_program": "old"\n}'
                    old = commit(path, src)
                    new = commit(path, src.replace('"1"', '"2"'))
                    self.assertEqual(plan_for(old, new)[1].tier, "b")
                    changed = commit(path, src.replace('"old"', '"new"'))
                    self.assertEqual(plan_for(new, changed)[1].tier, "e")
                for risk in ["CLAUDE", "Anthropic", "requested_rights", "machine_program", "grant"]:
                    old = commit(EXAMPLES["d"], "ordinary")
                    new = commit(EXAMPLES["d"], risk)
                    self.assertEqual(plan_for(old, new)[1].tier, "e")
                    self.assertEqual(plan_for(new, old)[1].tier, "e")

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

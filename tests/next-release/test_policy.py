"""CLI and runner regression tests. No live data, browsers, Nix builds or timer."""

from contextlib import redirect_stdout, redirect_stderr
from io import StringIO
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
import release
import candidate
import hashlib
import policy
from focused import verify_walk
from selection import CASES, revision, git

BASE = "d9f818d31e"
FIRST = "2732c3c584"
SECOND = "d00910ec9d"
HEAD = "0b670d77b6"
HISTORIC = set(git("show", HEAD + ":tests/next-release/cases.txt").decode().splitlines())
WHY = "A Rust toolchain replacement changes every executable and all test builds."


def plan(*args):
    out = StringIO()
    with redirect_stdout(out):
        assert release.main([*args, "--plan"]) == 0
    return json.loads(out.getvalue())


class Policy(unittest.TestCase):
    def refused(self, *args):
        with (
            redirect_stderr(StringIO()),
            patch("release.run") as run,
            self.assertRaises(SystemExit),
        ):
            release.main(list(args))
        run.assert_not_called()

    def test_summary_has_a_hard_line_budget(self):
        rows = {f"case {i}\nextra": {"passed": True} for i in range(16)}
        data = dict(head=HEAD, results=rows, seconds=1.25, passed=True)
        self.assertEqual(len(release.summary(data, "logs").splitlines()), 1)
        for row in rows.values():
            row.update(passed=False, log="diagnostic.log")
        data["passed"] = False
        red = release.summary(data, "logs").splitlines()
        self.assertEqual(len(red), 10)
        self.assertIn("8 more", red[-1])

    def test_default_is_never_a_complete_round(self):
        for base, head in [
            (HEAD, HEAD),
            (BASE, HEAD),
            ("3b4a59d541^", "3b4a59d541"),
            ("eb5051cbe1^", "eb5051cbe1"),
        ]:
            p = plan(base, head)
            self.assertEqual(p["tier"], "related")
            self.assertNotEqual(set(p["cases"]), HISTORIC)
            self.assertFalse(
                set(p["checks"])
                & {
                    "browser",
                    "gate",
                    "adapter",
                    "rehearsal",
                    "pictures",
                    "claude-guards",
                }
            )
            self.assertIn("real:walk", p["checks"])
        with patch("policy.related.load_edges", return_value=policy.related.Profiles()):
            self.assertEqual(plan(BASE, HEAD)["browser_results"], 14)
        worked = plan(BASE, HEAD)
        self.assertEqual(
            set(worked["cases"]),
            {
                "returnUnderLong",
                "returnUnderShort",
                "deliveryRecovery",
                "automaticUpdates",
                "lunaTools",
                "tierTools",
                "workArea",
            },
        )
        self.assertTrue(
            all(
                g["files"] == ["tests/session-choice/select.mts"]
                for k, g in worked["groups"].items()
                if k.startswith("stand:")
            )
        )

    def test_unclear_input_is_named_and_bounded(self):
        with patch("policy.changed", return_value=["unknown.zzz"]):
            p = plan(BASE, HEAD)
        self.assertEqual(set(p["unknown"]), {"unknown.zzz"})
        self.assertEqual(p["cases"], [])
        self.assertEqual(
            set(p["checks"]), {"group:" + p["unknown"]["unknown.zzz"], "real:walk"}
        )

    def test_group_explanations_and_exclusions(self):
        p = plan(BASE, FIRST)
        self.assertEqual(p["cases"], ["returnUnderLong", "returnUnderShort"])
        self.assertEqual(p["omitted"]["browser_cases"], sorted(HISTORIC - set(p["cases"])))
        self.assertIn("websocket", p["omitted"]["whole_lanes"])
        for k in p["checks"]:
            row = p["groups"][k]
            self.assertEqual(row["files"], ["tests/session-choice/select.mts"])
            self.assertTrue(row["links"])
            self.assertGreater(row["estimated_minutes"], 0)

    def test_no_unexplained_full_run(self):
        self.refused(BASE, HEAD, "--full")
        for bad in (
            "",
            "   ",
            "to be safe",
            "unknown link",
            "run every test again after repair",
            policy.NIGHTLY_REASON,
        ):
            self.refused(BASE, HEAD, "--full", "--reason", bad)
        self.refused(
            BASE, HEAD, "--full", "--reason", WHY, "--pictures-reason", "shared layout"
        )
        self.refused(BASE, HEAD, "--require-green", "/missing")
        self.refused(
            BASE, HEAD, "--nightly", "--full", "--reason", policy.NIGHTLY_REASON
        )

    def test_nix_check_is_independent(self):
        import related

        self.assertNotIn("nix:workspace", plan(BASE, HEAD)["checks"])
        text = "  cargoTestFlags = [];\n  cargoBuildFlags = [];"
        for line, expected in [(1, "nix:workspace"), (2, "build:service")]:
            current = related.Plan()
            related.route(current, "next/default.nix", text, [(line, 1)])
            self.assertEqual(set(current.links), {expected, "real:walk"})

    def test_nightly_is_separate(self):
        p = plan(HEAD, HEAD, "--nightly", "--full", "--reason", policy.NIGHTLY_REASON)
        self.assertIn(policy.NIGHTLY_REASON, (policy.HERE / "nightly").read_text())
        self.assertEqual(p["kind"], "nightly")
        self.assertIn("nix:workspace", p["checks"])
        self.assertNotIn("real:walk", p["checks"])
        self.assertEqual(set(p["cases"]), HISTORIC)
        self.assertNotIn("pictures", p["checks"])

    def test_full_reason_first_and_persisted_even_on_red(self):
        with (
            TemporaryDirectory() as tmp,
            patch("release.pristine"),
            patch("release.run", return_value={}),
            redirect_stdout(StringIO()) as out,
        ):
            folder = Path(tmp) / "report"
            self.assertEqual(
                release.main(
                    [BASE, HEAD, "--full", "--reason", WHY, "--out", str(folder)]
                ),
                1,
            )
            self.assertIn(WHY, out.getvalue().splitlines()[0])
            p = json.loads((folder / "result.json").read_text())
            self.assertEqual(p["reason"], WHY)
            self.assertFalse(p["passed"])
            self.assertEqual(set(p["cases"]), HISTORIC)
            self.assertNotIn("pictures", p["checks"])
            self.assertEqual(set(p["groups"]), set(p["checks"]))

    def test_changed_case_is_not_run_again_inside_a_required_file(self):
        key = "bun:next/gui/example.test.ts"

        def linked(*_, paths):
            choice = policy.related.Plan()
            if paths[0].endswith(".test.ts"):
                choice.add(key + "#keeps my draft", "edited declaration")
            else:
                choice.add(key, "recorded importer")
            return choice

        edits = ["next/gui/example.test.ts", "next/gui/example.ts"]
        with patch("policy.related.select", side_effect=linked):
            with patch("policy.changed", return_value=edits[:1]):
                self.assertIn(key + "#keeps my draft", plan(BASE, HEAD)["checks"])
            with patch("policy.changed", return_value=edits):
                result = plan(BASE, HEAD)
                self.assertEqual(
                    [k for k in result["checks"] if k.startswith("bun:")], [key]
                )
                self.assertEqual(result["groups"][key]["files"], sorted(edits))

    def test_delta_and_carried_passes(self):
        def stub(chosen, *_):
            return {name: {"passed": True} for name in chosen.checks}

        with (
            TemporaryDirectory() as tmp,
            patch("release.pristine"),
            patch("release.run", side_effect=stub),
            redirect_stdout(StringIO()),
        ):
            out = Path(tmp) / "one"
            self.assertEqual(release.main([BASE, FIRST, "--out", str(out)]), 0)
            receipt = out / "result.json"
            p = plan(BASE, SECOND, "--repair", str(receipt))
            self.assertEqual(p["base"], revision(FIRST))
            self.assertEqual(p["cases"], plan(FIRST, SECOND)["cases"])
            self.assertEqual(len(p["cases"]), 5)
            self.assertNotIn("real:walk", p["checks"])
            self.assertEqual(
                p["carried"]["stand:returnUnderLong"]["tested_at"], revision(FIRST)
            )
            self.assertNotIn("check:harness-types", p["carried"])
            self.refused(
                BASE, SECOND, "--repair", str(receipt), "--full", "--reason", WHY
            )
            self.refused(BASE, BASE, "--repair", str(receipt))
            previous = json.loads(receipt.read_text())
            previous["results"]["stand:returnUnderShort"]["passed"] = False
            previous["passed"] = False
            receipt.write_text(json.dumps(previous))
            next_dir = Path(tmp) / "two"
            self.assertEqual(
                release.main(
                    [BASE, SECOND, "--repair", str(receipt), "--out", str(next_dir)]
                ),
                1,
            )
            result = json.loads((next_dir / "result.json").read_text())
            self.assertFalse(result["results"]["stand:returnUnderShort"]["passed"])
            self.assertTrue(result["results"]["stand:returnUnderLong"]["passed"])
            self.assertIn(
                "real:walk",
                plan(BASE, HEAD, "--repair", str(next_dir / "result.json"))["checks"],
            )
            previous["kind"] = "nightly"
            receipt.write_text(json.dumps(previous))
            self.refused(BASE, SECOND, "--repair", str(receipt))

    def test_stand_in_ignores_real_stand_bundle_origin(self):
        import browser
        import os
        from types import SimpleNamespace

        with (
            TemporaryDirectory() as tmp,
            patch.dict(os.environ, RETAINED_PAGE=tmp, MATRIX_VISUAL_FONTS="fonts"),
            patch(
                "browser.subprocess.check_output",
                return_value=json.dumps(sorted(CASES)),
            ),
            patch("browser.assemble") as assemble,
            patch("browser.run_groups"),
        ):
            root = Path(tmp)
            browser.browser(SimpleNamespace(cases=["workArea"]), root, root, 1, 1)
            assemble.assert_called_once_with(root, False)
            self.assertFalse((root / "current").is_symlink())

    def test_same_head_repair_reruns_only_failed_fixture_and_summary(self):
        name = "quiet_record_preserves_notices_and_recovery_text"
        gate = "gate:service:join::gui_read::" + name
        summary = "group:HTTP reply + queueRows"
        case = "stand:workArea@chromium-phone"
        with (
            TemporaryDirectory() as tmp,
            patch("release.pristine"),
            patch("release.prepare"),
            patch("release.Path.unlink"),
            patch("release.browser") as browser,
            patch("release.execute") as execute,
            redirect_stdout(StringIO()),
        ):
            path = Path(tmp) / "previous"
            out = Path(tmp) / "fixed"
            keys = [gate, "real:queueRows", "real:walk", case, summary]
            data = dict(
                schema=1,
                candidate_build=revision(HEAD),
                kind="release",
                tier="related",
                release_base=revision(BASE),
                head=revision(HEAD),
                passed=False,
                checks=keys,
                carried={},
                groups={k: dict(files=["fixture"], links=["recorded"]) for k in keys},
                results={
                    k: dict(passed=k not in (case, summary), tested_at=revision(HEAD))
                    for k in keys
                },
            )
            path.write_text(json.dumps(data))
            args = [BASE, HEAD, "--repair", str(path)]
            self.assertEqual(release.main([*args, "--out", str(out)]), 0)
            done = json.loads((out / "result.json").read_text())
            self.assertEqual(set(done["checks"]), {case, summary})
            self.assertEqual(done["browser_results"], 1)
            self.assertEqual(
                done["results"][summary]["checks"], [gate, "real:queueRows"]
            )
            self.assertEqual(len(done["carried"]), 3)
            execute.assert_not_called()
            browser.assert_called_once()
            self.refused(BASE, HEAD, "--repair", str(out / "result.json"))
            wrong = "gate:cli::http:" + name
            self.assertEqual(
                release.dependency("gate:" + name, {wrong: {}}), "gate:" + name
            )

    def test_dispatch_never_runs_unselected_lanes(self):
        with (
            TemporaryDirectory() as tmp,
            patch("release.pristine"),
            patch("release.prepare"),
            patch("release.Path.unlink"),
            patch("release.browser") as browser,
            patch("release.execute") as exact,
            patch("candidate.package"),
            patch("release.subprocess") as cmd,
            redirect_stdout(StringIO()),
        ):
            self.assertEqual(
                release.main([BASE, FIRST, "--out", str(Path(tmp) / "run")]), 0
            )
            self.assertEqual(
                browser.call_args.args[0].cases, {"returnUnderLong", "returnUnderShort"}
            )
            self.assertEqual(
                {c.args[0] for c in exact.call_args_list},
                {"real:walk", "check:harness-types"},
            )
            self.assertEqual(
                [c.args[0][-1] for c in cmd.run.call_args_list], ["packages"]
            )

    def test_real_actions_and_machine_evidence(self):
        from focused import verify_actions

        names = ["delivered", "navigate", "reload", "stop", "approve", "takeBack"]
        rows = [json.dumps(dict(name=n, operation="example")) for n in names]
        events = [
            f'MACHINE 123 n-t0000000 "{cmd}"'
            for cmd in [
                "ensure_session",
                "prompt",
                "prompt",
                "cancel_turn",
                "prompt",
                "permission",
            ]
        ]
        events.append("test websocket::slow_guest::serve ... ok")
        service = "\n".join(events)
        actions = "\n".join(rows)
        verify_actions(actions, service)
        for bad in [
            rows[:-1],
            rows * 2,
            rows[::-1],
            [rows[0].replace("example", "other")] + rows[1:],
        ]:
            with self.assertRaises(RuntimeError):
                verify_actions("\n".join(bad), service)
        for bad in [
            events[:-1],
            events[:2] + events[3:],
            events[:2] + events[1:],
            events[::-1],
        ]:
            with self.assertRaises(RuntimeError):
                verify_actions(actions, "\n".join(bad))

    def test_walk_checks_each_action(self):
        names = ["cold", "read", "send", "stop", "approve"]
        rows = [
            json.dumps(dict(line="near", kind="desktop", name=n, round=1))
            for n in names
        ]
        verify_walk("\n".join(rows), names)
        for bad in (
            rows[:-1],
            rows + rows,
            rows[::-1],
            rows[:-1] + [json.dumps(dict(name="approve", failed=True))],
        ):
            with self.assertRaises(RuntimeError):
                verify_walk("\n".join(bad), names)

    def test_qualified_rust_cases_are_exact(self):
        from focused import service_test

        self.assertEqual(
            service_test("websocket:service::host:websocket::one"),
            ("HOST_TEST", "websocket::one", ["--ignored"]),
        )
        self.assertEqual(
            service_test("joined:service::joined:one"),
            ("JOINED_TEST", "one", ["--ignored"]),
        )
        self.assertEqual(
            service_test("gate:service:join::one"),
            ("SERVICE_LIB_TEST", "join::one", []),
        )
        self.assertEqual(
            service_test("gate:service::host:one"), ("HOST_TEST", "one", [])
        )
        self.assertEqual(
            service_test("gate:service::joined:one"), ("JOINED_TEST", "one", [])
        )
        self.assertEqual(
            service_test("gate:cli::http:one"), ("CLI_HTTP_TEST", "one", [])
        )
        self.assertIsNone(service_test("gate:service::other:one"))
        self.assertIsNone(service_test("gate:service:"))
        self.assertIsNone(service_test("websocket:service::host:--list"))

    def test_compact_records_select_exact_layout(self):
        import gzip

        head = revision("3fef83f4b4")
        name = "stand:wholeCard@webkit-phone"
        data = dict(
            revision=head,
            cases=[name, "stand:legacyPrompt@chromium-desktop"],
            sets=["x1", "2"],
            files={"next/gui/selection.ts": [[1, 9999, 0, "sample"]]},
            facts={name: dict(seconds=12)},
        )
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "index.json.gz"
            path.write_bytes(gzip.compress(json.dumps(data).encode()))
            with patch.dict(
                candidate.RECORDINGS,
                {hashlib.sha256(path.read_bytes()).hexdigest(): head},
            ):
                result = plan(head + "^", head, "--edges", str(path))
            self.assertIn(name, result["checks"])
            self.assertEqual(result["groups"][name]["estimated_minutes"], 0.2)
            self.assertIn(
                "wholeCard@webkit-desktop", result["omitted"]["unselected_layouts"]
            )
            self.assertEqual(result["evidence"]["compact_endpoints"], [head])
            chosen = policy.Plan("related", (name,), {"wholeCard"}, policy.LAYOUTS, ())
            labels = [
                label
                for lane in release.groups(chosen, 2)
                for _, batch in lane
                for label in batch
            ]
            self.assertEqual(labels, ["webkit-phone wholeCard"])
            out = Path(tmp) / "webkit-phone-page-0"
            out.mkdir()
            (out / "result.json").write_text(
                json.dumps(dict(passed=True, labels=labels))
            )
            self.assertEqual(release.case_passes(chosen, Path(tmp)), {name[6:]})

    def test_named_screen_only(self):
        head = revision("3fef83f4b4")
        edge = dict(
            input="next/gui/selection.ts",
            first=1,
            last=999,
            tree=head,
            case="picture:desktop-light-approval",
            proof="synthetic case to test the dispatch filter",
        )
        with TemporaryDirectory() as tmp:
            file = Path(tmp) / "edges"
            file.write_text(json.dumps(edge))
            with patch.dict(
                candidate.RECORDINGS,
                {hashlib.sha256(file.read_bytes()).hexdigest(): head},
            ):
                p = plan(head + "^", head, "--edges", str(file))
            self.assertEqual(
                [k for k in p["checks"] if k.startswith("picture")], [edge["case"]]
            )
            self.assertNotIn(
                "group:screen mapping for next/gui/selection.ts", p["checks"]
            )

            file.write_text(
                json.dumps(dict(edge, case="picture:desktop-light-missing"))
            )
            self.refused(head + "^", head, "--edges", str(file))

    def test_picture_batch(self):
        from focused import pictures

        self.assertEqual(len(policy.SCREENS), 148)
        with (
            TemporaryDirectory() as tmp,
            patch("focused.stage"),
            patch("candidate.package", return_value=Path(tmp) / "packages/page"),
            patch("focused.subprocess.run") as run,
        ):
            out = Path(tmp) / "pictures"
            out.mkdir()
            (Path(tmp) / "packages/page").mkdir(parents=True)
            env = {
                "head": HEAD,
                "logs": tmp,
                "PICTURE_BASELINE": tmp,
                "MATRIX_VISUAL_FONTS": "font",
            }
            names = sorted(policy.SCREENS)[:2]
            for name in names:
                for kind in ("old", "new", "new-undimmed", "diff"):
                    (out / f"{name}-{kind}.png").write_bytes(b"x")
            out.with_suffix(".md").write_text(
                "".join(f"| {n} | 0.0 | 0 |\n" for n in names)
            )
            self.assertEqual(pictures(names, env, None), {})
            self.assertEqual(run.call_count, 2)
            self.assertIn("--accepted-reference", run.call_args_list[0].args[0])
            self.assertIn("tests/parity/compare.mjs", run.call_args_list[1].args[0])
            import re

            pattern = run.call_args.kwargs["env"]["FILTER"]
            self.assertEqual(
                sorted(filter(re.compile(pattern).search, policy.SCREENS)), names
            )
            with self.assertRaises(RuntimeError):
                pictures(names[:1], env, None)
            (out / f"{names[0]}-diff.png").unlink()
            with self.assertRaises(RuntimeError):
                pictures(names, env, None)

    def test_failed_assignment_keeps_its_completed_neighbors(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            layout = "chromium-phone"
            cases = {"one", "two"}
            chosen = policy.Plan("related", (), cases, (layout,), ())
            shard = root / (layout + "-page-1")
            shard.mkdir()
            receipt = dict(
                labels=[layout + " one", layout + " two"], passed=False, returncode=1
            )
            result = shard / "result.json"
            result.write_text(json.dumps(receipt))
            good = "ok chromium-phone one 1\n"
            failed = "FAILED chromium-phone two 1 Error: timeout\n"
            log = shard / "run.log"
            for text in (
                good,
                failed,
                good + good + failed,
                good + failed + "Asset privacy failure chromium-phone one 1\n",
            ):
                log.write_text(text)
                self.assertEqual(release.case_passes(chosen, root), set())
            log.write_text(good + failed)
            self.assertEqual(release.case_passes(chosen, root), {"one"})
            result.write_text(json.dumps(dict(receipt, returncode=-9)))
            self.assertEqual(release.case_passes(chosen, root), set())

    def test_failed_shard_does_not_erase_other_passes(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            narrow = policy.Plan("related", (), {"one", "two"}, policy.LAYOUTS, ())
            for layout in policy.LAYOUTS:
                for name in narrow.cases:
                    shard = root / (layout + "-" + name)
                    shard.mkdir()
                    (shard / "result.json").write_text(
                        json.dumps(
                            dict(
                                labels=[layout + " " + name],
                                passed=name == "one" or layout != policy.LAYOUTS[0],
                            )
                        )
                    )
            self.assertEqual(release.case_passes(narrow, root), {"one"})

    def test_missing_driver_cannot_turn_unknown_green(self):
        with (
            TemporaryDirectory() as tmp,
            patch("release.pristine"),
            patch("release.prepare"),
            patch("release.Path.unlink"),
            patch("policy.changed", return_value=["unknown.zzz"]),
            patch("focused.walk"),
            patch("release.subprocess"),
            patch("candidate.package"),
            redirect_stdout(StringIO()),
        ):
            folder = Path(tmp) / "out"
            self.assertEqual(release.main([BASE, HEAD, "--out", str(folder)]), 1)
            row = json.loads((folder / "result.json").read_text())
            self.assertFalse(
                row["results"]["group:metadata or binary input unknown.zzz"]["passed"]
            )
            self.assertTrue(row["results"]["real:walk"]["passed"])

    def test_picture_scope(self):
        base, head = "3fef83f4b4^", "3fef83f4b4"
        self.assertNotIn("pictures", plan(base, head)["checks"])
        self.refused(base, head, "--pictures-reason", "just in case")
        self.refused(
            base, head, "--pictures-reason", "shared layout changes every panel"
        )
        with patch("policy.changed", return_value=["web/src/App.tsx"]):
            self.assertNotIn("pictures", plan(base, head)["checks"])
            self.refused(base, head, "--pictures-reason", "font")
            p = plan(
                base, head, "--pictures-reason", "shared layout changes every panel"
            )
        self.assertIn("pictures", p["checks"])
        self.assertNotIn("browser", p["checks"])


if __name__ == "__main__":
    unittest.main()

"""Release review regressions. No real provider, deployment or test program."""

from contextlib import redirect_stdout, redirect_stderr
import gzip
from io import StringIO
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
from types import SimpleNamespace

import release
import focused
import policy
from test_policy import plan, HEAD
from selection import revision

OPEN = "3099ef0173"
FIX = "7009e17460"


class Review(unittest.TestCase):
    def test_foreign_runner(self):
        with (
            patch.object(release, "HERE", Path("/foreign")),
            self.assertRaises(RuntimeError),
        ):
            release.pristine(revision("HEAD"))

    def test_historical_page(self):
        import browser

        with (
            TemporaryDirectory() as tmp,
            patch.dict("os.environ", PAGE_BEFORE=tmp, PAGE_BEFORE_HASH="accepted"),
            patch("browser.subprocess.check_output", return_value="other"),
        ):
            with self.assertRaises(ValueError):
                browser.historical("PAGE_BEFORE")

    def test_update_receives_both_verified_pages(self):
        import browser

        with (
            TemporaryDirectory() as tmp,
            patch.dict("os.environ", MATRIX_VISUAL_FONTS="fonts"),
            patch("browser.historical", side_effect=lambda k: Path(tmp) / k),
            patch(
                "browser.subprocess.check_output",
                return_value=json.dumps(sorted(browser.CASES)),
            ),
            patch("browser.assemble"),
            patch("browser.run_groups") as run,
        ):
            root = Path(tmp)
            browser.browser(SimpleNamespace(cases=["updateFull"]), root, root, 1, 1)
            for key in ("PAGE_BEFORE", "PAGE_MIGRATION"):
                self.assertEqual(run.call_args.args[-1][key], str(root / key))

    def test_wrong_binary(self):
        with TemporaryDirectory() as tmp:
            fake = Path(tmp) / "old"
            fake.write_text("#!/bin/sh\necho 'test join::probe ... ok'\n")
            fake.chmod(0o755)
            with self.assertRaises(ValueError):
                focused.execute(
                    "gate:service:join::probe",
                    dict(head=revision(HEAD), SERVICE_LIB_TEST=str(fake)),
                    StringIO(),
                    None,
                )

    def test_relabel(self):
        source = next((policy.HERE.parent / "related-links/recorded").glob("*.json.gz"))
        data = json.loads(gzip.decompress(source.read_bytes()))
        data["revision"] = revision(OPEN)
        with TemporaryDirectory() as tmp, redirect_stderr(StringIO()):
            path = Path(tmp) / "index.json.gz"
            path.write_bytes(gzip.compress(json.dumps(data).encode()))
            with self.assertRaises(SystemExit):
                plan(HEAD, OPEN, "--edges", str(path))

    def test_repair_overlap(self):
        previous = plan(HEAD, OPEN)
        old = {
            k: dict(passed=True, tested_at=revision(OPEN)) for k in previous["checks"]
        }
        previous.update(results=old, passed=False)
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "prior"
            path.write_text(json.dumps(previous))
            after = plan(HEAD, FIX, "--repair", str(path))
            self.assertFalse(set(previous["unknown"]) - set(after["unknown"]))
            import links

            hit = links.choose(links.load(), revision(OPEN), revision(FIX)).why
            self.assertFalse(set(after["carried"]) & set(hit))
            self.assertGreater(len(after["stale"]), 0)

    def test_orphan_gap_blocks(self):
        def gap(*a, **kw):
            one = policy.related.Plan()
            one.unknown["nobody"] = "no recorded case executes this"
            return one

        with (
            TemporaryDirectory() as tmp,
            patch("release.pristine"),
            patch("policy.related.select", side_effect=gap),
            patch("policy.changed", return_value=["probe.rs"]),
            patch("release.run", return_value={"real:walk": {"passed": True}}),
            redirect_stdout(StringIO()),
        ):
            self.assertEqual(release.main([HEAD, OPEN, "--out", tmp + "/out"]), 1)

    def test_size(self):
        with (
            TemporaryDirectory() as tmp,
            patch("release.pristine"),
            patch("release.run", return_value={}) as run,
            redirect_stdout(StringIO()),
            redirect_stderr(StringIO()),
        ):
            with self.assertRaises(SystemExit):
                release.main([HEAD, OPEN, "--out", tmp + "/out"])
            run.assert_not_called()

    def test_helper_sample(self):
        text = policy.related.source(HEAD, policy.related.HARNESS)
        line = text[: text.index("const editorOf =")].count("\n") + 1
        cases = policy.related.browser_edit(text, [(line, 1)])
        self.assertTrue(1 <= len(cases) <= 6)

    def test_both_layouts(self):
        p = plan("d9f818d31e", "2732c3c584")
        self.assertEqual(p["browser_results"], 4)

    def test_missing_groups(self):
        from probes import dependencies

        group = "group:WebKit opening probe for web/src/draftStore.ts"
        p = SimpleNamespace(checks=[group])
        self.assertEqual(
            dependencies(p, {}), {group: ["stand:legacyNavigate@webkit-phone"]}
        )

    def test_pin_mismatch_and_external_artefacts(self):
        import candidate

        for key in candidate.OVERRIDES:
            with self.assertRaises(ValueError):
                candidate.reject({key: "foreign"})
        with TemporaryDirectory() as tmp:
            folder = Path(tmp) / "packages"
            folder.mkdir()
            (folder / "commit").write_text(revision(HEAD))
            with self.assertRaisesRegex(ValueError, "revision"):
                candidate.package(tmp, revision(OPEN), "page")

    def test_forged_cached_program(self):
        import candidate

        with TemporaryDirectory() as tmp:
            env = dict(head=revision("HEAD"), work=tmp, logs=tmp)
            binary = Path(tmp) / "HOST_TEST"
            binary.write_bytes(b"old")
            row = dict(
                head=env["head"],
                program=str(binary),
                role="HOST_TEST",
                opened=False,
                sha256=candidate.checksum(binary),
            )
            binary.with_suffix(".json").write_text(json.dumps(row))
            binary.write_bytes(b"replacement")
            with self.assertRaisesRegex(ValueError, "identity"):
                candidate.program(env, "HOST_TEST", StringIO())

    def test_gap_signoff_bound_to_finding_and_head(self):
        import scope

        receipt = dict(
            head=HEAD, unknown={"file:10": "unreached branch"}, checks=[], carried={}
        )
        with TemporaryDirectory() as tmp:
            file = Path(tmp) / "decision"
            args = SimpleNamespace(sign_off=file)
            row = dict(
                head=HEAD,
                gap="file:10",
                finding="unreached branch",
                person="Example Tester",
                reason="This branch requires a retired client",
            )
            for bad in [
                dict(head=OPEN),
                dict(person=" "),
                dict(reason="ok"),
                dict(finding="other"),
            ]:
                file.write_text(json.dumps([row | bad]))
                with self.assertRaises(ValueError):
                    scope.decisions(receipt, args)
            file.write_text(json.dumps([row]))
            scope.decisions(receipt, args)
            self.assertEqual(receipt["open_gaps"], [])
            self.assertEqual(receipt["signed_off"]["file:10"], row)

    def test_width_requires_the_input(self):
        import scope

        args = SimpleNamespace(
            plan=False,
            full=False,
            wide_reason="an unrelated module reaches all callers today",
        )
        receipt = dict(
            browser_results=101, groups={"example": dict(files=["next/gui/line.ts"])}
        )
        with self.assertRaises(ValueError):
            scope.width(receipt, args)
        args.wide_reason = (
            "line.ts feeds every visible conversation and pending question"
        )
        scope.width(receipt, args)
        self.assertFalse(receipt["needs_wide_reason"])
        self.assertEqual(receipt["wide_reason"], args.wide_reason)

    def test_bun_requests_pass_receipts(self):
        with patch("focused.subprocess.run") as run:
            run.return_value.stdout = "(pass) verified [1ms]"
            focused.execute(
                "bun:next/gui/example.test.ts", {"CLAUDECODE": "1"}, StringIO(), None
            )
            self.assertNotIn("CLAUDECODE", run.call_args.kwargs["env"])

    def test_probe_needs_local_evidence(self):
        from probes import dependencies

        file = "next/crates/service/src/join/queue_lease.rs"
        group = "group:module tests " + file
        checks = {group: dict(files=[file]), "gate:other": dict(files=[file])}
        plan_obj = SimpleNamespace(checks=checks)
        self.assertEqual(dependencies(plan_obj, checks)[group], [])
        for name in [
            "a_queue_decision_rechecks_the_edit_token_in_the_write",
            "only_the_current_page_can_extend_a_live_lease",
        ]:
            checks["gate:" + name] = dict(files=[file])
        self.assertIn("build:service", dependencies(plan_obj, checks)[group])

    def test_cross_language_round_trip_requires_the_same_fields(self):
        import probes

        with (
            patch("probes.program_test", return_value='REQUEST {"text":"a"}'),
            patch("probes.subprocess.run") as run,
        ):
            run.return_value.stdout = '{"text":"b"}'
            with self.assertRaises(ValueError):
                probes.contract({}, StringIO())

    def test_unsupported_legacy_execution(self):
        p = plan(HEAD, HEAD)
        p.update(
            passed=True,
            results={
                k: dict(passed=True, tested_at=revision(HEAD)) for k in p["checks"]
            },
        )
        with (
            TemporaryDirectory() as tmp,
            redirect_stderr(StringIO()),
            patch("release.run") as run,
        ):
            path = Path(tmp) / "old"
            path.write_text(json.dumps(p))
            with self.assertRaises(SystemExit):
                release.main([HEAD, OPEN, "--repair", str(path)])
            run.assert_not_called()

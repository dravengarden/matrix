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
    def test_wrong_binary(self):
        with TemporaryDirectory() as tmp:
            fake = Path(tmp) / "old"
            fake.write_text("#!/bin/sh\necho 'test join::probe ... ok'\n")
            fake.chmod(0o755)
            with self.assertRaises(ValueError):
                focused.execute("gate:service:join::probe",
                    dict(head=revision(HEAD), SERVICE_LIB_TEST=str(fake)), StringIO(), None)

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
        old = {k: dict(passed=True, tested_at=revision(OPEN)) for k in previous["checks"]}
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
        with TemporaryDirectory() as tmp, patch("release.pristine"), patch(
            "policy.related.select", side_effect=gap
        ), patch("policy.changed", return_value=["probe.rs"]), patch("release.run", return_value={"real:walk": {"passed": True}}), redirect_stdout(StringIO()):
            self.assertEqual(release.main([HEAD, OPEN, "--out",tmp+"/out"]),1)

    def test_size(self):
        with TemporaryDirectory() as tmp, patch("release.pristine"), patch(
            "release.run", return_value={}
        ) as run, redirect_stdout(StringIO()), redirect_stderr(StringIO()):
            with self.assertRaises(SystemExit):
                release.main([HEAD, OPEN, "--out",tmp+"/out"])
            run.assert_not_called()

    def test_helper_sample(self):
        text = policy.related.source(HEAD, policy.related.HARNESS)
        line = text[:text.index("const editorOf =")].count("\n")+1
        cases = policy.related.browser_edit(text, [(line,1)])
        self.assertTrue(1 <= len(cases) <= 6)

    def test_both_layouts(self):
        p = plan("d9f818d31e", "2732c3c584")
        self.assertEqual(p["browser_results"], 4)

    def test_missing_groups(self):
        from probes import dependencies
        group = "group:WebKit opening probe for web/src/draftStore.ts"
        p = SimpleNamespace(checks=[group])
        self.assertEqual(dependencies(p, {}), {group: ["stand:legacyNavigate@webkit-phone"]})

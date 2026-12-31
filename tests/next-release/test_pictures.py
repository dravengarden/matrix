"""Exercise the real selector and the immutable baseline with no new capture."""

import hashlib
import json
import shutil
import subprocess
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import baseline
from test_policy import plan, BASE, HEAD
from picture_links import drawing, MODULES, SCREENS, select_frames


class Pictures(unittest.TestCase):
    def test_every_frame_has_local_and_style_inputs(self):
        self.assertEqual(set(baseline.references()), SCREENS)
        self.assertEqual(len(SCREENS), 148)
        for screen in SCREENS:
            inputs = drawing(screen)
            self.assertIn("web/src/theme.ts", inputs)
            self.assertIn("web/src/fonts.ts", inputs)
            self.assertTrue(any(len(MODULES[path]) < 148 for path in inputs))
            self.assertTrue(all(screen in MODULES[p] for p in inputs))
        for path in MODULES:
            self.assertTrue(Path(path).is_file(), path)

    def test_local_layout_style_and_non_page(self):
        def labels(path):
            return set(select_frames(path, "")[0])

        self.assertEqual(
            labels("web/src/settings/v4/EditorKeys.tsx"),
            {"desktop-dark-settings-editor", "desktop-light-settings-editor"},
        )
        self.assertEqual(
            labels("web/src/settings/v4/UsageQuotasSection.tsx"),
            {
                f"{d}-{t}-settings-{n}"
                for d, n in (("phone", "usage"), ("desktop", "info"))
                for t in ("light", "dark")
            },
        )
        self.assertEqual(
            labels("web/src/NoticeRow.tsx"),
            {
                f"{d}-{t}-{n}"
                for d in ("desktop", "phone")
                for t in ("light", "dark")
                for n in ("notices", "error")
            },
        )
        css = labels("web/src/mdlive/styles/inline-preview.css")
        self.assertIn("desktop-light-composer-keyboard", css)
        self.assertFalse(any(key.startswith("phone-") for key in css))
        for path in (
            "next/crates/service/src/http.rs",
            "web/src/NoticeRow.test.tsx",
            "tests/parity/screens.mjs",
        ):
            self.assertEqual(select_frames(path, ""), ({}, None))
        self.assertEqual(plan(BASE, HEAD)["omitted"]["screens"], sorted(SCREENS))
        self.assertIn("Inspector", select_frames("next/gui/selection.ts", "")[1])

    def test_plan_filter_and_full_reason(self):
        with (
            patch(
                "policy.changed", return_value=["web/src/settings/v4/EditorKeys.tsx"]
            ),
            patch("related.hunks", return_value=[(1, 1, 1, 1)]),
        ):
            # Use a synthetic hunk against a stable reference file.
            current = plan(BASE, HEAD)
            self.assertEqual(
                sorted(k for k in current["checks"] if k.startswith("picture:")),
                [
                    "picture:desktop-dark-settings-editor",
                    "picture:desktop-light-settings-editor",
                ],
            )
            self.assertIn("build:page", current["checks"])
        with patch("policy.changed", return_value=["web/src/fonts.ts"]):
            current = plan(
                BASE, HEAD, "--pictures-reason", "fonts changed in both themes"
            )
            self.assertIn("pictures", current["checks"])
            self.assertEqual(
                current["groups"]["pictures"]["links"], [current["pictures_reason"]]
            )
            self.assertFalse(current["omitted"]["screens"])

    def test_explicit_acceptance_is_per_frame_and_chained(self):
        pairs = baseline.references()
        first, second = sorted(pairs)[:2]
        row = dict(
            screen=first,
            previous=pairs[first]["new"],
            sha256="f" * 64,
            accepted=True,
            revision="a" * 40,
            decision="review fixture",
        )
        for bad in (
            dict(accepted=False),
            dict(previous="a" * 64),
            dict(decision=""),
            dict(screen="bad"),
        ):
            with self.assertRaises(ValueError):
                baseline.accepted(pairs, [{**row, **bad}])
        result = baseline.accepted(pairs, [row])
        self.assertEqual(result[first], row["sha256"])
        self.assertEqual(result[second], pairs[second]["new"])
        with self.assertRaises(ValueError):
            baseline.accepted(pairs, [row, row])

    def test_repair_reuses_only_individual_passes(self):
        from selection import revision
        from policy import repair_state

        base = revision(BASE)
        names = sorted(SCREENS)
        batch = dict(passed=False, screens_passed=names[1:], tested_at=base)
        prior = dict(
            kind="release",
            schema=1,
            head=base,
            release_base=base,
            results={"pictures": batch},
            checks=["pictures"],
            carried={},
            passed=False,
        )
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "receipt"
            path.write_text(json.dumps(prior))
            _, _, rows = repair_state(path, base, revision(HEAD))
            self.assertEqual(len(rows), 148)
            self.assertFalse(rows["picture:" + names[0]]["passed"])
            self.assertTrue(rows["picture:" + names[1]]["passed"])

    @unittest.skipUnless(
        os.getenv("PICTURE_BASELINE") and os.getenv("MATRIX_VISUAL_PLAYWRIGHT"),
        "pinned PNG decoder and baseline required",
    )
    def test_real_compare_and_one_changed_reference(self):
        from focused import pictures

        source = Path(os.environ["PICTURE_BASELINE"])
        # Replay existing pixels only. No browser, page edits or new recordings.
        frames = {"phone-light-approval", "desktop-dark-composer-keyboard"}
        run = subprocess.run
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "packages/page").mkdir(parents=True)

            def replay(cmd, **kwargs):
                if cmd[0] != "bun":
                    return run(cmd, **kwargs)
                for name in frames:
                    side = "old" if name == "phone-light-approval" else "new"
                    for suffix in ("new", "new-undimmed"):
                        shutil.copyfile(
                            source / f"{name}-{side}.png",
                            root / "pictures" / f"{name}-{suffix}.png",
                        )

            with (
                patch("candidate.package", return_value=root / "packages/page"),
                patch("focused.subprocess.run", side_effect=replay),
                (root / "log").open("w") as stream,
            ):
                changed = pictures(frames, dict(os.environ, logs=tmp, head=HEAD), stream)
            self.assertEqual(changed, {"phone-light-approval": 34684})

    @unittest.skipUnless(
        os.environ.get("PICTURE_BASELINE"), "provide the accepted picture directory"
    )
    def test_accepted_bytes_and_wrong_reference(self):
        source = Path(os.environ["PICTURE_BASELINE"])
        pairs = baseline.references()
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "out"
            baseline.stage(SCREENS, source, out)
            for name in SCREENS:
                self.assertEqual(
                    hashlib.sha256(
                        (out / (name + "-old.png")).read_bytes()
                    ).hexdigest(),
                    pairs[name]["new"],
                )
            first = min(SCREENS)
            (out / (first + "-old.png")).write_bytes(b"wrong")
            with self.assertRaises(ValueError):
                baseline.stage([first], out, Path(tmp) / "other")


if __name__ == "__main__":
    unittest.main()

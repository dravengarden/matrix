"""Rehearse the extraction on the current tree, without compiling or publishing it."""
import contextlib
from pathlib import Path
import tomllib
import unittest

import move_ledger as move


class LedgerMove(unittest.TestCase):
    def test_same_storage_and_client_on_a_second_check(self):
        if move.DEST.exists():
            move.check()
            self.check_manifests()
            return
        before = move.hashes(move.SRC / move.OLD)
        self.assertTrue(before)
        frozen = {name: (move.SRC / "ledger" / name).read_bytes()
                  for name in ("api.txt", "schema.sha256", "client.rs")}
        with move.rehearsal() as (copy, files), contextlib.chdir(copy):
            self.assertNotIn(Path("tools/tsconfig.json"), files)
            move.check()
            self.assertEqual(move.hashes(move.OUT / move.OLD), before)
            for name, data in frozen.items():
                self.assertEqual((move.OUT / "ledger" / name).read_bytes(), data)
            self.check_manifests()
        self.assertFalse(copy.exists())

    def check_manifests(self):
        manifest = tomllib.loads((move.DEST / "Cargo.toml").read_text())
        self.assertFalse(any("path" in dep for dep in manifest["dependencies"].values()
                             if isinstance(dep, dict)))
        self.assertIn("components/ledger", tomllib.loads(
            Path("Cargo.toml").read_text())["workspace"]["members"])
        self.assertIn("matrix-ledger", tomllib.loads(
            (move.STORE / "Cargo.toml").read_text())["dependencies"])

    def test_unconverted_borrow_blocks_the_move(self):
        for caller in ("let rows = tx.of::<Rows>();", "LocalCas::reader(path)"):
            with self.assertRaisesRegex(SystemExit, "unconverted ledger caller"):
                move.check_caller("new_caller.rs", caller)

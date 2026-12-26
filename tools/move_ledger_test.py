"""Rehearse the extraction on the current tree, without compiling or publishing it."""
import contextlib
from pathlib import Path
import shutil
import tempfile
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

    def test_session_callbacks_stay_scoped(self):
        if move.DEST.exists():
            self.skipTest("already extracted")
        store = move.SRC / "store"
        handle = store / "by_session.rs"
        model = store / "by_session/model_tests.rs"
        cases = store / "by_session/choice_tests.rs"
        birth = store / "session_marks/births/keyed.rs"
        with tempfile.TemporaryDirectory() as folder:
            paths = [handle, model, cases, birth, move.PURGE]
            for path in paths:
                target = Path(folder) / path
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(path, target)
            sql = move.extract(birth.read_text(), '"UPDATE core_birth_keys', '",')
            with contextlib.chdir(folder):
                move.grouped_calls()
                for path in paths:
                    move.check_caller(path, path.read_text())
                self.assertIn("self.at.check::<D>(tx)?;", handle.read_text())
                self.assertIn("tx.with_tables::<D, _>(write)", handle.read_text())
                self.assertIn("here.within(tx, |_| Ok(()))", model.read_text())
                self.assertIn('".with_tables::<"', cases.read_text())
                self.assertIn("by_session::forget(rows, session)", move.PURGE.read_text())
                self.assertIn("tx.with_tables::<Keys, _>", birth.read_text())
                self.assertIn(sql, birth.read_text())
                self.assertIn('ensure!(changed == 1,', birth.read_text())

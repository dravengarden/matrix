import contextlib
from pathlib import Path
import subprocess
import tempfile
import unittest

import check_ledger_border as border


class LedgerBorder(unittest.TestCase):
    def setUp(self):
        root = self.enterContext(tempfile.TemporaryDirectory())
        self.enterContext(contextlib.chdir(root))
        subprocess.run(["git", "init", "-q"], check=True)
        self.record = Path("components/store/src/ledger/callers.txt")
        self.record.parent.mkdir(parents=True)
        self.record.write_text("old.rs\n")
        Path("old.rs").write_text("use crate::actor_ledger;\n")
        subprocess.run(["git", "add", "."], check=True)
        subprocess.run(["git", "-c", "user.name=test", "-c", "user.email=test@example.org",
                        "commit", "-qm", "fixture"], check=True)
        subprocess.run(["git", "update-ref", "refs/remotes/origin/main", "HEAD"], check=True)

    def test_exact_path_added_after_main_accepts_new_caller(self):
        Path("new.rs").write_text("use crate::actor_ledger;\n")
        with self.assertRaisesRegex(SystemExit, "new.rs: new actor_ledger caller"):
            border.check()
        self.record.write_text("old.rs\nnew.rs\n")
        subprocess.run(["git", "add", "."], check=True)
        subprocess.run(["git", "-c", "user.name=test", "-c", "user.email=test@example.org",
                        "commit", "-qm", "add caller and reviewed entry"], check=True)
        border.check()
        Path("other").mkdir()
        Path("other/new.rs").write_text("use crate::actor_ledger;\n")
        with self.assertRaisesRegex(SystemExit, "other/new.rs: new actor_ledger caller"):
            border.check()

    def test_switch_to_facade_retires_allowance(self):
        Path("old.rs").write_text("use crate::ledger;\n")
        with self.assertRaisesRegex(SystemExit, "old.rs: remove obsolete"):
            border.check()
        self.record.write_text("")
        border.check()

    def test_extracted_inventory_and_implementation(self):
        self.record.rename(self.record.with_name("previous.txt"))
        record = Path("components/ledger/src/ledger/callers.txt")
        record.parent.mkdir(parents=True)
        record.write_text("old.rs\n")
        record.with_name("mod.rs").write_text("use crate::actor_ledger;\n")
        border.check()
        record.write_text("")
        with self.assertRaisesRegex(SystemExit, "old.rs: new actor_ledger caller"):
            border.check()

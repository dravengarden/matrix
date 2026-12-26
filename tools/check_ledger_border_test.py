import contextlib
from pathlib import Path
import tempfile
import unittest

import check_ledger_border as border


class LedgerBorder(unittest.TestCase):
    def test_new_raw_caller_is_rejected_even_if_added_to_the_list(self):
        with tempfile.TemporaryDirectory() as root, contextlib.chdir(root):
            border.git("init", "-q")
            record = Path("components/store/src/ledger/callers.txt")
            record.parent.mkdir(parents=True)
            record.write_text("old.rs\n")
            Path("old.rs").write_text("use crate::actor_ledger;\n")
            border.git("add", ".")
            tree = border.git("write-tree")
            def commit(*parents):
                return border.git("-c", "user.name=test", "-c", "user.email=test@example.org",
                                  "commit-tree", tree, "-m", "fixture", *parents)
            base = commit()
            border.git("update-ref", "refs/remotes/origin/main", base)
            border.git("update-ref", "HEAD", commit("-p", base))
            border.check()
            Path("new.rs").write_text("use crate::actor_ledger;\n")
            with self.assertRaisesRegex(SystemExit, "new.rs: new actor_ledger caller"):
                border.check()
            record.write_text("old.rs\nnew.rs\n")
            with self.assertRaisesRegex(SystemExit, "new.rs: new actor_ledger caller"):
                border.check()
            Path("new.rs").write_text("use crate::ledger;\n")
            Path("old.rs").unlink()
            record.write_text("")
            border.check()

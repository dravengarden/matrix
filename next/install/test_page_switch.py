"""Use two assembled old-off pages inside an isolated user namespace."""
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import page_switch as gate


@unittest.skipUnless(os.environ.get("PAGE_PAIR"), "requires two staged pages")
class Switch(unittest.TestCase):
    def setUp(self):
        self.old, self.new = map(Path, os.environ["PAGE_PAIR"].split(os.pathsep))
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        root = Path(self.tmp.name)
        self.updates = root / "updates"
        self.updates.mkdir()
        self.boot = dict(page=str(self.old), component_updates=str(self.updates), other=True)
        self.config = root / "config"
        self.config.write_text(json.dumps(self.boot))
        self.before = gate.digest(self.config.read_bytes())
        self.pending = self.updates / "page.pending"

    def run_switch(self, target, check=lambda _: None, verify=lambda _: None):
        return gate.switch(self.config, self.boot, 1, gate.digest(self.config.read_bytes()),
                           target, check, verify)

    def test_failed_check_never_exposes_candidate(self):
        def reject(path):
            if json.loads(path.read_bytes())["page"] == str(self.new):
                raise ValueError("wrong service")

        with patch.object(gate, "publish") as publish, self.assertRaisesRegex(ValueError, "wrong service"):
            self.run_switch(self.new, reject)
        publish.assert_not_called()
        self.assertEqual(self.before, gate.digest(self.config.read_bytes()))
        self.assertFalse(self.pending.exists())

    def test_lost_receipt_reconciles_one_choice_and_bad_health_returns(self):
        with patch.object(gate, "publish", side_effect=TimeoutError), self.assertRaises(TimeoutError):
            self.run_switch(self.new)
        self.assertTrue(self.pending.exists())
        with self.assertRaisesRegex(ValueError, "recover"):
            self.run_switch(self.old)

        def verify(page):
            if page == self.new:
                raise ValueError("bad health")
            self.assertEqual((page / "index.html").read_bytes(), (self.old / "index.html").read_bytes())
            new = json.loads((self.new / gate.LIST).read_bytes())
            self.assertLessEqual(new.items(), json.loads((page / gate.LIST).read_bytes()).items())

        with patch.object(gate, "publish"), self.assertRaisesRegex(ValueError, "bad health"):
            self.run_switch(None, verify=verify)
        self.assertFalse(self.pending.exists())
        result = json.loads(self.config.read_bytes())
        self.assertTrue(result["other"])
        verify(Path(result["page"]))
        with self.assertRaisesRegex(ValueError, "stale release"):
            gate.switch(self.config, self.boot, 1, self.before, self.new, None, None)


if __name__ == "__main__":
    unittest.main()

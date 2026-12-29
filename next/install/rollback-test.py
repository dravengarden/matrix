"""Exercise the way back using only temporary ledgers and configurations."""
import fcntl
import importlib.util
import json
import os
from pathlib import Path
import sqlite3
import sys
import tempfile
import unittest

spec = importlib.util.spec_from_file_location("rollback", Path(__file__).with_name("rollback.py"))
rollback = importlib.util.module_from_spec(spec)
spec.loader.exec_module(rollback)


class WayBack(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.target = root / "target"
        self.present = root / "present"
        (self.target / "bin").mkdir(parents=True)
        (root / "generation").write_bytes(b"generation")
        (root / "generation.lock").touch()
        self.reader(self.present)
        self.reader(self.target / "bin/service")
        self.current = root / "service.json"
        self.saved = root / "previous.json"
        self.db = root / "ledger.sqlite"
        cfg = dict(ledger=str(root), witness=str(root / "generation"), service_id="fixture")
        self.saved.write_text(json.dumps(cfg))
        self.original = json.dumps(dict(cfg, additional_origins=["https://example.invalid"]))
        self.current.write_text(self.original)
        self.execute("""
            CREATE TABLE service_replacements(session,id,decision);
            CREATE TABLE service_ops(session,id,attempt);
            CREATE TABLE service_dropped(session,id,decision);
            CREATE TABLE attempts(attempt_id,destination,epoch,outcome);
            CREATE TABLE service_projects(session);
            CREATE TABLE service_runs(session,epoch,worker,exited);
            INSERT INTO service_ops VALUES ('n-a','one','first'),('n-b','one','second');
            INSERT INTO service_replacements VALUES ('n-a','one','edited'),('n-b','one','edited');
            INSERT INTO service_dropped VALUES ('n-b','one','withdrawn');
            INSERT INTO service_runs VALUES ('legacy',1,'active',0);
        """)

    def reader(self, path):
        path.write_text(f"#!{sys.executable}\n" + """
import json, sqlite3, sys
from pathlib import Path
assert sys.argv[1] == "--check-return"
root = Path(sys.argv[2])
assert (root / "generation").read_bytes() == b"generation"
assert (root / "generation.lock").is_file()
current = Path(sys.argv[0]).name == "present"
assert ("additional_origins" in json.loads((root / "config").read_bytes())) == current
db = sqlite3.connect(root / "ledger/ledger.sqlite")
db.execute("CREATE TABLE private_copy(id)")
for (name,) in db.execute("SELECT name FROM sqlite_schema WHERE type='table'"):
    if name == "bad_current" or (not current and name.startswith(("service_closed", "agent_call_models", "service_trash_waits", "service_checkout_cleanup"))):
        if db.execute("SELECT 1 FROM " + name).fetchone():
            sys.exit(1)
print("project-ledger-v2 readable")
""")
        path.chmod(0o700)

    def test_target_contents(self):
        self.execute("DELETE FROM service_replacements")
        for table in ("service_closed", "agent_call_models", "service_trash_waits",
                      "service_checkout_cleanup", "bad_current"):
            with self.subTest(table=table):
                self.execute(f"CREATE TABLE {table}(id); INSERT INTO {table} VALUES(1)")
                self.refused("current" if table == "bad_current" else "target")
                self.execute(f"DELETE FROM {table}")
        with self.assertRaises(rollback.Refused):
            rollback.restore(self.current, self.saved, None, self.present)
        self.assertEqual(self.current.read_text(), self.original)
        rollback.restore(self.current, self.saved, self.target, self.present)

    def execute(self, sql):
        db = sqlite3.connect(self.db)
        try:
            db.executescript(sql)
        finally:
            db.close()

    def refused(self, *sessions):
        with self.assertRaises(rollback.Refused) as failure:
            rollback.restore(self.current, self.saved, self.target, self.present)
        for session in sessions:
            self.assertIn(session, str(failure.exception))
        self.assertNotIn("n-b", str(failure.exception))
        self.assertEqual(self.current.read_text(), self.original)

    def test_pending(self):
        self.refused("n-a")

    def test_project(self):
        self.execute("""
            INSERT INTO attempts VALUES ('first','n-a',1,NULL);
            INSERT INTO service_projects VALUES ('n-live'),('n-lost');
            INSERT INTO service_runs VALUES ('n-live',2,'worker',0),('n-lost',1,NULL,0);
            INSERT INTO attempts VALUES ('start','n-lost',1,'{"tag":"unknown"}');
        """)
        self.refused("n-live", "n-lost")

    def test_both(self):
        self.execute("""
            INSERT INTO service_projects VALUES ('n-live');
            INSERT INTO service_runs VALUES ('n-live',2,'worker',0);
            INSERT INTO attempts VALUES ('previous','n-live',1,'{"tag":"written"}');
        """)
        self.refused("n-a", "n-live")

    def test_automation_run(self):
        self.execute("""
            DELETE FROM service_replacements;
            CREATE TABLE automation_runs(session,state);
            INSERT INTO automation_runs VALUES ('n-run','completed');
            CREATE TABLE service_sessions(session,registration);
        """)
        self.refused("automation run")
        self.execute("""
            DELETE FROM automation_runs;
            INSERT INTO service_sessions VALUES ('n-run','{"owner":{"Automation":{"run":"n-run"}}}');
        """)
        self.refused("automation run")
        self.execute("""
            DELETE FROM service_sessions;
            CREATE TABLE automation_spent(id);
            INSERT INTO automation_spent VALUES ('old');
        """)
        self.refused("automation run")

    def test_target_reader(self):
        self.execute("""
            CREATE TABLE automation_runs(session,state);
            INSERT INTO automation_runs VALUES ('n-run','completed');
        """)
        root = self.db.parent
        target = root / "installation"
        package = root / "package"
        (package / "bin").mkdir(parents=True)
        self.reader(package / "bin/service")
        target.mkdir()
        (target / "bin").symlink_to(package / "bin")
        marker = package / "share/matrix-next/automation-reader"
        marker.parent.mkdir(parents=True)
        for value in (None, "different-version"):
            if value:
                marker.write_text(value)
            with self.assertRaisesRegex(rollback.Refused, "automation run"):
                rollback.restore(self.current, self.saved, target, self.present)
            self.assertEqual(self.current.read_text(), self.original)
        marker.write_text("automation-owner-v1\n")
        # Reader compatibility cannot waive a pending replacement.
        with self.assertRaisesRegex(rollback.Refused, "pending replacement in n-a"):
            rollback.restore(self.current, self.saved, target, self.present)
        self.assertEqual(self.current.read_text(), self.original)
        self.execute("DELETE FROM service_replacements")
        rollback.restore(self.current, self.saved, target, self.present)
        self.assertEqual(self.current.read_bytes(), self.saved.read_bytes())

    def test_safe(self):
        self.execute("""
            INSERT INTO attempts VALUES ('first','n-a',1,'{"tag":"written"}');
            INSERT INTO service_projects VALUES ('ended'),('never'),('refused');
            INSERT INTO service_runs VALUES ('ended',2,'worker',1),('never',1,NULL,0),('refused',2,NULL,0);
            INSERT INTO attempts VALUES ('past','refused',1,'{"tag":"written"}'),
                ('no','refused',2,'{"tag":"not_written","proof":"refused"}');
        """)
        before = self.db.read_bytes()
        rollback.restore(self.current, self.saved, self.target, self.present)
        self.assertEqual(self.current.read_bytes(), self.saved.read_bytes())
        self.assertEqual(self.current.stat().st_mode & 0o777, 0o600)
        self.assertEqual(self.db.read_bytes(), before)

    def test_busy_or_missing(self):
        self.execute("DELETE FROM service_replacements")
        fd = os.open(self.db.parent, os.O_DIRECTORY)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX)
            self.refused()
        finally:
            os.close(fd)
        self.execute("DROP TABLE service_runs")
        self.refused()
        self.db.unlink()
        self.refused()
        self.assertFalse(self.db.exists())


if __name__ == "__main__":
    unittest.main()

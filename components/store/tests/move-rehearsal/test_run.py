"""Synthetic inputs only. Run with python3 -IB components/store/tests/move-rehearsal/test_run.py."""
import contextlib
import io
import json
import os
from pathlib import Path
import runpy
import sqlite3
import sys
import tempfile
import unittest
from unittest.mock import patch

tool = runpy.run_path(str(Path(__file__).with_name("run.py")))


class Rehearsal(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="matrix-drill-")
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name).resolve()
        self.source = self.root / "input"
        self.dest = self.root / "current"
        for path in (self.source, self.dest):
            path.mkdir(mode=0o700)
            (path / "ledger").mkdir()
        for key in ("MAIN", "HOME"):
            with contextlib.closing(sqlite3.connect(self.source / tool[key])) as db:
                db.executescript(f"""
                    PRAGMA application_id={tool['SNAPSHOT_ID']};
                    CREATE TABLE snapshot_origin(id TEXT,taken_at_ms INTEGER);
                    INSERT INTO snapshot_origin VALUES ('same', 1000);
                    CREATE TABLE sessions(id INTEGER PRIMARY KEY, value);
                    INSERT INTO sessions VALUES(1,'private'),(3,'unchanged');
                    CREATE TABLE private_table(private_column);
                    INSERT INTO private_table VALUES (1),(1),(2);
                """)

    def change(self, key, sql):
        with contextlib.closing(sqlite3.connect(self.source / tool[key])) as db:
            db.executescript(sql)

    def rejected(self):
        with self.assertRaises(ValueError):
            tool["seed"](self.source, self.dest)
        self.assertFalse((self.dest / tool["MAIN"]).exists())

    def test_live_files_refused(self):
        for key in ("MAIN", "HOME"):
            self.change(key, "PRAGMA application_id=0")
            path = self.source / tool[key]
            before = path.read_bytes()
            self.rejected()
            self.assertEqual(path.read_bytes(), before)
            self.change(key, f"PRAGMA application_id={tool['SNAPSHOT_ID']}")

    def test_mismatched(self):
        self.change("HOME", "UPDATE snapshot_origin SET id='another'")
        self.rejected()

    def test_indirect(self):
        path = self.source / tool["MAIN"]
        other = self.root / "other"
        os.link(path, other)
        self.rejected()
        path.unlink()
        path.symlink_to(other)
        self.rejected()

    def test_active_writer(self):
        (self.source / "ledger/home.sqlite3-wal").touch()
        self.rejected()

    def test_field_identity_duplicate_count_and_redaction(self):
        tool["seed"](self.source, self.dest)
        self.change("MAIN", """INSERT INTO sessions VALUES (2,NULL);
            UPDATE sessions SET value=CAST(value AS BLOB) WHERE id=1;
            DELETE FROM private_table WHERE rowid=1;""")
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            tool["compare"](self.dest / tool["MAIN"], self.source / tool["MAIN"],
                            "back", "main", {"sessions", "value"})
        self.assertNotIn("private", output.getvalue())
        rows = {r.get("table"): r for r in map(json.loads, output.getvalue().splitlines())}
        self.assertEqual(rows["sessions"]["fields"], ["value"])
        self.assertEqual(rows["sessions"]["changed"], 1)
        self.assertEqual(rows["sessions"]["extra"], 1)
        self.assertEqual(rows["unrecognized-table"]["missing"], 1)

    def test_different_column_names(self):
        self.change("MAIN", """
            CREATE TABLE user_preferences(owner_user_id TEXT,scope TEXT,value TEXT,
                PRIMARY KEY(owner_user_id,scope));
            INSERT INTO user_preferences VALUES ('private','about','private');
            CREATE TABLE user_preference_operations(owner_user_id TEXT,operation_id TEXT);
        """)
        self.change("HOME", """
            CREATE TABLE core_preferences_documents(owner TEXT,scope TEXT,value TEXT,
                PRIMARY KEY(owner,scope));
            INSERT INTO core_preferences_documents VALUES ('private','about','changed');
            CREATE TABLE core_preferences_operations(owner TEXT,operation TEXT);
        """)
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            self.assertTrue(tool["projections"](self.source / tool["MAIN"],
                                               self.source / tool["HOME"], {"preferences"}, {"value"}))
        self.assertEqual(json.loads(output.getvalue())["fields"], ["value"])
        self.assertNotIn("private", output.getvalue())

    def test_scratch_in_source(self):
        self.rejected_nested = self.source / "nested"
        self.rejected_nested.mkdir()
        with self.assertRaises(ValueError):
            tool["seed"](self.source, self.rejected_nested)

    def test_whole_plan_on_marked_copies(self):
        worker = self.root / "offline"
        worker.write_text(f"""#!{sys.executable}
from pathlib import Path
import os, sqlite3, time
action = os.environ["MATRIX_DRILL_ACTION"]
with sqlite3.connect("ledger/home.sqlite3") as db:
    if action == "initialize":
        reply = "ok"
    elif action == "older":
        reply = "refused" if not db.execute("SELECT * FROM sessions WHERE id=4").fetchall() else "home"
    else:
        if action == "forward":
            db.execute("INSERT INTO sessions VALUES(4,'private')")
        if action == "back":
            db.execute("DELETE FROM sessions WHERE id=4")
        reply = "home" if db.execute("SELECT * FROM sessions WHERE id=4").fetchall() else "main"
Path(".ack").write_text(reply)
Path(".ack").rename(".done")
time.sleep(20)
""")
        worker.chmod(0o700)
        before = (self.source / tool["HOME"]).read_bytes()
        output = io.StringIO()
        run = tool["run"]
        with patch.dict(run.__globals__, ORDER=["catalog"]), contextlib.redirect_stdout(output):
            self.assertEqual(run(self.source, worker, worker, False), 0)
        self.assertEqual(before, (self.source / tool["HOME"]).read_bytes())
        self.assertNotIn("private", output.getvalue())
        events = list(map(json.loads, output.getvalue().splitlines()))
        self.assertEqual([r["result"] for r in events if "killed" in r],
                         ["ok", "home", "home", "refused", "main", "main"])
        self.assertEqual(events[-1]["moved"], ["catalog"])

    def test_kill_restore_and_restart(self):
        tool["seed"](self.source, self.dest)
        worker = self.root / "fake"
        worker.write_text(f"""#!{sys.executable}
import os, time
from pathlib import Path
action = os.environ["MATRIX_DRILL_ACTION"]
mark = Path("moved")
if action == "forward":
    mark.touch()
if action == "back":
    mark.unlink()
reply = "home" if mark.exists() else "refused" if action == "older" else "main"
Path(".ack").write_text(reply)
Path(".ack").rename(".done")
time.sleep(20)
""")
        worker.chmod(0o700)
        probe = self.root / "probe"
        tool["snapshot"](self.dest, probe)
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            for phase, expected in (("forward", "home"), ("verify", "home"),
                                    ("older", "refused"), ("back", "main")):
                path = probe if phase == "older" else self.dest
                self.assertEqual(tool["step"](path, worker, phase, "catalog"), expected)
        self.assertTrue(all(row["killed"] for row in map(json.loads, output.getvalue().splitlines())))


if __name__ == "__main__":
    unittest.main()

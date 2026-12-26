"""The storm guard must not size its load from only part of a session."""
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


class GuardLoad(unittest.TestCase):
    def test_refuses_moved_rows_before_emitting_load(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "main.sqlite"
            db = sqlite3.connect(path)
            self.addCleanup(db.close)
            db.executescript("""
                CREATE TABLE settings(key);
                CREATE TABLE agent_api_operations(owner_user_id, operation_id);
                CREATE TABLE prompt_dispatches(session_id, dispatched_at_ms, origin);
                INSERT INTO prompt_dispatches VALUES ('s', unixepoch()*1000, '"owner"');
                CREATE TABLE turn_cache_facts(session_id, occurred_at_ms, provider, provider_account_id);
                CREATE TABLE managed_agent_calls(parent_session_id, child_session_id, document);
                CREATE TABLE session_agents(session_id, provider, provider_account_id, agent_no);
                CREATE TABLE events(session_id, seq, ts_ms, payload);
            """)

            def load():
                return subprocess.run(
                    [sys.executable, Path(__file__).with_name("guard-load.py"), path, "as-it-was"],
                    capture_output=True, text=True, check=False,
                )

            original = load()
            self.assertEqual(original.returncode, 0, original.stderr)
            self.assertTrue(original.stdout)
            for marker in [
                "INSERT INTO settings VALUES ('transcript_ledger:session:gone')",
                "INSERT INTO settings VALUES ('session_ledger:session:s')",
                "INSERT INTO agent_api_operations VALUES ('matrix.moved','calls')",
                "INSERT INTO agent_api_operations VALUES ('matrix.moved','tasks')",
            ]:
                with self.subTest(marker=marker):
                    db.executescript("DELETE FROM settings; DELETE FROM agent_api_operations;" + marker)
                    result = load()
                    self.assertEqual(result.stdout, "")
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn("transcript_unavailable", result.stderr)

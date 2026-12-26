"""Exercise the snapshot reader without starting a provider."""
import sqlite3
import tempfile
import unittest
from pathlib import Path

from claude_permission_replay import collect


class PermissionSnapshot(unittest.TestCase):
    def test_only_pre_ledger_snapshots_without_archives(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "copy.sqlite"
            db = sqlite3.connect(path)
            db.executescript("""
                CREATE TABLE _sqlx_migrations(version, success);
                INSERT INTO _sqlx_migrations VALUES (123,1);
                CREATE TABLE agent_api_operations(owner_user_id);
                CREATE TABLE settings(key);
                CREATE TABLE sessions(id, provider, execution_binding);
                CREATE TABLE events(session_id, seq, ts_ms, payload);
                CREATE TABLE archived_lineage_segments(segment_id);
                CREATE TABLE archived_lineage_events(segment_id);
            """)
            db.close()
            before = path.read_bytes()
            self.assertEqual(collect(path), [])
            self.assertEqual(path.read_bytes(), before)
            for statement in [
                "INSERT INTO archived_lineage_segments VALUES ('gone')",
                "INSERT INTO archived_lineage_events VALUES ('gone')",
                "INSERT INTO settings VALUES ('transcript_ledger:session:gone')",
                "INSERT INTO agent_api_operations VALUES ('matrix.moved')",
                "UPDATE _sqlx_migrations SET version=124",
                "DROP TABLE _sqlx_migrations",
            ]:
                with self.subTest(statement=statement):
                    copy = Path(directory) / "other.sqlite"
                    copy.write_bytes(before)
                    with sqlite3.connect(copy) as other:
                        other.execute(statement)
                    other.close()
                    with self.assertRaisesRegex(RuntimeError, "transcript_unavailable"):
                        collect(copy)


if __name__ == "__main__":
    unittest.main()

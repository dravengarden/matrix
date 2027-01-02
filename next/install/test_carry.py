import json
import sqlite3
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from carry import plan


class Carry(unittest.TestCase):
    def test_only_what_the_new_system_runs_is_in_the_plan(self):
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        db.executescript("""CREATE TABLE agents(owner_user_id,id,name,archived,current_revision);
            CREATE TABLE agent_revisions(owner_user_id,agent_id,revision,payload);
            CREATE TABLE session_folders(name,defaults_json,trashed_at_ms,position);
            CREATE TABLE user_preferences(scope,value);""")

        def agent(id, backend, account, archived=0, model="m", **policy):
            db.execute("INSERT INTO agents VALUES('me',?,?,?,2)", (id, "name-" + id, archived))
            for revision in (1, 2):
                db.execute("INSERT INTO agent_revisions VALUES('me',?,?,?)", (id, revision, json.dumps(dict(
                    backend_id=backend, account_id=account, model=model if revision == 2 else "old", effort="high", override_policy=policy))))
        agent("a", "codex.openai", "one", preset="codex/x")
        agent("b", "antigravity.google", "two", model=None, allow_session_override=True)
        agent("c", "claude-code.anthropic", "three")
        agent("d", "codex.openai", "one", archived=1)
        for name, since, defaults in (
                ("Work", None, dict(provider="codex", default_agent_id="a", project="p", machine="here", runtime_machine="far")),
                ("Other", None, dict(provider="claude-code")), ("Gone", 1, dict(project="p")), ("Plain", None, {})):
            db.execute("INSERT INTO session_folders VALUES(?,?,?,0)", (name, json.dumps(defaults), since))
        db.execute("INSERT INTO user_preferences VALUES('about',?)", (json.dumps(dict(values=dict(
            usage_order=["three", "two", "one"], usage_top_bar_hidden=["two::g", "three"]))),))
        left = []
        made = plan(db, {"here": "here-next"}, left.append)
        self.assertEqual(made, {
            "agents": [dict(name="name-a", provider="codex", model="m", effort="high", allow_session_override=False),
                       dict(name="name-b", provider="antigravity", model=None, effort=None, allow_session_override=True)],
            "folders": [dict(name="Work", agent="name-a", defaults=[dict(field="project", value="p"), dict(field="provider", value="codex"),
                                                                    dict(field="machine", value="here-next")])],
            "usage_order": ["antigravity", "codex"], "usage_top_bar_hidden": ["antigravity::g"]})
        self.assertEqual(left, ["agent name-c", "agent name-d", "folder Work: runtime_machine far", "folder Other: claude-code",
                                "usage_order: an account of another provider", "usage_top_bar_hidden: an account of another provider"])


if __name__ == "__main__":
    unittest.main()

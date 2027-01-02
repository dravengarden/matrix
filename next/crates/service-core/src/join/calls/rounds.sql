-- What the child of a managed call reads. One row for each call whose files
-- the Machine copies afresh, and for each review that is bound to a base.
CREATE TABLE IF NOT EXISTS agent_read_rounds(
 call TEXT PRIMARY KEY REFERENCES agent_calls(call),
 input BLOB NOT NULL,
 worktree INTEGER NOT NULL CHECK(worktree IN (0,1)),
 revision TEXT, identity TEXT UNIQUE, refusal TEXT, outcome TEXT,
 reused TEXT
) STRICT;

-- Children that never read again. Their Machine removes the copy.
CREATE TABLE IF NOT EXISTS agent_read_ends(
 child TEXT PRIMARY KEY REFERENCES service_sessions(session),
 removed INTEGER NOT NULL CHECK(removed IN (0,1))
) STRICT;
CREATE INDEX IF NOT EXISTS agent_read_left ON agent_read_ends(child) WHERE removed=0;

CREATE TABLE IF NOT EXISTS agent_calls(
 call TEXT PRIMARY KEY,
 caller TEXT NOT NULL REFERENCES service_sessions(session),
 operation TEXT NOT NULL, input_digest TEXT NOT NULL,
 cancel_operation TEXT, cancel_digest TEXT,
 purpose TEXT NOT NULL CHECK(purpose IN ('task','review')),
 account TEXT NOT NULL, child TEXT NOT NULL REFERENCES service_sessions(session),
 prompt TEXT NOT NULL, text_digest TEXT NOT NULL, created_ms INTEGER NOT NULL,
 state TEXT NOT NULL DEFAULT 'open' CHECK(state IN ('open','finished','failed','stopped','unclear','needs_person')),
 ended_ms INTEGER, notice_text TEXT,
 notice TEXT NOT NULL DEFAULT 'none' CHECK(notice IN ('none','owed','queued','dropped')),
 CHECK(caller<>child),
 CHECK((state='open' AND ended_ms IS NULL AND notice='none' AND notice_text IS NULL)
    OR (state<>'open' AND ended_ms IS NOT NULL AND notice<>'none' AND notice_text IS NOT NULL)),
 UNIQUE(caller,operation), UNIQUE(caller,cancel_operation), UNIQUE(child,prompt)
) STRICT;
CREATE UNIQUE INDEX IF NOT EXISTS agent_call_active ON agent_calls(child) WHERE state='open';
CREATE UNIQUE INDEX IF NOT EXISTS agent_call_text ON agent_calls(account,text_digest) WHERE state='open';
CREATE INDEX IF NOT EXISTS agent_call_children ON agent_calls(caller,child);
CREATE INDEX IF NOT EXISTS agent_call_time ON agent_calls(created_ms);
CREATE INDEX IF NOT EXISTS agent_call_budget ON agent_calls(caller,created_ms);
-- Accepted stops that their turn may still have to hear of.
CREATE INDEX IF NOT EXISTS agent_call_stops ON agent_calls(account)
 WHERE cancel_operation IS NOT NULL AND state IN ('open','unclear','needs_person');
-- Calls that wait for a person, in the order of their rows.
CREATE INDEX IF NOT EXISTS agent_call_waits ON agent_calls(account) WHERE state='needs_person';
CREATE INDEX IF NOT EXISTS agent_call_due ON agent_calls(notice) WHERE notice='owed';

-- Per-attempt deadlines survive restart and unrelated session activity.
CREATE TABLE IF NOT EXISTS agent_call_wait(
 attempt TEXT PRIMARY KEY REFERENCES attempts(attempt_id), since_ms INTEGER NOT NULL
) STRICT;

-- Only a new child's creation receipt fixes its launch contract.
-- A continuation never changes it. Earlier children have no row.
CREATE TABLE IF NOT EXISTS agent_call_models(
 session TEXT PRIMARY KEY REFERENCES service_sessions(session), preset TEXT
) STRICT;

-- Rollback readers must keep these children out of normal worktree launch.
CREATE TABLE IF NOT EXISTS agent_image_rounds(
 call TEXT PRIMARY KEY REFERENCES agent_calls(call),
 binding BLOB NOT NULL, artifacts BLOB, failure TEXT,
 CHECK(artifacts IS NULL OR failure IS NULL)
) STRICT;

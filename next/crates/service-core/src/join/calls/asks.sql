-- A call that names a preset for the owner, from the ask to the end of its
-- start. A call that was accepted has its own row in agent_calls.
CREATE TABLE IF NOT EXISTS agent_call_asks(
 call TEXT PRIMARY KEY,
 caller TEXT NOT NULL REFERENCES service_sessions(session),
 child TEXT NOT NULL REFERENCES service_sessions(session),
 operation TEXT NOT NULL, digest TEXT NOT NULL, start BLOB NOT NULL,
 provider TEXT NOT NULL, purpose TEXT NOT NULL, preset TEXT NOT NULL, summary TEXT NOT NULL,
 created_ms INTEGER NOT NULL, seen_ms INTEGER NOT NULL, decided_ms INTEGER,
 revision INTEGER NOT NULL,
 state TEXT NOT NULL DEFAULT 'waiting' CHECK(state IN ('waiting','once','declined')),
 settled INTEGER NOT NULL DEFAULT 0 CHECK(settled IN (0,1)),
 notice_text TEXT,
 notice TEXT NOT NULL DEFAULT 'none' CHECK(notice IN ('none','owed','queued','dropped')),
 CHECK((state='waiting')=(decided_ms IS NULL)),
 CHECK(notice='none' OR notice_text IS NOT NULL)
) STRICT;
CREATE INDEX IF NOT EXISTS agent_call_ask ON agent_call_asks(caller,operation);
CREATE INDEX IF NOT EXISTS agent_call_ask_open ON agent_call_asks(caller) WHERE state='waiting';
CREATE INDEX IF NOT EXISTS agent_call_ask_due ON agent_call_asks(state) WHERE state='once' AND settled=0;
CREATE INDEX IF NOT EXISTS agent_call_ask_notice ON agent_call_asks(notice) WHERE notice='owed';

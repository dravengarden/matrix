-- The Store copies the rows of the last 30 days from the main database.
CREATE TABLE session_cache_events (
    session_id TEXT NOT NULL,
    event_id TEXT NOT NULL,
    owner_user_id TEXT NOT NULL,
    provider TEXT NOT NULL,
    account_id TEXT NOT NULL,
    native_session_id TEXT,
    turn_id TEXT,
    agent_no INTEGER CHECK (agent_no >= 1),
    at_ms INTEGER NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('request_observed', 'wake_classified', 'shadow_chain', 'ttl_observation')),
    payload TEXT NOT NULL,
    PRIMARY KEY (session_id, event_id, kind)
);
CREATE INDEX session_cache_events_owner_time ON session_cache_events (owner_user_id, at_ms DESC);
CREATE INDEX session_cache_events_time ON session_cache_events (at_ms);
CREATE INDEX session_cache_events_session_kind_time ON session_cache_events (session_id, kind, at_ms DESC);
CREATE INDEX session_cache_events_turn ON session_cache_events (session_id, turn_id, at_ms);

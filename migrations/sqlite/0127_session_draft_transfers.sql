-- What a session has answered to each move of a draft between it and the
-- Trash, by the ID the library gave that attempt (chg-n24pzc). An answer never
-- changes, and is kept until the session is purged.
CREATE TABLE session_draft_transfers (
    transfer_id TEXT PRIMARY KEY CHECK (length(transfer_id) > 0),
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    record TEXT NOT NULL,
    answered_at_ms INTEGER NOT NULL,
    -- Set once the library has acted on the answer.
    ended_at_ms INTEGER
);
CREATE INDEX session_draft_transfers_session_idx
    ON session_draft_transfers (session_id);

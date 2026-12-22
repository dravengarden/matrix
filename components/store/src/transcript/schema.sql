CREATE TABLE IF NOT EXISTS transcript_sessions (
    session_id TEXT PRIMARY KEY,
    owner TEXT NOT NULL DEFAULT 'hub' CHECK(owner IN ('hub','actor')),
    next_seq INTEGER NOT NULL CHECK(next_seq>=0),
    -- A fork may read the rows below the floor, so they never change.
    freeze_floor INTEGER NOT NULL DEFAULT 0 CHECK(freeze_floor>=0),
    -- The session's own transcript starts here. Older rows only serve forks.
    cleared_before INTEGER NOT NULL DEFAULT 0 CHECK(cleared_before>=0)
) STRICT;
CREATE TABLE IF NOT EXISTS transcript_rows (
    session_id TEXT NOT NULL REFERENCES transcript_sessions ON DELETE CASCADE,
    seq INTEGER NOT NULL CHECK(seq>=0),
    -- Later events can still change an open row; NULL means closed.
    open_kind TEXT CHECK(open_kind IN ('text','tool')),
    anchor_key TEXT,
    -- The latest worker events joined into the row.
    worker_epoch TEXT, first_runtime_seq INTEGER, last_runtime_seq INTEGER,
    payload TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY(session_id,seq)
) STRICT;
CREATE INDEX IF NOT EXISTS transcript_open_rows ON transcript_rows(session_id,seq)
    WHERE open_kind IS NOT NULL;
CREATE INDEX IF NOT EXISTS transcript_anchor_rows ON transcript_rows(session_id,anchor_key,seq)
    WHERE anchor_key IS NOT NULL;
CREATE TABLE IF NOT EXISTS transcript_positions (
    session_id TEXT NOT NULL REFERENCES transcript_sessions ON DELETE CASCADE,
    worker_epoch TEXT NOT NULL,
    durable_seq INTEGER NOT NULL CHECK(durable_seq>0),
    PRIMARY KEY(session_id,worker_epoch)
) STRICT, WITHOUT ROWID;
-- Worker events the position passed without storing them.
CREATE TABLE IF NOT EXISTS transcript_skipped (
    session_id TEXT NOT NULL REFERENCES transcript_sessions ON DELETE CASCADE,
    worker_epoch TEXT NOT NULL,
    first_seq INTEGER NOT NULL, through_seq INTEGER NOT NULL CHECK(through_seq>=first_seq),
    reason TEXT NOT NULL CHECK(reason IN ('handover','owner_accepted')),
    recorded_at_ms INTEGER NOT NULL,
    PRIMARY KEY(session_id,worker_epoch,first_seq)
) STRICT, WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS transcript_ops (
    id INTEGER PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES transcript_sessions ON DELETE CASCADE,
    op_id TEXT NOT NULL, seq INTEGER NOT NULL,
    UNIQUE(session_id,op_id)
) STRICT;
CREATE INDEX IF NOT EXISTS transcript_recent_ops ON transcript_ops(session_id,id);
CREATE TABLE IF NOT EXISTS transcript_inbox (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL REFERENCES transcript_sessions ON DELETE CASCADE,
    source TEXT NOT NULL, row_seq INTEGER NOT NULL, decision TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL, consumed_at_ms INTEGER,
    UNIQUE(session_id,source)
) STRICT;
CREATE INDEX IF NOT EXISTS transcript_pending ON transcript_inbox(id) WHERE consumed_at_ms IS NULL;

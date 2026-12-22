CREATE TABLE core_transcript_sessions (
    session_id TEXT PRIMARY KEY,
    owner TEXT NOT NULL DEFAULT 'hub' CHECK(owner IN ('hub','actor')),
    -- The rows are being copied, and the Hub still keeps the transcript.
    importing INTEGER NOT NULL DEFAULT 0 CHECK(importing IN (0,1)),
    next_seq INTEGER NOT NULL CHECK(next_seq>=0),
    -- A fork may read the rows below the floor, so they never change.
    freeze_floor INTEGER NOT NULL DEFAULT 0 CHECK(freeze_floor>=0),
    -- The session's own transcript starts here. Older rows only serve forks.
    cleared_before INTEGER NOT NULL DEFAULT 0 CHECK(cleared_before>=0),
    -- What the projection of the next event depends on, as JSON.
    projection TEXT NOT NULL,
    -- A deleted session stays only while a fork reads some of its rows.
    deleted_at_ms INTEGER
) STRICT;
CREATE TABLE core_transcript_rows (
    session_id TEXT NOT NULL REFERENCES core_transcript_sessions ON DELETE CASCADE,
    seq INTEGER NOT NULL CHECK(seq>=0),
    -- Later events can still change an open row; NULL means closed.
    open_kind TEXT CHECK(open_kind IN ('text','tool')),
    anchor_key TEXT,
    -- The latest worker events joined into the row.
    worker_epoch TEXT, first_runtime_seq INTEGER, last_runtime_seq INTEGER,
    -- What readers look for, out of the content: SQL cannot look into Objects.
    event_kind TEXT NOT NULL, update_kind TEXT, cmid TEXT,
    -- A large row is an Object, named by its digest.
    payload TEXT, object TEXT,
    created_at_ms INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY(session_id,seq),
    CHECK((payload IS NULL)<>(object IS NULL))
) STRICT;
CREATE INDEX core_transcript_kinds
    ON core_transcript_rows(session_id,event_kind,update_kind,seq);
CREATE INDEX core_transcript_cmids ON core_transcript_rows(session_id,cmid,seq)
    WHERE cmid IS NOT NULL;
CREATE INDEX core_transcript_open_rows ON core_transcript_rows(session_id,seq)
    WHERE open_kind IS NOT NULL;
CREATE INDEX core_transcript_anchor_rows ON core_transcript_rows(session_id,anchor_key,seq)
    WHERE anchor_key IS NOT NULL;
-- The images that a row names. The collector of images keeps these.
CREATE TABLE core_transcript_images (
    session_id TEXT NOT NULL, seq INTEGER NOT NULL, name TEXT NOT NULL,
    PRIMARY KEY(session_id,seq,name),
    FOREIGN KEY(session_id,seq) REFERENCES core_transcript_rows ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
CREATE TABLE core_transcript_positions (
    session_id TEXT NOT NULL REFERENCES core_transcript_sessions ON DELETE CASCADE,
    worker_epoch TEXT NOT NULL,
    durable_seq INTEGER NOT NULL CHECK(durable_seq>0),
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY(session_id,worker_epoch)
) STRICT, WITHOUT ROWID;
-- Worker events the position passed without storing them.
CREATE TABLE core_transcript_skipped (
    session_id TEXT NOT NULL REFERENCES core_transcript_sessions ON DELETE CASCADE,
    worker_epoch TEXT NOT NULL,
    first_seq INTEGER NOT NULL, through_seq INTEGER NOT NULL CHECK(through_seq>=first_seq),
    reason TEXT NOT NULL
        CHECK(reason IN ('handover','owner_accepted','refused','retries_exhausted')),
    recorded_at_ms INTEGER NOT NULL,
    PRIMARY KEY(session_id,worker_epoch,first_seq)
) STRICT, WITHOUT ROWID;
CREATE TABLE core_transcript_ops (
    id INTEGER PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES core_transcript_sessions ON DELETE CASCADE,
    op_id TEXT NOT NULL, seq INTEGER NOT NULL,
    UNIQUE(session_id,op_id)
) STRICT;
CREATE INDEX core_transcript_recent_ops ON core_transcript_ops(session_id,id);
CREATE TABLE core_transcript_inbox (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL REFERENCES core_transcript_sessions ON DELETE CASCADE,
    source TEXT NOT NULL, row_seq INTEGER NOT NULL,
    -- A large one, with a prompt's images, is an Object.
    decision TEXT, object TEXT,
    created_at_ms INTEGER NOT NULL, consumed_at_ms INTEGER,
    UNIQUE(session_id,source),
    CHECK((decision IS NULL)<>(object IS NULL))
) STRICT;
-- The same as core_transcript_images, for the content of a decision.
CREATE TABLE core_transcript_inbox_images (
    session_id TEXT NOT NULL, source TEXT NOT NULL, name TEXT NOT NULL,
    PRIMARY KEY(session_id,source,name),
    FOREIGN KEY(session_id,source)
        REFERENCES core_transcript_inbox(session_id,source) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
CREATE INDEX core_transcript_pending ON core_transcript_inbox(id) WHERE consumed_at_ms IS NULL;
-- The rows of `session_id` that the session `fork_id` reads. They stay until
-- the fork gives them up, also when `session_id` is cleared or deleted.
CREATE TABLE core_transcript_forks (
    session_id TEXT NOT NULL REFERENCES core_transcript_sessions,
    fork_id TEXT NOT NULL,
    from_seq INTEGER NOT NULL, before_seq INTEGER NOT NULL CHECK(before_seq>=from_seq),
    PRIMARY KEY(session_id,fork_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX core_transcript_fork_reads ON core_transcript_forks(fork_id);

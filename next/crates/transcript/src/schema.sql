CREATE TABLE IF NOT EXISTS transcript_heads (
    session TEXT NOT NULL,
    epoch TEXT NOT NULL,
    applied INTEGER NOT NULL DEFAULT 0,
    received INTEGER NOT NULL,
    observed INTEGER NOT NULL,
    bytes INTEGER NOT NULL CHECK(bytes >= 0),
    PRIMARY KEY(session, epoch),
    CHECK(0 <= applied AND applied <= received AND received <= observed)
) STRICT, WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS transcript_events (
    session TEXT NOT NULL,
    epoch TEXT NOT NULL,
    seq INTEGER NOT NULL CHECK(seq > 0),
    frame TEXT NOT NULL,
    PRIMARY KEY(session, epoch, seq),
    FOREIGN KEY(session, epoch) REFERENCES transcript_heads(session, epoch)
) STRICT, WITHOUT ROWID;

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

CREATE TABLE IF NOT EXISTS transcript_numbers (
    session TEXT NOT NULL,
    epoch TEXT NOT NULL,
    seq INTEGER NOT NULL,
    number INTEGER NOT NULL CHECK(number BETWEEN 1 AND 9007199254740991),
    PRIMARY KEY(session, number),
    UNIQUE(session, epoch, seq),
    FOREIGN KEY(session, epoch, seq) REFERENCES transcript_events(session, epoch, seq)
) STRICT, WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS transcript_opaque (
    session TEXT NOT NULL,
    epoch TEXT NOT NULL,
    seq INTEGER NOT NULL,
    PRIMARY KEY(session, epoch, seq),
    FOREIGN KEY(session, epoch, seq) REFERENCES transcript_events(session, epoch, seq)
) STRICT, WITHOUT ROWID;

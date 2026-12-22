-- Additive only, like delivery.sql: an earlier release must open this ledger
-- and keep committing to it. `log` keeps one small row per receipt for as
-- long as anything refers to that receipt. What the transition did is here
-- and can be pruned without touching receipts or outstanding work.
CREATE TABLE IF NOT EXISTS history (
    receipt INTEGER PRIMARY KEY REFERENCES log,
    actor TEXT NOT NULL, revision INTEGER NOT NULL,
    -- The input and what the actor made of it. NULL if the host gave none.
    record BLOB,
    -- The whole state, in a snapshot only.
    state BLOB
) STRICT;
CREATE INDEX IF NOT EXISTS history_revision ON history(actor,revision);
CREATE INDEX IF NOT EXISTS history_snapshots ON history(actor,revision) WHERE state IS NOT NULL;
-- Objects whose last reference went away at at_ms. Each row counts as one
-- reference until the grace period ends, so an earlier release, which only
-- looks at the count, keeps the bytes as well.
CREATE TABLE IF NOT EXISTS released_objects (digest TEXT PRIMARY KEY, at_ms INTEGER NOT NULL) STRICT;
CREATE INDEX IF NOT EXISTS released_objects_at ON released_objects(at_ms);
-- Tables of Rust Core live beside the actors' ones, named core_<domain>_*.
CREATE TABLE IF NOT EXISTS core_domains (name TEXT PRIMARY KEY, steps INTEGER NOT NULL) STRICT;
CREATE TABLE IF NOT EXISTS core_objects (
    domain TEXT NOT NULL, holder TEXT NOT NULL, digest TEXT NOT NULL REFERENCES objects,
    PRIMARY KEY(domain,holder,digest)
) STRICT, WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS core_objects_digest ON core_objects(digest);
-- Pruning looks a receipt or digest up in each of these.
CREATE INDEX IF NOT EXISTS log_objects_receipt ON log_objects(receipt);
CREATE INDEX IF NOT EXISTS log_objects_digest ON log_objects(digest);
CREATE INDEX IF NOT EXISTS messages_receipt ON messages(receipt);
CREATE INDEX IF NOT EXISTS wakes_receipt ON wakes(receipt);
CREATE INDEX IF NOT EXISTS deliveries_receipt ON deliveries(receipt);

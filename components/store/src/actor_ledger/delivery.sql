-- Only additive objects belong here, and user_version stays at 1: a rolled
-- back Controller must open this ledger and keep committing to it. It writes
-- messages and wakes without knowing this queue, so triggers fill the queue.
CREATE TABLE IF NOT EXISTS actor_components (actor TEXT PRIMARY KEY, component TEXT NOT NULL) STRICT;
CREATE TABLE IF NOT EXISTS deliveries (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    -- An ID can be issued again after a restore, but never in the same epoch.
    epoch INTEGER NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('message','wake','effect')),
    receipt INTEGER NOT NULL, recipient TEXT NOT NULL, payload BLOB NOT NULL,
    at_ms INTEGER NOT NULL, due_at_ms INTEGER NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    parked INTEGER NOT NULL DEFAULT 0 CHECK(parked IN (0,1)),
    error TEXT
) STRICT;
CREATE INDEX IF NOT EXISTS deliveries_due ON deliveries(parked,due_at_ms,id);
CREATE INDEX IF NOT EXISTS deliveries_recipient ON deliveries(recipient,parked,due_at_ms,id);
CREATE TABLE IF NOT EXISTS effect_schedule (
    effect_id TEXT PRIMARY KEY, attempts INTEGER NOT NULL DEFAULT 0,
    due_at_ms INTEGER NOT NULL DEFAULT 0,
    reported INTEGER NOT NULL DEFAULT 0 CHECK(reported IN (0,1)), error TEXT
) STRICT;
CREATE INDEX IF NOT EXISTS effects_unsettled ON effects(receipt) WHERE charged IS NULL;
CREATE TRIGGER IF NOT EXISTS deliver_message AFTER INSERT ON messages BEGIN
    INSERT INTO deliveries(epoch,kind,receipt,recipient,payload,at_ms,due_at_ms)
    SELECT epoch,'message',NEW.receipt,NEW.recipient,NEW.payload,0,0 FROM home;
END;
CREATE TRIGGER IF NOT EXISTS deliver_wake AFTER INSERT ON wakes BEGIN
    INSERT INTO deliveries(epoch,kind,receipt,recipient,payload,at_ms,due_at_ms)
    SELECT epoch,'wake',NEW.receipt,(SELECT actor FROM log WHERE receipt=NEW.receipt),
        NEW.payload,NEW.at_ms,NEW.at_ms FROM home;
END;

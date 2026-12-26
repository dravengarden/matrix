-- Additive only, like delivery.sql. What each lane has used, and what is held.
-- A lane is an actor (`actor`) with one source of its input (`source`). Balances
-- of the whole Home have the actor ''. No row means a full balance.
CREATE TABLE IF NOT EXISTS guard_balances (
    actor TEXT NOT NULL, source TEXT NOT NULL,
    -- In parts of a point, as of at_ms. See guard.rs.
    used INTEGER NOT NULL CHECK(used>=0), at_ms INTEGER NOT NULL,
    -- New whenever it was full. A point is only given back to the balance it came from.
    generation INTEGER NOT NULL,
    PRIMARY KEY(actor,source)
) STRICT, WITHOUT ROWID;
-- The latest time that anything was paid at. The guard's time never goes back.
CREATE TABLE IF NOT EXISTS guard_clock (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1), at_ms INTEGER NOT NULL,
    -- The last one given to a balance.
    generation INTEGER NOT NULL
) STRICT;
INSERT OR IGNORE INTO guard_clock VALUES(1,0,0);
-- A lane at zero. It is not served.
CREATE TABLE IF NOT EXISTS guard_holds (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    actor TEXT NOT NULL, source TEXT NOT NULL, reason TEXT NOT NULL,
    -- The points used when it was held.
    points INTEGER NOT NULL, held_at_ms INTEGER NOT NULL,
    -- When it goes on by itself. NULL: not before the owner releases it.
    until_ms INTEGER,
    -- 0: only noted. Nothing waits before the ledger is marked for the guard.
    enforced INTEGER NOT NULL CHECK(enforced IN (0,1)),
    UNIQUE(actor,source,reason)
) STRICT;
-- What the owner is to be told, written with the hold itself. A release leaves
-- it. An ID is never issued again, so a late mark cannot silence a later alarm.
CREATE TABLE IF NOT EXISTS guard_alarms (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    lane TEXT NOT NULL, reason TEXT NOT NULL,
    -- The kinds of both sides, such as `notices>session`. No names.
    operation TEXT NOT NULL,
    -- Of the receiver, if it is one of a session.
    session_id TEXT,
    count INTEGER NOT NULL, pending INTEGER NOT NULL, held_at_ms INTEGER NOT NULL,
    -- 0: it went on, and would have waited.
    enforced INTEGER NOT NULL CHECK(enforced IN (0,1)),
    -- 1: only the owner lets it go on. 0: it does so by itself.
    waits INTEGER NOT NULL CHECK(waits IN (0,1)),
    -- The row of guard_holds. NULL: nothing is held, so nothing says when it ends.
    hold INTEGER,
    -- Written in the commit that removes the hold.
    ended_at_ms INTEGER,
    told_at_ms INTEGER, end_told_at_ms INTEGER
) STRICT;
CREATE INDEX IF NOT EXISTS guard_alarms_untold ON guard_alarms(id)
    WHERE told_at_ms IS NULL OR (ended_at_ms IS NOT NULL AND end_told_at_ms IS NULL);
CREATE INDEX IF NOT EXISTS guard_alarms_open ON guard_alarms(hold) WHERE ended_at_ms IS NULL;
-- Tries of an entry that were nobody's failure, such as a Pack that is away.
CREATE TABLE IF NOT EXISTS guard_tries (
    delivery INTEGER PRIMARY KEY, unavailable INTEGER NOT NULL CHECK(unavailable>0)
) STRICT;
CREATE TRIGGER IF NOT EXISTS guard_tries_end AFTER DELETE ON deliveries BEGIN
    DELETE FROM guard_tries WHERE delivery=OLD.id;
END;
-- Automatic prompts on their way, who paid for them, and the generations of those balances.
CREATE TABLE IF NOT EXISTS guard_prompts (
    effect TEXT PRIMARY KEY, session TEXT NOT NULL, account TEXT,
    session_generation INTEGER NOT NULL, account_generation INTEGER
) STRICT, WITHOUT ROWID;

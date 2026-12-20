CREATE TABLE IF NOT EXISTS home (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    epoch INTEGER NOT NULL,
    daily_limit INTEGER NOT NULL CHECK(daily_limit>=0)
) STRICT;
CREATE TABLE IF NOT EXISTS deleted (actor TEXT PRIMARY KEY) STRICT;
CREATE TABLE IF NOT EXISTS revoked (device TEXT PRIMARY KEY, generation INTEGER NOT NULL) STRICT;
CREATE TABLE IF NOT EXISTS actors (
    actor TEXT PRIMARY KEY, owner_scope TEXT NOT NULL, revision INTEGER NOT NULL, state BLOB NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS log (
    receipt INTEGER PRIMARY KEY, actor TEXT NOT NULL REFERENCES actors,
    revision INTEGER NOT NULL, state BLOB NOT NULL, UNIQUE(actor,revision)
) STRICT;
CREATE TABLE IF NOT EXISTS seen_ops (
    owner_scope TEXT NOT NULL, op_id TEXT NOT NULL, request_digest BLOB NOT NULL,
    created_at_ms INTEGER NOT NULL, receipt INTEGER NOT NULL UNIQUE REFERENCES log,
    PRIMARY KEY(owner_scope,op_id)
) STRICT;
CREATE INDEX IF NOT EXISTS retention ON seen_ops(created_at_ms);
CREATE TABLE IF NOT EXISTS messages (
    receipt INTEGER NOT NULL REFERENCES log, recipient TEXT NOT NULL, payload BLOB NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS wakes (
    receipt INTEGER NOT NULL REFERENCES log, at_ms INTEGER NOT NULL, payload BLOB NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS objects (
    digest TEXT PRIMARY KEY, refcount INTEGER NOT NULL CHECK(refcount>0)
) STRICT;
CREATE TABLE IF NOT EXISTS log_objects (
    receipt INTEGER NOT NULL REFERENCES log, digest TEXT NOT NULL REFERENCES objects
) STRICT;
CREATE TABLE IF NOT EXISTS budget (
    day INTEGER PRIMARY KEY, reserved INTEGER NOT NULL CHECK(reserved>=0),
    settled INTEGER NOT NULL CHECK(settled>=0)
) STRICT;
CREATE TABLE IF NOT EXISTS effects (
    effect_id TEXT PRIMARY KEY, receipt INTEGER NOT NULL REFERENCES log,
    class INTEGER NOT NULL CHECK(class IN (1,2,3)), payload BLOB NOT NULL,
    day INTEGER NOT NULL REFERENCES budget, cost INTEGER NOT NULL CHECK(cost>=0),
    attempt_generation INTEGER NOT NULL DEFAULT 0,
    execution TEXT NOT NULL DEFAULT 'Prepared',
    outcome TEXT NOT NULL DEFAULT 'NotSent',
    may_have_sent INTEGER NOT NULL DEFAULT 0,
    charged INTEGER
) STRICT;
CREATE INDEX IF NOT EXISTS by_receipt ON effects(receipt);
CREATE TABLE IF NOT EXISTS bindings (
    object_ref TEXT PRIMARY KEY, scope_ref TEXT NOT NULL, owner_actor TEXT NOT NULL REFERENCES actors,
    generation INTEGER NOT NULL, expires_at_ms INTEGER NOT NULL
) STRICT;

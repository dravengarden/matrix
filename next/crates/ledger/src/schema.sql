-- Adapted from actor_ledger/{schema,delivery}.sql at 68e580ad7ad79c634f211474a3e522253b27a265.
PRAGMA user_version=1;
CREATE TABLE home (
 singleton INTEGER PRIMARY KEY CHECK(singleton=1),
 generation BLOB NOT NULL CHECK(length(generation)=32),
 blocked INTEGER NOT NULL CHECK(blocked IN (0,1))
) STRICT;
INSERT INTO home VALUES(1,randomblob(32),0);

-- The full turn includes state, log and every proposed output. Index the
-- dispatchable rows separately, in the same transaction as the input position.
CREATE TABLE log (
 receipt INTEGER PRIMARY KEY, actor TEXT NOT NULL, revision INTEGER NOT NULL,
 input_id TEXT NOT NULL, source_pos INTEGER NOT NULL, body BLOB NOT NULL,
 UNIQUE(actor,revision), UNIQUE(actor,input_id), UNIQUE(actor,source_pos)
) STRICT;
CREATE TABLE deliveries (
 id INTEGER PRIMARY KEY, recipient TEXT NOT NULL, input_id TEXT NOT NULL,
 payload BLOB NOT NULL, due_at_ms INTEGER NOT NULL CHECK(due_at_ms>=0),
 origin INTEGER REFERENCES log, consumed INTEGER REFERENCES log,
 UNIQUE(recipient,input_id)
) STRICT;
CREATE INDEX deliveries_recipient ON deliveries(recipient,due_at_ms,id) WHERE consumed IS NULL;
CREATE TABLE effects (
 effect_id TEXT PRIMARY KEY, receipt INTEGER NOT NULL REFERENCES log,
 payload BLOB NOT NULL
) STRICT;
CREATE INDEX by_receipt ON effects(receipt);

-- A row is the durable reservation. It is never deleted or made ready again.
CREATE TABLE attempts (
 attempt_id TEXT PRIMARY KEY REFERENCES effects(effect_id),
 scope TEXT NOT NULL, number INTEGER NOT NULL CHECK(number BETWEEN 1 AND 9007199254740991),
 destination TEXT NOT NULL, epoch INTEGER NOT NULL CHECK(epoch>=0),
 item INTEGER UNIQUE REFERENCES deliveries, outcome BLOB,
 UNIQUE(scope,number)
) STRICT;
CREATE INDEX by_destination ON attempts(destination,scope);
CREATE INDEX unsettled ON attempts(attempt_id) WHERE outcome IS NULL;
CREATE TABLE snapshots (
 scope TEXT PRIMARY KEY, revision INTEGER NOT NULL CHECK(revision>0), state BLOB NOT NULL
) STRICT;

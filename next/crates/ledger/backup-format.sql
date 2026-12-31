-- Separate disposable container, never installed in the service ledger.
PRAGMA journal_mode=OFF;
PRAGMA synchronous=OFF;
PRAGMA cache_size=-2048;
CREATE TABLE "{format}"(part INTEGER PRIMARY KEY, data BLOB NOT NULL) STRICT;
BEGIN;

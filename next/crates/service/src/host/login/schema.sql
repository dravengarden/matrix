CREATE TABLE IF NOT EXISTS native_logins(
scope TEXT NOT NULL, request TEXT PRIMARY KEY, generation INTEGER NOT NULL,
binding TEXT NOT NULL, who TEXT NOT NULL, created INTEGER NOT NULL,
state TEXT NOT NULL CHECK(state IN ('sending','sent','completed','cancelled','failed')),
identity_hash TEXT, UNIQUE(scope,generation),
CHECK((state='completed')=(identity_hash IS NOT NULL)));
CREATE UNIQUE INDEX IF NOT EXISTS native_pending ON native_logins(scope)
WHERE state IN ('sending','sent');

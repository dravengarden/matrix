CREATE TABLE cardea_v4_logins (
    request_id TEXT PRIMARY KEY NOT NULL,
    receipt_jti TEXT NOT NULL UNIQUE
);
CREATE TABLE cardea_v4_proofs (
    audience TEXT NOT NULL,
    principal_id TEXT NOT NULL,
    jti TEXT NOT NULL,
    retain_until INTEGER NOT NULL,
    PRIMARY KEY (audience, principal_id, jti)
);
CREATE INDEX cardea_v4_proof_expiry ON cardea_v4_proofs(retain_until);

CREATE TABLE cardea_v4_intents (
    intent_id TEXT PRIMARY KEY NOT NULL,
    binding TEXT NOT NULL,
    request_id TEXT UNIQUE,
    receipt_jti TEXT UNIQUE,
    expected_revision INTEGER,
    deadline INTEGER,
    started INTEGER NOT NULL DEFAULT 0 CHECK (started IN (0, 1)),
    CHECK (receipt_jti IS NULL OR request_id IS NOT NULL),
    CHECK ((receipt_jti IS NULL) = (expected_revision IS NULL)),
    CHECK (deadline IS NULL OR receipt_jti IS NOT NULL),
    CHECK (started = 0 OR deadline IS NOT NULL)
);

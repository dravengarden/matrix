-- The accepted journal is immutable. Only delivery cursors move.
CREATE TABLE portolan_audit (
    revision BIGINT PRIMARY KEY CHECK (revision > 0),
    owner_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    digest TEXT NOT NULL,
    actor TEXT NOT NULL,
    privileged BOOLEAN NOT NULL,
    accepted_ms BIGINT NOT NULL,
    projection TEXT NOT NULL,
    UNIQUE (owner_id, operation_id)
);
CREATE TABLE portolan_outbox (
    revision BIGINT PRIMARY KEY REFERENCES portolan_audit(revision),
    commit_oid TEXT,
    pushed BOOLEAN NOT NULL DEFAULT FALSE
);
CREATE TABLE portolan_watermark (
    singleton BIGINT PRIMARY KEY CHECK (singleton = 1),
    accepted BIGINT NOT NULL DEFAULT 0,
    exported BIGINT NOT NULL DEFAULT 0,
    pushed BIGINT NOT NULL DEFAULT 0,
    CHECK (accepted >= exported AND exported >= pushed AND pushed >= 0)
);
ALTER TABLE automation_notification_prefs ADD COLUMN revision BIGINT NOT NULL DEFAULT 1;
ALTER TABLE routes ADD COLUMN revision BIGINT NOT NULL DEFAULT 1;
ALTER TABLE settings ADD COLUMN revision BIGINT NOT NULL DEFAULT 1;
ALTER TABLE automation_notification_prefs ADD COLUMN binding_id TEXT;
CREATE UNIQUE INDEX portolan_notification_binding ON automation_notification_prefs(owner_user_id, binding_id);
ALTER TABLE routes ADD COLUMN pinned_revisions TEXT;

-- Standalone Machine browsers (chg-9c8gx3): owner-created general-purpose
-- browsers that belong to no Provider account, browser share or legacy card.
-- The Machine keys each one by a Controller-derived browser key in its own
-- hash domain; the key is never stored here or shown to clients. The
-- placement (machine_id, instance_id) is fixed at creation. deleting_ms and
-- revoke_operation_id fence a deletion until the Machine confirms it;
-- pending_reset_* holds a Clear data request until it settles.
CREATE TABLE standalone_browsers (
    owner_user_id TEXT NOT NULL,
    browser_id TEXT NOT NULL,
    label TEXT NOT NULL,
    machine_id TEXT NOT NULL,
    instance_id TEXT NOT NULL,
    start_url TEXT,
    start_navigation_ms BIGINT,
    folder_id TEXT,
    position BIGINT NOT NULL,
    profile_revision BIGINT NOT NULL DEFAULT 0,
    pending_reset_request_id TEXT,
    pending_reset_expected_revision BIGINT,
    created_ms BIGINT NOT NULL,
    revision BIGINT NOT NULL,
    deleting_ms BIGINT,
    revoke_operation_id TEXT,
    PRIMARY KEY (owner_user_id, browser_id)
);
CREATE INDEX standalone_browsers_machine ON standalone_browsers (machine_id);
-- Owner-scoped receipts of standalone browser mutations (create, update,
-- delete): a replay with the same request hash answers the stored result.
CREATE TABLE standalone_browser_operations (
    owner_user_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    request_hash TEXT NOT NULL,
    result TEXT NOT NULL,
    created_ms BIGINT NOT NULL,
    PRIMARY KEY (owner_user_id, operation_id)
);

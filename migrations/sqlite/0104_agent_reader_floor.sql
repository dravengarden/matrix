-- Preserve signed JSON text, including duplicate keys for rejection by readers.
-- No defaults or backfill. Account membership is checked against the registry.
CREATE TABLE account_metadata (
    owner_user_id TEXT NOT NULL REFERENCES provider_account_registries(owner_user_id),
    account_id TEXT NOT NULL,
    vendor TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('subscription', 'api_key')),
    credential_schema TEXT NOT NULL,
    custody TEXT NOT NULL CHECK (custody IN ('portable', 'machine_native')),
    credential_lifecycle TEXT NOT NULL CHECK (credential_lifecycle IN
        ('unset', 'ready', 'expiring', 'needs_reauth', 'revoking', 'revoked')),
    identity_version INTEGER NOT NULL,
    identity_scope TEXT NOT NULL,
    fingerprint TEXT,
    PRIMARY KEY (owner_user_id, account_id)
);
CREATE TABLE agents (
    owner_user_id TEXT NOT NULL,
    id TEXT NOT NULL,
    name TEXT NOT NULL,
    archived INTEGER NOT NULL CHECK (archived IN (0,1)),
    current_revision INTEGER NOT NULL CHECK (current_revision > 0),
    PRIMARY KEY (owner_user_id, id)
);
CREATE TABLE agent_revisions (
    owner_user_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    schema_version INTEGER NOT NULL,
    payload TEXT NOT NULL,
    PRIMARY KEY (owner_user_id, agent_id, revision),
    FOREIGN KEY (owner_user_id, agent_id) REFERENCES agents(owner_user_id, id)
);
CREATE TABLE routes (
    owner_user_id TEXT NOT NULL,
    id TEXT NOT NULL,
    role TEXT NOT NULL,
    class TEXT NOT NULL,
    schema_version INTEGER NOT NULL,
    agent_ids TEXT NOT NULL,
    PRIMARY KEY (owner_user_id, id)
);
CREATE TABLE binding_snapshots (
    owner_user_id TEXT NOT NULL,
    id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    agent_revision INTEGER NOT NULL,
    schema_version INTEGER NOT NULL,
    payload TEXT NOT NULL,
    digest TEXT NOT NULL,
    PRIMARY KEY (owner_user_id, id),
    FOREIGN KEY (owner_user_id, agent_id, agent_revision)
        REFERENCES agent_revisions(owner_user_id, agent_id, revision)
);
CREATE TABLE automation_revision_bindings (
    revision_id TEXT PRIMARY KEY NOT NULL REFERENCES automation_revisions(id) ON DELETE CASCADE,
    owner_user_id TEXT NOT NULL,
    snapshot_id TEXT NOT NULL,
    digest_version INTEGER NOT NULL,
    snapshot_digest TEXT NOT NULL,
    FOREIGN KEY (owner_user_id, snapshot_id) REFERENCES binding_snapshots(owner_user_id, id)
);
ALTER TABLE session_agents ADD COLUMN agent_id TEXT;
ALTER TABLE session_agents ADD COLUMN agent_revision INTEGER;
ALTER TABLE session_agents ADD COLUMN backend_id TEXT;

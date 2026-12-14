-- Null identifies creation intents predating policy enforcement.
ALTER TABLE sessions ADD COLUMN required_policy_schema BIGINT CHECK (required_policy_schema = 1);
ALTER TABLE session_agents ADD COLUMN policy_digest TEXT;
ALTER TABLE session_agents ADD COLUMN policy_snapshot TEXT;

CREATE TABLE skills (
    owner_user_id TEXT NOT NULL,
    id TEXT NOT NULL,
    revision BIGINT NOT NULL CHECK (revision > 0),
    schema_version BIGINT NOT NULL CHECK (schema_version = 1),
    payload TEXT NOT NULL,
    digest TEXT NOT NULL CHECK (length(digest) = 64),
    archived BOOLEAN NOT NULL,
    PRIMARY KEY (owner_user_id, id, revision)
);
CREATE TABLE agent_skills (
    owner_user_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    agent_revision BIGINT NOT NULL,
    resource_id TEXT NOT NULL,
    resource_revision BIGINT NOT NULL,
    constraints TEXT,
    PRIMARY KEY (owner_user_id, agent_id, agent_revision, resource_id),
    FOREIGN KEY (owner_user_id, agent_id, agent_revision)
        REFERENCES agent_revisions(owner_user_id, agent_id, revision),
    FOREIGN KEY (owner_user_id, resource_id, resource_revision)
        REFERENCES skills(owner_user_id, id, revision)
);
CREATE INDEX agent_skills_references ON agent_skills(owner_user_id, resource_id, resource_revision);

CREATE TABLE mcp_servers (
    owner_user_id TEXT NOT NULL,
    id TEXT NOT NULL,
    revision BIGINT NOT NULL CHECK (revision > 0),
    schema_version BIGINT NOT NULL CHECK (schema_version = 1),
    payload TEXT NOT NULL,
    digest TEXT NOT NULL CHECK (length(digest) = 64),
    archived BOOLEAN NOT NULL,
    PRIMARY KEY (owner_user_id, id, revision)
);
CREATE TABLE agent_mcp_servers (
    owner_user_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    agent_revision BIGINT NOT NULL,
    resource_id TEXT NOT NULL,
    resource_revision BIGINT NOT NULL,
    constraints TEXT,
    PRIMARY KEY (owner_user_id, agent_id, agent_revision, resource_id),
    FOREIGN KEY (owner_user_id, agent_id, agent_revision)
        REFERENCES agent_revisions(owner_user_id, agent_id, revision),
    FOREIGN KEY (owner_user_id, resource_id, resource_revision)
        REFERENCES mcp_servers(owner_user_id, id, revision)
);
CREATE INDEX agent_mcp_servers_references ON agent_mcp_servers(owner_user_id, resource_id, resource_revision);

CREATE TABLE policy_profiles (
    owner_user_id TEXT NOT NULL,
    id TEXT NOT NULL,
    revision BIGINT NOT NULL CHECK (revision > 0),
    schema_version BIGINT NOT NULL CHECK (schema_version = 1),
    payload TEXT NOT NULL,
    digest TEXT NOT NULL CHECK (length(digest) = 64),
    archived BOOLEAN NOT NULL,
    PRIMARY KEY (owner_user_id, id, revision)
);
CREATE TABLE agent_policy_profiles (
    owner_user_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    agent_revision BIGINT NOT NULL,
    resource_id TEXT NOT NULL,
    resource_revision BIGINT NOT NULL,
    constraints TEXT,
    PRIMARY KEY (owner_user_id, agent_id, agent_revision, resource_id),
    FOREIGN KEY (owner_user_id, agent_id, agent_revision)
        REFERENCES agent_revisions(owner_user_id, agent_id, revision),
    FOREIGN KEY (owner_user_id, resource_id, resource_revision)
        REFERENCES policy_profiles(owner_user_id, id, revision)
);
CREATE INDEX agent_policy_profiles_references ON agent_policy_profiles(owner_user_id, resource_id, resource_revision);

-- Reserved by the Controller before provider registration. Consumed by the
-- same transaction that writes the authoritative creation row.
CREATE TABLE session_policy_intents (
    session_id TEXT PRIMARY KEY NOT NULL,
    owner_user_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    agent_revision BIGINT NOT NULL,
    required_policy_schema BIGINT NOT NULL CHECK (required_policy_schema = 1),
    inputs TEXT NOT NULL,
    FOREIGN KEY (owner_user_id, agent_id, agent_revision)
        REFERENCES agent_revisions(owner_user_id, agent_id, revision)
);

-- Append-only catalog. References always include the owner and exact revision.
CREATE TABLE providers (
    owner_user_id TEXT NOT NULL, id TEXT NOT NULL, revision BIGINT NOT NULL CHECK (revision > 0),
    provider_key TEXT NOT NULL, descriptor_digest TEXT NOT NULL CHECK (length(descriptor_digest)=64),
    payload TEXT NOT NULL,
    PRIMARY KEY(owner_user_id,id,revision),
    UNIQUE(owner_user_id,provider_key,revision)
);
CREATE TABLE models (
    owner_user_id TEXT NOT NULL, id TEXT NOT NULL, revision BIGINT NOT NULL CHECK (revision > 0),
    payload TEXT NOT NULL,
    PRIMARY KEY(owner_user_id,id,revision)
);
CREATE TABLE offerings (
    owner_user_id TEXT NOT NULL, id TEXT NOT NULL, revision BIGINT NOT NULL CHECK (revision > 0),
    provider_id TEXT NOT NULL, provider_revision BIGINT NOT NULL,
    model_id TEXT NOT NULL, model_revision BIGINT NOT NULL, payload TEXT NOT NULL,
    PRIMARY KEY(owner_user_id,id,revision),
    FOREIGN KEY(owner_user_id,provider_id,provider_revision) REFERENCES providers(owner_user_id,id,revision),
    FOREIGN KEY(owner_user_id,model_id,model_revision) REFERENCES models(owner_user_id,id,revision)
);
CREATE TABLE agent_offering_shortlists (
    owner_user_id TEXT NOT NULL, agent_id TEXT NOT NULL, agent_revision BIGINT NOT NULL,
    offering_id TEXT NOT NULL, offering_revision BIGINT NOT NULL, is_default BOOLEAN NOT NULL,
    PRIMARY KEY(owner_user_id,agent_id,agent_revision,offering_id),
    FOREIGN KEY(owner_user_id,agent_id,agent_revision) REFERENCES agent_revisions(owner_user_id,agent_id,revision),
    FOREIGN KEY(owner_user_id,offering_id,offering_revision) REFERENCES offerings(owner_user_id,id,revision)
);
CREATE UNIQUE INDEX one_default_offering ON agent_offering_shortlists(owner_user_id,agent_id,agent_revision) WHERE is_default;

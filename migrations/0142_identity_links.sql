-- Presentation only. Neither endpoint owns the other's credentials.
CREATE TABLE identity_links (
    owner_user_id TEXT NOT NULL,
    member_identity_id TEXT NOT NULL,
    primary_identity_id TEXT NOT NULL,
    vendor TEXT NOT NULL,
    PRIMARY KEY(owner_user_id, member_identity_id),
    CHECK(member_identity_id <> primary_identity_id),
    FOREIGN KEY(owner_user_id, member_identity_id, vendor)
        REFERENCES identities(owner_user_id, identity_id, vendor),
    FOREIGN KEY(owner_user_id, primary_identity_id, vendor)
        REFERENCES identities(owner_user_id, identity_id, vendor)
);
CREATE INDEX identity_links_root ON identity_links(owner_user_id, primary_identity_id);

CREATE TABLE identity_link_operations (
    owner_user_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    actor TEXT NOT NULL,
    request TEXT NOT NULL,
    before_id TEXT NOT NULL,
    after_id TEXT NOT NULL,
    result TEXT NOT NULL,
    PRIMARY KEY(owner_user_id, operation_id)
);

-- Trusted observation evidence only. Keys are vendor-qualified by the verifier.
CREATE TABLE quota_observation_pools (
    owner_user_id TEXT NOT NULL,
    quota_pool_id TEXT NOT NULL,
    meter TEXT NOT NULL CHECK (meter <> '' AND meter <> 'unknown'),
    observed_at_ms BIGINT NOT NULL,
    verified_pool_key TEXT NOT NULL CHECK (length(trim(verified_pool_key)) > 0),
    PRIMARY KEY(owner_user_id, quota_pool_id, meter, observed_at_ms),
    FOREIGN KEY(owner_user_id, quota_pool_id) REFERENCES quota_pools(owner_user_id, quota_pool_id)
);

ALTER TABLE turn_cache_facts ADD COLUMN agent_id TEXT;
ALTER TABLE turn_cache_facts ADD COLUMN agent_revision BIGINT;
UPDATE turn_cache_facts AS f SET agent_id=a.agent_id, agent_revision=a.agent_revision
FROM session_agents a JOIN sessions s ON s.id=a.session_id
WHERE f.session_id=a.session_id AND f.owner_user_id=s.owner_user_id
  AND f.session_created_at_ms=round(extract(epoch FROM s.created_at) * 1000)::bigint
  AND f.agent_no=a.agent_no AND f.provider=a.provider
  AND f.provider_account_id=a.provider_account_id
  AND a.agent_id IS NOT NULL AND a.agent_revision > 0;

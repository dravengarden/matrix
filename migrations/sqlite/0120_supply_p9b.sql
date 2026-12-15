-- P9-B specialized tool grants, atomic cost holds, Tier 3 custom endpoints,
-- and passive spend attribution ledger (req-v2p902, req-v2p906, req-v2p907).
CREATE TABLE specialized_tool_grants (
    owner_user_id TEXT NOT NULL,
    grant_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    agent_revision BIGINT NOT NULL CHECK (agent_revision > 0),
    tool_id TEXT NOT NULL,
    tool_revision BIGINT NOT NULL CHECK (tool_revision > 0),
    task TEXT NOT NULL CHECK (task IN ('apply', 'embed')),
    offering_id TEXT NOT NULL,
    offering_revision BIGINT NOT NULL CHECK (offering_revision > 0),
    account_id TEXT NOT NULL,
    credential_generation BIGINT NOT NULL CHECK (credential_generation > 0),
    entitlement_id TEXT NOT NULL,
    expires_at_ms BIGINT NOT NULL CHECK (expires_at_ms > 0),
    cap_usd_micros BIGINT NOT NULL CHECK (cap_usd_micros > 0),
    spent_usd_micros BIGINT NOT NULL DEFAULT 0 CHECK (spent_usd_micros >= 0),
    held_usd_micros BIGINT NOT NULL DEFAULT 0 CHECK (held_usd_micros >= 0),
    revoked BOOLEAN NOT NULL DEFAULT FALSE,
    created_at_ms BIGINT NOT NULL CHECK (created_at_ms > 0),
    revoked_at_ms BIGINT CHECK (revoked_at_ms IS NULL OR revoked_at_ms > 0),
    PRIMARY KEY (owner_user_id, grant_id),
    CHECK (spent_usd_micros + held_usd_micros <= cap_usd_micros),
    FOREIGN KEY (owner_user_id, agent_id, agent_revision) REFERENCES agent_revisions(owner_user_id, agent_id, revision),
    FOREIGN KEY (owner_user_id, offering_id, offering_revision) REFERENCES offerings(owner_user_id, id, revision)
);
CREATE TABLE specialized_tool_holds (
    owner_user_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    grant_id TEXT NOT NULL,
    task TEXT NOT NULL CHECK (task IN ('apply', 'embed')),
    reserved_usd_micros BIGINT NOT NULL CHECK (reserved_usd_micros > 0),
    settled_usd_micros BIGINT CHECK (settled_usd_micros IS NULL OR settled_usd_micros >= 0),
    state TEXT NOT NULL CHECK (state IN ('held', 'uncertain', 'settled', 'released')),
    receipt_id TEXT,
    created_at_ms BIGINT NOT NULL CHECK (created_at_ms > 0),
    updated_at_ms BIGINT NOT NULL CHECK (updated_at_ms > 0),
    PRIMARY KEY (owner_user_id, operation_id),
    FOREIGN KEY (owner_user_id, grant_id) REFERENCES specialized_tool_grants(owner_user_id, grant_id)
);
CREATE TABLE custom_endpoints (
    owner_user_id TEXT NOT NULL,
    provider_key TEXT NOT NULL,
    revision BIGINT NOT NULL CHECK (revision > 0),
    label TEXT NOT NULL,
    base_url TEXT NOT NULL,
    origin TEXT NOT NULL,
    path TEXT NOT NULL,
    protocol TEXT NOT NULL CHECK (protocol IN ('openai_chat', 'openai_responses', 'anthropic_messages')),
    credential_generation BIGINT NOT NULL CHECK (credential_generation > 0),
    models_json TEXT NOT NULL,
    descriptor_digest TEXT NOT NULL CHECK (length(descriptor_digest) = 64),
    created_at_ms BIGINT NOT NULL CHECK (created_at_ms > 0),
    PRIMARY KEY (owner_user_id, provider_key, revision)
);
CREATE TABLE passive_spend_ledger (
    owner_user_id TEXT NOT NULL,
    receipt_id TEXT NOT NULL,
    contribution_key TEXT NOT NULL,
    account_id TEXT NOT NULL,
    entitlement_id TEXT,
    provider_key TEXT,
    offering_id TEXT,
    offering_revision BIGINT CHECK (offering_revision IS NULL OR offering_revision > 0),
    model_id TEXT,
    runtime TEXT,
    agent_id TEXT,
    pricing_revision BIGINT CHECK (pricing_revision IS NULL OR pricing_revision > 0),
    downstream_host TEXT,
    cost_provenance TEXT NOT NULL CHECK (cost_provenance IN ('reported', 'estimated', 'unknown')),
    cost_usd_micros BIGINT CHECK (
        (cost_provenance = 'unknown' AND cost_usd_micros IS NULL)
        OR (cost_provenance <> 'unknown' AND cost_usd_micros IS NOT NULL AND cost_usd_micros >= 0)
    ),
    billing_mode TEXT NOT NULL CHECK (billing_mode IN ('api_usd', 'subscription')),
    charge_kind TEXT NOT NULL CHECK (charge_kind IN ('turn', 'tool')),
    input_tokens BIGINT CHECK (input_tokens IS NULL OR input_tokens >= 0),
    output_tokens BIGINT CHECK (output_tokens IS NULL OR output_tokens >= 0),
    recorded_at_ms BIGINT NOT NULL CHECK (recorded_at_ms > 0),
    PRIMARY KEY (owner_user_id, receipt_id, contribution_key)
);

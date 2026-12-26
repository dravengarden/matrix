CREATE TABLE core_account_registry_browser_pending_navigations (
    request_id TEXT PRIMARY KEY,
    owner_user_id TEXT NOT NULL,
    browser_key TEXT NOT NULL,
    machine_id TEXT NOT NULL,
    instance_id TEXT NOT NULL,
    incarnation BIGINT NOT NULL,
    observed_at_ms BIGINT NOT NULL,
    started_at_ms BIGINT NOT NULL
);

CREATE INDEX core_account_registry_idx_browser_pending_navigations_machine
    ON core_account_registry_browser_pending_navigations (machine_id);

CREATE INDEX core_account_registry_idx_browser_pending_navigations_owner_key
    ON core_account_registry_browser_pending_navigations (owner_user_id, browser_key);

CREATE TABLE core_account_registry_browser_placements (
    owner_user_id TEXT NOT NULL,
    account_id TEXT NOT NULL,
    machine_id TEXT NOT NULL,
    instance_id TEXT NOT NULL,
    profile_revision BIGINT NOT NULL DEFAULT 1,
    last_open_ms BIGINT NOT NULL,
    PRIMARY KEY (owner_user_id, account_id, machine_id)
);

CREATE TABLE core_account_registry_identity_link_operations (
    owner_user_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    actor TEXT NOT NULL,
    request TEXT NOT NULL,
    before_id TEXT NOT NULL,
    after_id TEXT NOT NULL,
    result TEXT NOT NULL,
    PRIMARY KEY(owner_user_id, operation_id)
);

CREATE TABLE core_account_registry_provider_account_grants (
    owner_user_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    request_hash TEXT NOT NULL,
    value TEXT NOT NULL,
    PRIMARY KEY (owner_user_id, operation_id)
);

CREATE TABLE core_account_registry_provider_account_operations (
    owner_user_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    request_hash TEXT NOT NULL,
    result TEXT NOT NULL,
    PRIMARY KEY (owner_user_id, operation_id)
);

CREATE TABLE core_account_registry_provider_account_agent_stops (
    owner_user_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    agent_no INTEGER NOT NULL CHECK (agent_no >= 1),
    value TEXT NOT NULL,
    PRIMARY KEY (owner_user_id, operation_id, session_id, agent_no),
    FOREIGN KEY (owner_user_id, operation_id)
        REFERENCES core_account_registry_provider_account_operations(owner_user_id, operation_id)
);

CREATE TABLE core_account_registry_rows (
    owner_user_id TEXT PRIMARY KEY,
    revision BIGINT NOT NULL DEFAULT 0 CHECK (revision >= 0),
    value TEXT NOT NULL
);

CREATE TABLE core_account_registry_account_metadata (
    owner_user_id TEXT NOT NULL REFERENCES core_account_registry_rows(owner_user_id),
    account_id TEXT NOT NULL,
    vendor TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('subscription', 'api_key')),
    credential_schema TEXT NOT NULL,
    custody TEXT NOT NULL CHECK (custody IN ('portable', 'machine_native')),
    credential_lifecycle TEXT NOT NULL CHECK (credential_lifecycle IN
        ('unset', 'ready', 'expiring', 'needs_reauth', 'revoking', 'revoked')),
    identity_version INTEGER NOT NULL,
    identity_scope TEXT NOT NULL,
    fingerprint TEXT, agent_initiated_use TEXT CHECK (agent_initiated_use IN ('deny', 'allow')),
    PRIMARY KEY (owner_user_id, account_id)
);

CREATE TABLE core_account_registry_identities (
    owner_user_id TEXT NOT NULL REFERENCES core_account_registry_rows(owner_user_id),
    identity_id TEXT NOT NULL,
    vendor TEXT NOT NULL,
    handle TEXT,
    display_label TEXT NOT NULL,
    source_account_id TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    PRIMARY KEY (owner_user_id, identity_id),
    UNIQUE (owner_user_id, source_account_id),
    UNIQUE (owner_user_id, identity_id, vendor)
);

CREATE TABLE core_account_registry_entitlements (
    owner_user_id TEXT NOT NULL,
    entitlement_id TEXT NOT NULL,
    identity_id TEXT NOT NULL,
    vendor TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('subscription', 'api_key')),
    source_account_id TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    PRIMARY KEY (owner_user_id, entitlement_id),
    UNIQUE (owner_user_id, source_account_id),
    FOREIGN KEY (owner_user_id, identity_id, vendor)
        REFERENCES core_account_registry_identities(owner_user_id, identity_id, vendor)
);

CREATE TABLE core_account_registry_identity_links (
    owner_user_id TEXT NOT NULL,
    member_identity_id TEXT NOT NULL,
    primary_identity_id TEXT NOT NULL,
    vendor TEXT NOT NULL,
    PRIMARY KEY(owner_user_id, member_identity_id),
    CHECK(member_identity_id <> primary_identity_id),
    FOREIGN KEY(owner_user_id, member_identity_id, vendor)
        REFERENCES core_account_registry_identities(owner_user_id, identity_id, vendor),
    FOREIGN KEY(owner_user_id, primary_identity_id, vendor)
        REFERENCES core_account_registry_identities(owner_user_id, identity_id, vendor)
);

CREATE INDEX core_account_registry_identity_links_root ON core_account_registry_identity_links(owner_user_id, primary_identity_id);

CREATE TABLE core_account_registry_provider_account_stops (
    owner_user_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    value TEXT NOT NULL,
    PRIMARY KEY (owner_user_id, operation_id, session_id),
    FOREIGN KEY (owner_user_id, operation_id)
        REFERENCES core_account_registry_provider_account_operations(owner_user_id, operation_id)
);

CREATE TABLE core_account_registry_provider_accounts (
    owner_user_id TEXT NOT NULL,
    account_id TEXT NOT NULL,
    entitlement_id TEXT,
    PRIMARY KEY (owner_user_id, account_id),
    FOREIGN KEY (owner_user_id, account_id)
        REFERENCES core_account_registry_account_metadata(owner_user_id, account_id) ON DELETE CASCADE,
    FOREIGN KEY (owner_user_id, entitlement_id)
        REFERENCES core_account_registry_entitlements(owner_user_id, entitlement_id)
);

CREATE INDEX core_account_registry_provider_accounts_by_entitlement ON core_account_registry_provider_accounts(owner_user_id, entitlement_id);

CREATE TABLE core_account_registry_provider_browser_share_bindings (
    owner_user_id TEXT NOT NULL,
    share_id TEXT NOT NULL,
    family TEXT NOT NULL,
    member TEXT NOT NULL,
    PRIMARY KEY (owner_user_id, share_id, family)
);

CREATE TABLE core_account_registry_provider_browser_share_members (
    owner_user_id TEXT NOT NULL,
    member TEXT NOT NULL,
    share_id TEXT NOT NULL,
    family TEXT NOT NULL,
    PRIMARY KEY (owner_user_id, member),
    UNIQUE (owner_user_id, share_id, family)
);

CREATE TABLE core_account_registry_provider_browser_shares (
    owner_user_id TEXT NOT NULL,
    share_id TEXT NOT NULL,
    browser_key TEXT NOT NULL,
    label TEXT NOT NULL,
    created_ms BIGINT NOT NULL,
    revision BIGINT NOT NULL,
    deleting_ms BIGINT,
    pending_reset TEXT,
    PRIMARY KEY (owner_user_id, share_id),
    UNIQUE (browser_key)
);

CREATE TABLE core_account_registry_provider_grant_routes (
    commitment TEXT PRIMARY KEY,
    owner_user_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    UNIQUE (owner_user_id, operation_id)
);

CREATE TABLE core_account_registry_provider_legacy_browsers (
    owner_user_id TEXT NOT NULL,
    card_id TEXT NOT NULL,
    PRIMARY KEY (owner_user_id, card_id)
);

CREATE TABLE core_account_registry_provider_login_operations (
    owner_user_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    request_hash TEXT NOT NULL,
    request_id TEXT NOT NULL UNIQUE,
    value TEXT NOT NULL,
    PRIMARY KEY (owner_user_id, operation_id)
);

CREATE TABLE core_account_registry_provider_native_generations (
    owner_user_id TEXT NOT NULL,
    account_id TEXT NOT NULL,
    machine_id TEXT NOT NULL,
    generation BIGINT NOT NULL CHECK (generation > 0),
    PRIMARY KEY (owner_user_id, account_id, machine_id)
);

CREATE TABLE core_account_registry_provider_native_login_renewals (
    owner_user_id TEXT NOT NULL,
    account_id TEXT NOT NULL,
    machine_id TEXT NOT NULL,
    generation INTEGER NOT NULL,
    request_id TEXT NOT NULL,
    reason TEXT NOT NULL,
    observed_at_ms INTEGER NOT NULL,
    active INTEGER NOT NULL DEFAULT 1,
    cleared_at_ms INTEGER NOT NULL DEFAULT 0,
    superseded_by_generation INTEGER NOT NULL DEFAULT 0,
    finalized_generation INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (owner_user_id, account_id, machine_id)
);

CREATE TABLE core_account_registry_quota_pools (
    owner_user_id TEXT NOT NULL,
    quota_pool_id TEXT NOT NULL,
    entitlement_id TEXT NOT NULL,
    meter_kind TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    PRIMARY KEY (owner_user_id, quota_pool_id),
    UNIQUE (owner_user_id, entitlement_id, meter_kind),
    FOREIGN KEY (owner_user_id, entitlement_id)
        REFERENCES core_account_registry_entitlements(owner_user_id, entitlement_id)
);

CREATE TABLE core_account_registry_quota_observation_pools (
    owner_user_id TEXT NOT NULL,
    quota_pool_id TEXT NOT NULL,
    meter TEXT NOT NULL CHECK (meter <> '' AND meter <> 'unknown'),
    observed_at_ms INTEGER NOT NULL,
    verified_pool_key TEXT NOT NULL CHECK (length(trim(verified_pool_key)) > 0),
    PRIMARY KEY(owner_user_id, quota_pool_id, meter, observed_at_ms),
    FOREIGN KEY(owner_user_id, quota_pool_id) REFERENCES core_account_registry_quota_pools(owner_user_id, quota_pool_id)
);

CREATE TABLE core_account_registry_moved(
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    generation TEXT NOT NULL DEFAULT '',
    restored INTEGER,
    at_ms INTEGER NOT NULL
) STRICT;

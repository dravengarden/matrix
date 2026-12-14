-- Credential admission remains in the registry. Source IDs record provenance.
CREATE TABLE identities (
    owner_user_id TEXT NOT NULL REFERENCES provider_account_registries(owner_user_id),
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

CREATE TABLE entitlements (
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
        REFERENCES identities(owner_user_id, identity_id, vendor)
);

CREATE TABLE quota_pools (
    owner_user_id TEXT NOT NULL,
    quota_pool_id TEXT NOT NULL,
    entitlement_id TEXT NOT NULL,
    meter_kind TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    PRIMARY KEY (owner_user_id, quota_pool_id),
    UNIQUE (owner_user_id, entitlement_id, meter_kind),
    FOREIGN KEY (owner_user_id, entitlement_id)
        REFERENCES entitlements(owner_user_id, entitlement_id)
);

CREATE TABLE provider_accounts (
    owner_user_id TEXT NOT NULL,
    account_id TEXT NOT NULL,
    entitlement_id TEXT,
    PRIMARY KEY (owner_user_id, account_id),
    FOREIGN KEY (owner_user_id, account_id)
        REFERENCES account_metadata(owner_user_id, account_id) ON DELETE CASCADE,
    FOREIGN KEY (owner_user_id, entitlement_id)
        REFERENCES entitlements(owner_user_id, entitlement_id)
);
CREATE INDEX provider_accounts_by_entitlement ON provider_accounts(owner_user_id, entitlement_id);

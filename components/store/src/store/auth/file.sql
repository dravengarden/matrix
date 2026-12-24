-- The tables of auth.sqlite3, format 1. They are the ones of the main Store, which a
-- test compares. A change of one of them needs a new format of this file.

CREATE TABLE users (
    id TEXT PRIMARY KEY,
    username TEXT NOT NULL UNIQUE
        CHECK (
            username = lower(trim(username))
            AND length(username) BETWEEN 1 AND 64
            AND username NOT GLOB '*[^a-z0-9._-]*'
        ),
    password_algo TEXT NOT NULL,
    password_hash TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL DEFAULT (CAST(strftime('%s', 'now') AS INTEGER) * 1000),
    updated_at_ms INTEGER NOT NULL DEFAULT (CAST(strftime('%s', 'now') AS INTEGER) * 1000),
    disabled_at_ms INTEGER,
    passkey_reauth_enabled INTEGER NOT NULL DEFAULT 1, last_step_up_at_ms INTEGER, passkey_refresh_interval_ms INTEGER NOT NULL DEFAULT 604800000
        CHECK (passkey_refresh_interval_ms IN (86400000, 604800000, 1209600000)), passkey_reauth_interval_ms INTEGER NOT NULL DEFAULT 259200000
        CHECK (
            passkey_reauth_interval_ms IN (
                14400000,
                28800000,
                43200000,
                86400000,
                259200000,
                604800000,
                1209600000
            )
        ), passkey_verification_interval_ms INTEGER NOT NULL DEFAULT 86400000
        CHECK (
            passkey_verification_interval_ms IN (
                3600000,
                7200000,
                10800000,
                14400000,
                21600000,
                43200000,
                86400000,
                172800000,
                259200000
            )
        ));

CREATE TABLE user_sessions (
    token_hash TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at_ms INTEGER NOT NULL DEFAULT (CAST(strftime('%s', 'now') AS INTEGER) * 1000),
    expires_at_ms INTEGER NOT NULL,
    last_seen_at_ms INTEGER NOT NULL DEFAULT (CAST(strftime('%s', 'now') AS INTEGER) * 1000),
    user_agent TEXT,
    passkey_verified_at_ms INTEGER, primary_authenticated_at_ms INTEGER, primary_auth_method TEXT CHECK (
        primary_auth_method IS NULL
        OR (
            length(primary_auth_method) BETWEEN 1 AND 128
            AND primary_auth_method NOT GLOB '*[^a-z0-9-]*'
        )
    ), session_id TEXT, client_kind TEXT NOT NULL DEFAULT 'browser'
    CHECK (client_kind IN ('browser', 'native_shell')), principal_class TEXT NOT NULL DEFAULT 'human'
    CHECK (principal_class IN ('human', 'automation', 'system')), revoked_at_ms INTEGER, revoke_reason TEXT
    CHECK (revoke_reason IS NULL OR length(revoke_reason) BETWEEN 1 AND 128), auth_provider_id TEXT, auth_issuer TEXT, auth_subject TEXT, auth_sid TEXT, id_token_ciphertext TEXT);

CREATE INDEX user_sessions_active_user_idx
    ON user_sessions(user_id, last_seen_at_ms, created_at_ms)
    WHERE revoked_at_ms IS NULL;

CREATE INDEX user_sessions_expires_idx ON user_sessions(expires_at_ms);

CREATE INDEX user_sessions_provider_sid_idx
    ON user_sessions(auth_provider_id, auth_sid)
    WHERE revoked_at_ms IS NULL AND auth_sid IS NOT NULL;

CREATE INDEX user_sessions_provider_subject_idx
    ON user_sessions(auth_provider_id, auth_issuer, auth_subject)
    WHERE revoked_at_ms IS NULL AND auth_provider_id IS NOT NULL;

CREATE UNIQUE INDEX user_sessions_session_id_key ON user_sessions(session_id);

CREATE INDEX user_sessions_user_id_idx ON user_sessions(user_id);

CREATE TABLE user_devices (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 64),
    public_key TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    last_used_at_ms INTEGER,
    revoked_at_ms INTEGER,
    CHECK (length(id) = 32 AND id NOT GLOB '*[^0-9a-f]*')
);

CREATE INDEX user_devices_user_id_idx
    ON user_devices(user_id, created_at_ms DESC);

CREATE TABLE user_device_refresh_tokens (
    token_hash TEXT PRIMARY KEY,
    device_id TEXT NOT NULL REFERENCES user_devices(id) ON DELETE CASCADE,
    family_id TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER NOT NULL,
    used_at_ms INTEGER,
    revoked_at_ms INTEGER,
    CHECK (length(family_id) = 32 AND family_id NOT GLOB '*[^0-9a-f]*')
);

CREATE INDEX user_device_refresh_tokens_device_idx
    ON user_device_refresh_tokens(device_id, created_at_ms DESC);

CREATE INDEX user_device_refresh_tokens_expiry_idx
    ON user_device_refresh_tokens(expires_at_ms)
    WHERE used_at_ms IS NULL AND revoked_at_ms IS NULL;

CREATE TABLE user_api_tokens (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    token_prefix TEXT NOT NULL,
    token_hash TEXT NOT NULL UNIQUE,
    created_at_ms INTEGER NOT NULL DEFAULT (CAST(strftime('%s', 'now') AS INTEGER) * 1000),
    expires_at_ms INTEGER,
    last_used_at_ms INTEGER,
    revoked_at_ms INTEGER
);

CREATE TABLE user_passkeys (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    credential_id TEXT NOT NULL UNIQUE,
    nickname TEXT NOT NULL
        CHECK (length(nickname) BETWEEN 1 AND 64),
    passkey_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL DEFAULT (CAST(strftime('%s', 'now') AS INTEGER) * 1000),
    last_used_at_ms INTEGER
);

CREATE INDEX user_passkeys_user_id_idx ON user_passkeys(user_id);

CREATE TABLE admin_passkeys (
    id TEXT PRIMARY KEY,
    account TEXT NOT NULL,
    credential_id TEXT NOT NULL UNIQUE,
    nickname TEXT NOT NULL
        CHECK (length(nickname) BETWEEN 1 AND 64),
    passkey_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL DEFAULT (CAST(strftime('%s', 'now') AS INTEGER) * 1000),
    last_used_at_ms INTEGER
);

CREATE INDEX admin_passkeys_account_idx ON admin_passkeys(account);

CREATE TABLE external_passkey_ceremonies (
    transaction_hash TEXT PRIMARY KEY CHECK (length(transaction_hash) = 64),
    ceremony_json     TEXT NOT NULL CHECK (json_valid(ceremony_json)),
    expires_at_ms     INTEGER NOT NULL,
    created_at_ms     INTEGER NOT NULL
);

CREATE INDEX external_passkey_ceremonies_expires_idx
    ON external_passkey_ceremonies(expires_at_ms);

CREATE TABLE oidc_logout_jtis (
    provider_id TEXT NOT NULL CHECK (length(provider_id) BETWEEN 1 AND 128),
    jti         TEXT NOT NULL CHECK (length(jti) BETWEEN 1 AND 512),
    expires_at_ms INTEGER NOT NULL,
    PRIMARY KEY (provider_id, jti)
);

CREATE INDEX oidc_logout_jtis_expires_idx ON oidc_logout_jtis(expires_at_ms);

CREATE TABLE core_security_authority (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    authority TEXT NOT NULL,
    phase TEXT NOT NULL CHECK (phase IN ('prepared', 'ready')),
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE auth_audit_events (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    occurred_at_ms    INTEGER NOT NULL,
    event_type        TEXT NOT NULL CHECK (length(event_type) BETWEEN 1 AND 128),
    actor_user_id     TEXT REFERENCES users(id) ON DELETE SET NULL,
    principal_class   TEXT NOT NULL CHECK (principal_class IN ('human', 'automation', 'system')),
    target_session_id TEXT,
    detail_json       TEXT NOT NULL DEFAULT '{}'
);

CREATE INDEX auth_audit_events_occurred_idx
    ON auth_audit_events(occurred_at_ms DESC);

CREATE TABLE active_client_leases (
    client_id       TEXT PRIMARY KEY CHECK (length(client_id) BETWEEN 16 AND 128),
    user_id         TEXT REFERENCES users(id) ON DELETE CASCADE,
    principal_class TEXT NOT NULL CHECK (principal_class IN ('human', 'automation', 'system')),
    session_id      TEXT,
    client_kind     TEXT NOT NULL CHECK (
        client_kind IN ('browser', 'native_shell', 'cli', 'acp', 'automation')
    ),
    fencing_token   INTEGER NOT NULL CHECK (fencing_token > 0),
    acquired_at_ms  INTEGER NOT NULL,
    heartbeat_at_ms INTEGER NOT NULL,
    expires_at_ms   INTEGER NOT NULL,
    revoked_at_ms   INTEGER,
    revoke_reason   TEXT,
    CHECK (
        (principal_class = 'human' AND user_id IS NOT NULL)
        OR principal_class IN ('automation', 'system')
    )
);

CREATE INDEX active_client_leases_live_idx
    ON active_client_leases(principal_class, user_id, expires_at_ms)
    WHERE revoked_at_ms IS NULL;

CREATE TABLE capacity_waiters (
    waiter_id       TEXT PRIMARY KEY CHECK (length(waiter_id) BETWEEN 16 AND 128),
    client_id       TEXT NOT NULL UNIQUE CHECK (length(client_id) BETWEEN 16 AND 128),
    user_id         TEXT REFERENCES users(id) ON DELETE CASCADE,
    principal_class TEXT NOT NULL CHECK (principal_class IN ('human', 'automation', 'system')),
    session_id      TEXT,
    client_kind     TEXT NOT NULL CHECK (
        client_kind IN ('browser', 'native_shell', 'cli', 'acp', 'automation')
    ),
    requested_at_ms INTEGER NOT NULL,
    expires_at_ms   INTEGER NOT NULL,
    reserved_until_ms INTEGER,
    CHECK (
        (principal_class = 'human' AND user_id IS NOT NULL)
        OR principal_class IN ('automation', 'system')
    )
);

CREATE INDEX capacity_waiters_fair_idx
    ON capacity_waiters(principal_class, requested_at_ms, waiter_id);

CREATE TABLE browser_device_bindings (
    cookie_name TEXT NOT NULL,
    token_hash TEXT NOT NULL,
    public_key TEXT NOT NULL,
    expires_at_ms INTEGER NOT NULL,
    PRIMARY KEY (cookie_name, token_hash)
);

CREATE TABLE cardea_operations (
    operation_id TEXT PRIMARY KEY,
    request_key TEXT NOT NULL UNIQUE,
    request_digest TEXT NOT NULL,
    plan TEXT NOT NULL,
    claim_id TEXT,
    state TEXT NOT NULL CHECK (state IN ('prepared', 'executing', 'completed')),
    receipt TEXT
) STRICT;

CREATE TABLE cardea_operation_capacity (singleton INTEGER PRIMARY KEY CHECK (singleton = 1), retained INTEGER NOT NULL CHECK (retained BETWEEN 0 AND 4096)) STRICT;

CREATE TABLE cardea_v4_intents (
    intent_id TEXT PRIMARY KEY NOT NULL,
    binding TEXT NOT NULL,
    request_id TEXT UNIQUE,
    receipt_jti TEXT UNIQUE,
    expected_revision INTEGER,
    deadline INTEGER,
    started INTEGER NOT NULL DEFAULT 0 CHECK (started IN (0, 1)), receipt_exp INTEGER
    CHECK (receipt_exp IS NULL OR receipt_jti IS NOT NULL),
    CHECK (receipt_jti IS NULL OR request_id IS NOT NULL),
    CHECK ((receipt_jti IS NULL) = (expected_revision IS NULL)),
    CHECK (deadline IS NULL OR receipt_jti IS NOT NULL),
    CHECK (started = 0 OR deadline IS NOT NULL)
);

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

CREATE TABLE web_push_subscriptions (
    endpoint_sha256 TEXT PRIMARY KEY,
    endpoint TEXT NOT NULL,
    owner_user_id TEXT NOT NULL,
    enrolled_session_id TEXT,
    p256dh TEXT NOT NULL,
    auth TEXT NOT NULL,
    preferences TEXT NOT NULL,
    updated_at_ms BIGINT NOT NULL,
    subscription_generation BIGINT NOT NULL DEFAULT 1);

CREATE INDEX web_push_subscriptions_owner ON web_push_subscriptions (owner_user_id);

CREATE TABLE web_push_subscription_capabilities (
    endpoint_sha256 TEXT PRIMARY KEY REFERENCES web_push_subscriptions(endpoint_sha256) ON DELETE CASCADE,
    owner_user_id TEXT NOT NULL,
    subscription_generation BIGINT NOT NULL DEFAULT 1,
    max_payload_version BIGINT NOT NULL DEFAULT 1,
    updated_at_ms BIGINT NOT NULL
);

CREATE TABLE automation_notification_prefs (
    endpoint_sha256 TEXT PRIMARY KEY REFERENCES web_push_subscriptions(endpoint_sha256) ON DELETE CASCADE,
    owner_user_id TEXT NOT NULL,
    completed BOOLEAN NOT NULL DEFAULT TRUE,
    needs_attention BOOLEAN NOT NULL DEFAULT TRUE,
    failed BOOLEAN NOT NULL DEFAULT TRUE,
    updated_at_ms BIGINT NOT NULL,
    revision BIGINT NOT NULL DEFAULT 1, binding_id TEXT);

CREATE UNIQUE INDEX portolan_notification_binding ON automation_notification_prefs(owner_user_id, binding_id);

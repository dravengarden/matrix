-- P10-C management plane: scoped Account Grants, versioned Portolan B profiles
-- (placement-profiles, call-policies, environment-profiles), and immutable
-- revision bindings (chg-m084ea, req-v2a106, req-v2a108).
CREATE TABLE p10_account_grants (
    owner_user_id TEXT NOT NULL CHECK (length(owner_user_id) > 0),
    grant_id TEXT NOT NULL CHECK (length(grant_id) > 0),
    grantee_principal TEXT NOT NULL CHECK (length(grantee_principal) > 0 AND grantee_principal <> owner_user_id),
    account_id TEXT NOT NULL CHECK (length(account_id) > 0),
    credential_id TEXT NOT NULL CHECK (length(credential_id) > 0),
    entitlement_id TEXT NOT NULL CHECK (length(entitlement_id) > 0),
    credential_schema TEXT NOT NULL CHECK (
        length(credential_schema) > 0
        AND lower(credential_schema) NOT LIKE 'claude-code-auth%'
        AND lower(credential_schema) NOT LIKE 'claude_code_auth%'
        AND lower(credential_schema) NOT LIKE 'antigravity-auth%'
        AND lower(credential_schema) NOT LIKE 'antigravity_auth%'
        AND lower(credential_schema) NOT LIKE 'pi-google-ai-ultra%'
        AND lower(credential_schema) NOT LIKE 'pi_google_ai_ultra%'
        AND lower(credential_schema) NOT LIKE 'anthropic-oauth%'
        AND lower(credential_schema) NOT LIKE 'anthropic_oauth%'
    ),
    allowed_tasks_json TEXT NOT NULL CHECK (length(allowed_tasks_json) >= 2),
    allowed_agents_json TEXT NOT NULL CHECK (length(allowed_agents_json) >= 2),
    allowed_offerings_json TEXT NOT NULL CHECK (length(allowed_offerings_json) >= 2),
    scope_json TEXT NOT NULL CHECK (length(scope_json) >= 2),
    limits_json TEXT NOT NULL CHECK (length(limits_json) >= 2),
    expires_at_ms BIGINT NOT NULL CHECK (expires_at_ms > 0),
    revoked_at_ms BIGINT CHECK (revoked_at_ms IS NULL OR revoked_at_ms > 0),
    revision BIGINT NOT NULL CHECK (revision > 0),
    created_at_ms BIGINT NOT NULL CHECK (created_at_ms > 0),
    updated_at_ms BIGINT NOT NULL CHECK (updated_at_ms >= created_at_ms),
    PRIMARY KEY (owner_user_id, grant_id)
);
CREATE INDEX p10_account_grants_grantee_idx
    ON p10_account_grants (grantee_principal, revoked_at_ms, expires_at_ms);
CREATE INDEX p10_account_grants_account_idx
    ON p10_account_grants (owner_user_id, account_id, revoked_at_ms);

CREATE TABLE p10_management_profiles (
    owner_user_id TEXT NOT NULL CHECK (length(owner_user_id) > 0),
    kind TEXT NOT NULL CHECK (kind IN ('placement_profile', 'call_policy', 'environment_profile')),
    slug TEXT NOT NULL CHECK (length(slug) > 0 AND length(slug) <= 64),
    revision BIGINT NOT NULL CHECK (revision > 0),
    payload_json TEXT NOT NULL CHECK (length(payload_json) >= 2),
    dependencies_json TEXT NOT NULL DEFAULT '[]' CHECK (length(dependencies_json) >= 2),
    payload_digest TEXT NOT NULL CHECK (length(payload_digest) = 64),
    archived BOOLEAN NOT NULL DEFAULT FALSE,
    actor_id TEXT NOT NULL DEFAULT '',
    created_at_ms BIGINT NOT NULL CHECK (created_at_ms > 0),
    operation_id TEXT NOT NULL CHECK (length(operation_id) > 0),
    PRIMARY KEY (owner_user_id, kind, slug, revision),
    UNIQUE (owner_user_id, operation_id)
);
CREATE INDEX p10_management_profiles_head_idx
    ON p10_management_profiles (owner_user_id, kind, slug, revision DESC);

CREATE TABLE p10_profile_bindings (
    owner_user_id TEXT NOT NULL CHECK (length(owner_user_id) > 0),
    target_kind TEXT NOT NULL CHECK (target_kind IN ('agent', 'policy_profile', 'route')),
    target_id TEXT NOT NULL CHECK (length(target_id) > 0),
    target_revision BIGINT NOT NULL CHECK (target_revision > 0),
    profile_kind TEXT NOT NULL CHECK (profile_kind IN ('placement_profile', 'call_policy', 'environment_profile')),
    profile_slug TEXT NOT NULL CHECK (length(profile_slug) > 0 AND length(profile_slug) <= 64),
    profile_revision BIGINT NOT NULL CHECK (profile_revision > 0),
    payload_digest TEXT NOT NULL CHECK (length(payload_digest) = 64),
    created_at_ms BIGINT NOT NULL CHECK (created_at_ms > 0),
    PRIMARY KEY (owner_user_id, target_kind, target_id, target_revision, profile_kind),
    FOREIGN KEY (owner_user_id, profile_kind, profile_slug, profile_revision)
        REFERENCES p10_management_profiles (owner_user_id, kind, slug, revision)
);
CREATE INDEX p10_profile_bindings_profile_idx
    ON p10_profile_bindings (owner_user_id, profile_kind, profile_slug, profile_revision);

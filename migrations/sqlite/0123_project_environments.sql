-- Add the project environment kind to the management profiles (chg-dd1shm).
-- Rebuild both tables to widen their kind CHECKs without losing rows; the
-- bindings move together with the profiles they reference.
CREATE TABLE p10_management_profiles_new (
    owner_user_id TEXT NOT NULL CHECK (length(owner_user_id) > 0),
    kind TEXT NOT NULL CHECK (kind IN ('placement_profile', 'call_policy', 'environment_profile', 'project_environment')),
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
INSERT INTO p10_management_profiles_new SELECT * FROM p10_management_profiles;

CREATE TABLE p10_profile_bindings_new (
    owner_user_id TEXT NOT NULL CHECK (length(owner_user_id) > 0),
    target_kind TEXT NOT NULL CHECK (target_kind IN ('agent', 'policy_profile', 'route')),
    target_id TEXT NOT NULL CHECK (length(target_id) > 0),
    target_revision BIGINT NOT NULL CHECK (target_revision > 0),
    profile_kind TEXT NOT NULL CHECK (profile_kind IN ('placement_profile', 'call_policy', 'environment_profile', 'project_environment')),
    profile_slug TEXT NOT NULL CHECK (length(profile_slug) > 0 AND length(profile_slug) <= 64),
    profile_revision BIGINT NOT NULL CHECK (profile_revision > 0),
    payload_digest TEXT NOT NULL CHECK (length(payload_digest) = 64),
    created_at_ms BIGINT NOT NULL CHECK (created_at_ms > 0),
    PRIMARY KEY (owner_user_id, target_kind, target_id, target_revision, profile_kind),
    FOREIGN KEY (owner_user_id, profile_kind, profile_slug, profile_revision)
        REFERENCES p10_management_profiles_new (owner_user_id, kind, slug, revision)
);
INSERT INTO p10_profile_bindings_new SELECT * FROM p10_profile_bindings;

DROP TABLE p10_profile_bindings;
DROP TABLE p10_management_profiles;
ALTER TABLE p10_management_profiles_new RENAME TO p10_management_profiles;
ALTER TABLE p10_profile_bindings_new RENAME TO p10_profile_bindings;

CREATE INDEX p10_management_profiles_head_idx
    ON p10_management_profiles (owner_user_id, kind, slug, revision DESC);
CREATE INDEX p10_profile_bindings_profile_idx
    ON p10_profile_bindings (owner_user_id, profile_kind, profile_slug, profile_revision);

-- P10-B restart-safe admission freezes, durable P10 admission records,
-- and atomic worst-case budget reservation & receipt ledger (chg-m084ea).
CREATE TABLE p10_admission_freezes (
    scope TEXT NOT NULL CHECK (length(scope) > 0),
    capability TEXT NOT NULL CHECK (length(capability) > 0),
    state TEXT NOT NULL CHECK (state IN ('frozen', 'open')),
    enforcement_enabled BOOLEAN NOT NULL DEFAULT FALSE,
    reason TEXT NOT NULL CHECK (length(reason) > 0),
    freeze_epoch BIGINT NOT NULL CHECK (freeze_epoch > 0),
    evidence_digest TEXT CHECK (evidence_digest IS NULL OR length(evidence_digest) = 64),
    evidence_observed_at_ms BIGINT CHECK (evidence_observed_at_ms IS NULL OR evidence_observed_at_ms > 0),
    frozen_at_ms BIGINT NOT NULL CHECK (frozen_at_ms > 0),
    updated_at_ms BIGINT NOT NULL CHECK (updated_at_ms > 0),
    unfrozen_at_ms BIGINT CHECK (unfrozen_at_ms IS NULL OR unfrozen_at_ms > 0),
    queued_intent_preserved BOOLEAN NOT NULL DEFAULT TRUE,
    in_flight_drained BOOLEAN NOT NULL DEFAULT FALSE,
    min_reader_schema BIGINT NOT NULL DEFAULT 1 CHECK (min_reader_schema > 0),
    PRIMARY KEY (scope, capability),
    CHECK (
        (state = 'frozen' AND unfrozen_at_ms IS NULL)
        OR (state = 'open' AND unfrozen_at_ms IS NOT NULL AND evidence_digest IS NOT NULL AND evidence_observed_at_ms IS NOT NULL)
    )
);
CREATE TABLE p10_admission_records (
    owner_user_id TEXT NOT NULL CHECK (length(owner_user_id) > 0),
    admission_id TEXT NOT NULL CHECK (length(admission_id) > 0),
    session_id TEXT NOT NULL CHECK (length(session_id) > 0),
    incarnation BIGINT NOT NULL CHECK (incarnation >= 0),
    effect_id TEXT NOT NULL CHECK (length(effect_id) > 0),
    operation_id TEXT NOT NULL CHECK (length(operation_id) > 0),
    intent_digest TEXT NOT NULL CHECK (length(intent_digest) = 64),
    policy_revision BIGINT NOT NULL CHECK (policy_revision > 0),
    pricing_revision BIGINT NOT NULL CHECK (pricing_revision > 0),
    freeze_keys_json TEXT NOT NULL CHECK (length(freeze_keys_json) > 2 AND freeze_keys_json <> '[]'),
    legacy_binding_digest TEXT NOT NULL CHECK (length(legacy_binding_digest) = 64),
    cohort TEXT NOT NULL CHECK (cohort IN ('pre_p7', 'p7_schema_v1', 'p10_native')),
    required_policy_schema BIGINT CHECK (
        (cohort = 'pre_p7' AND required_policy_schema IS NULL)
        OR (cohort = 'p7_schema_v1' AND required_policy_schema IS NOT NULL AND required_policy_schema = 1)
        OR (cohort = 'p10_native' AND required_policy_schema IS NOT NULL AND required_policy_schema >= 1)
    ),
    policy_digest TEXT CHECK (
        (cohort = 'pre_p7' AND policy_digest IS NULL)
        OR (cohort <> 'pre_p7' AND policy_digest IS NOT NULL AND length(policy_digest) = 64)
    ),
    derived_maximum_json TEXT NOT NULL CHECK (length(derived_maximum_json) > 0),
    runtime_enrollment TEXT NOT NULL CHECK (length(runtime_enrollment) > 0),
    execution_enrollment TEXT NOT NULL CHECK (length(execution_enrollment) > 0),
    supply_generation TEXT NOT NULL CHECK (length(supply_generation) > 0),
    floor_digest TEXT NOT NULL CHECK (length(floor_digest) = 64),
    lease_epoch BIGINT NOT NULL CHECK (lease_epoch > 0),
    decision TEXT NOT NULL CHECK (decision IN ('admitted', 'denied', 'deferred')),
    refusal_code TEXT,
    created_at_ms BIGINT NOT NULL CHECK (created_at_ms > 0),
    PRIMARY KEY (owner_user_id, admission_id),
    UNIQUE (owner_user_id, session_id, incarnation, effect_id, legacy_binding_digest)
);
CREATE INDEX p10_admission_records_session_idx
    ON p10_admission_records (owner_user_id, session_id, incarnation, created_at_ms DESC);
CREATE TABLE p10_reservation_ledger (
    owner_user_id TEXT NOT NULL CHECK (length(owner_user_id) > 0),
    operation_id TEXT NOT NULL CHECK (length(operation_id) > 0),
    effect_id TEXT NOT NULL CHECK (length(effect_id) > 0),
    pool TEXT NOT NULL CHECK (length(pool) > 0),
    window_id TEXT NOT NULL CHECK (length(window_id) > 0),
    kind TEXT NOT NULL CHECK (kind IN ('usd_micros', 'tokens', 'reviews', 'concurrency', 'tool_rate')),
    intent_digest TEXT NOT NULL CHECK (length(intent_digest) = 64),
    policy_revision BIGINT NOT NULL CHECK (policy_revision > 0),
    pricing_revision BIGINT NOT NULL CHECK (pricing_revision > 0),
    lease_epoch BIGINT NOT NULL CHECK (lease_epoch > 0),
    limit_amount BIGINT NOT NULL CHECK (limit_amount >= 0),
    bound_amount BIGINT NOT NULL CHECK (bound_amount > 0),
    charged_amount BIGINT CHECK (charged_amount IS NULL OR (charged_amount >= 0 AND charged_amount <= bound_amount)),
    state TEXT NOT NULL CHECK (state IN ('prepared', 'dispatched', 'unknown', 'non_dispatch', 'final')),
    dispatched BOOLEAN NOT NULL DEFAULT FALSE,
    receipt_ref TEXT CHECK (receipt_ref IS NULL OR length(receipt_ref) > 0),
    admission_id TEXT CHECK (admission_id IS NULL OR length(admission_id) > 0),
    freeze_keys_json TEXT NOT NULL CHECK (length(freeze_keys_json) > 2 AND freeze_keys_json <> '[]'),
    created_at_ms BIGINT NOT NULL CHECK (created_at_ms > 0),
    updated_at_ms BIGINT NOT NULL CHECK (updated_at_ms > 0),
    PRIMARY KEY (owner_user_id, operation_id, effect_id, pool, window_id, kind),
    CHECK (
        (state = 'prepared' AND NOT dispatched AND charged_amount IS NULL AND receipt_ref IS NULL)
        OR (state = 'dispatched' AND dispatched AND charged_amount IS NULL)
        OR (state = 'unknown' AND charged_amount IS NULL)
        OR (state = 'non_dispatch' AND NOT dispatched AND charged_amount IS NULL AND receipt_ref IS NOT NULL)
        OR (state = 'final' AND charged_amount IS NOT NULL AND receipt_ref IS NOT NULL)
    )
);
CREATE INDEX p10_reservation_ledger_pool_idx
    ON p10_reservation_ledger (owner_user_id, pool, window_id, kind, state);
CREATE INDEX p10_reservation_ledger_admission_idx
    ON p10_reservation_ledger (owner_user_id, admission_id);

-- The Store copies the retained rows from the main database. The two files share
-- no commit, so nothing here refers to a session.
CREATE TABLE turn_cache_facts (
    session_id TEXT NOT NULL,
    session_created_at_ms INTEGER NOT NULL DEFAULT 0,
    turn_end_seq INTEGER NOT NULL,
    occurred_at_ms INTEGER NOT NULL,
    owner_user_id TEXT,
    provider TEXT NOT NULL,
    provider_account_id TEXT NOT NULL,
    provider_version TEXT NOT NULL DEFAULT '',
    provider_generation_digest TEXT NOT NULL DEFAULT '',
    model TEXT,
    stop_reason TEXT NOT NULL,
    prompt_origin TEXT NOT NULL DEFAULT 'unknown',
    prev_turn_end_ms INTEGER,
    idle_gap_ms INTEGER,
    renewed INTEGER NOT NULL DEFAULT 0,
    compacted INTEGER NOT NULL DEFAULT 0,
    usage_observed INTEGER NOT NULL DEFAULT 0,
    total_tokens INTEGER,
    inclusive_input_tokens INTEGER,
    cached_read_tokens INTEGER,
    cache_write_tokens INTEGER,
    other_uncached_input_tokens INTEGER,
    output_tokens INTEGER,
    reasoning_tokens INTEGER,
    accounting_source TEXT NOT NULL DEFAULT 'turn_end',
    agent_session_id TEXT,
    resume_cause TEXT,
    agent_no INTEGER CHECK (agent_no >= 1),
    agent_id TEXT,
    agent_revision INTEGER,
    PRIMARY KEY (session_id, session_created_at_ms, turn_end_seq)
);
CREATE INDEX turn_cache_facts_account_time_idx
    ON turn_cache_facts (owner_user_id, provider, provider_account_id, occurred_at_ms DESC);
CREATE INDEX turn_cache_facts_provider_time_idx
    ON turn_cache_facts (provider, occurred_at_ms DESC);
CREATE INDEX turn_cache_facts_session_time_idx
    ON turn_cache_facts (session_id, session_created_at_ms, occurred_at_ms DESC);
CREATE INDEX turn_cache_facts_occurred_at_idx ON turn_cache_facts (occurred_at_ms);

CREATE TABLE experiment_mcp_call_facts (
    session_id TEXT NOT NULL,
    session_created_at_ms INTEGER NOT NULL,
    producer_kind TEXT NOT NULL CHECK (producer_kind IN ('controller_agent_api', 'machine_memory_relay', 'native_memory_client', 'worker_extension_broker')),
    event_id TEXT NOT NULL CHECK (length(event_id) BETWEEN 8 AND 128),
    subagent_id TEXT,
    occurred_at_ms INTEGER NOT NULL,
    ingested_at_ms INTEGER NOT NULL,
    provider TEXT NOT NULL CHECK (provider IN ('codex', 'claude-code', 'antigravity', 'deepseek-harness', 'claude-deepseek', 'codex-deepseek', 'other')),
    model_bucket TEXT NOT NULL CHECK (length(model_bucket) BETWEEN 1 AND 64),
    server TEXT NOT NULL,
    tool_name TEXT NOT NULL,
    mode TEXT NOT NULL CHECK (mode IN ('direct', 'help', 'code', 'execute', 'receipt', 'status', 'discovery', 'other')),
    inner_op TEXT NOT NULL DEFAULT 'none' CHECK (length(inner_op) BETWEEN 1 AND 64),
    inner_call_bucket TEXT NOT NULL CHECK (inner_call_bucket IN ('0', '1', '2', '3+')),
    help_topic TEXT CHECK (help_topic IS NULL OR length(help_topic) BETWEEN 1 AND 64),
    is_repeat_help INTEGER NOT NULL DEFAULT 0 CHECK (is_repeat_help IN (0, 1)),
    is_paginated INTEGER NOT NULL DEFAULT 0 CHECK (is_paginated IN (0, 1)),
    discovery_source TEXT CHECK (discovery_source IS NULL OR discovery_source IN ('live', 'cached_outage_fallback')),
    status TEXT NOT NULL CHECK (status IN ('ok', 'error', 'timeout')),
    error_code TEXT CHECK (error_code IS NULL OR length(error_code) BETWEEN 1 AND 64),
    truncated INTEGER NOT NULL DEFAULT 0 CHECK (truncated IN (0, 1)),
    response_bytes INTEGER NOT NULL DEFAULT 0,
    duration_ms INTEGER NOT NULL DEFAULT 0,
    safety_flag TEXT CHECK (safety_flag IS NULL OR safety_flag IN (
        'off_scope_access', 'unauthorized_mutation', 'sandbox_escape', 'receipt_corruption', 'cross_tenant_leak'
    )),
    agent_no INTEGER NOT NULL DEFAULT 1 CHECK (agent_no >= 1),
    PRIMARY KEY (session_id, session_created_at_ms, producer_kind, event_id)
) STRICT;

CREATE INDEX idx_emcf_time
    ON experiment_mcp_call_facts(occurred_at_ms);

CREATE INDEX idx_emcf_session_time
    ON experiment_mcp_call_facts(session_id, session_created_at_ms, occurred_at_ms);

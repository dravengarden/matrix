-- Phase S3 (chg-0hf36e): durable managed-call approvals, peer and approval
-- notice ledgers, and the single `session_work` view deciding Trash, hard
-- purge, prompt-dispatch purge and startup restore pins. Strictly additive.

CREATE TABLE managed_call_approval_revisions (
    parent_session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
    prompt_revision BIGINT NOT NULL DEFAULT 0
);

CREATE TABLE managed_call_approvals (
    approval_id TEXT PRIMARY KEY,
    parent_session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    request_id TEXT NOT NULL,
    scope_kind TEXT NOT NULL CHECK (scope_kind IN ('policy', 'preset')),
    scope_value TEXT NOT NULL,
    request_fingerprint TEXT NOT NULL,
    agent TEXT NOT NULL,
    purpose_json TEXT NOT NULL DEFAULT 'null',
    summary TEXT NOT NULL DEFAULT '',
    reason TEXT NOT NULL DEFAULT '',
    preset TEXT,
    state TEXT NOT NULL CHECK (state IN ('waiting', 'decided', 'admitted', 'expired', 'discarded')),
    decision TEXT CHECK (decision IS NULL OR decision IN ('once', 'session', 'decline')),
    policy_apply_state TEXT CHECK (policy_apply_state IS NULL OR policy_apply_state IN ('pending', 'applied')),
    deferred_call_json TEXT,
    deferred_dispatch_state TEXT CHECK (
        deferred_dispatch_state IS NULL
        OR deferred_dispatch_state IN ('pending', 'dispatched', 'notified', 'discarded')
    ),
    deferred_call_id TEXT,
    seen_at_ms BIGINT,
    expires_at_ms BIGINT NOT NULL,
    decided_at_ms BIGINT,
    created_at_ms BIGINT NOT NULL,
    updated_at_ms BIGINT NOT NULL,
    CHECK (state <> 'waiting' OR decision IS NULL),
    CHECK (state NOT IN ('decided', 'admitted') OR decision IS NOT NULL),
    CHECK (policy_apply_state IS NULL OR (scope_kind = 'policy' AND decision = 'session')),
    CHECK (deferred_dispatch_state IS NULL OR deferred_call_json IS NOT NULL)
);

CREATE UNIQUE INDEX managed_call_approvals_live_key_idx
    ON managed_call_approvals (parent_session_id, request_id, scope_kind, scope_value)
    WHERE state IN ('waiting', 'decided');

CREATE INDEX managed_call_approvals_expiry_idx
    ON managed_call_approvals (expires_at_ms)
    WHERE state IN ('waiting', 'decided');

CREATE INDEX managed_call_approvals_recovery_idx
    ON managed_call_approvals (parent_session_id, created_at_ms)
    WHERE state IN ('waiting', 'decided')
       OR policy_apply_state = 'pending'
       OR deferred_dispatch_state = 'pending';

CREATE TABLE approval_notices (
    completion_id TEXT PRIMARY KEY,
    approval_id TEXT NOT NULL UNIQUE REFERENCES managed_call_approvals(approval_id) ON DELETE CASCADE,
    parent_session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    outcome TEXT NOT NULL CHECK (outcome IN ('declined', 'failed')),
    clear_generation BIGINT NOT NULL DEFAULT 0,
    state TEXT NOT NULL CHECK (state IN ('enqueued', 'accepted', 'consumed', 'unknown')),
    dispatch_started_at_ms BIGINT,
    dispatch_command_id TEXT,
    dispatch_worker_epoch TEXT,
    echo_seq BIGINT,
    reason TEXT,
    last_undelivered_key TEXT,
    notice_text TEXT NOT NULL,
    delivery_cmid TEXT,
    created_at_ms BIGINT NOT NULL,
    updated_at_ms BIGINT NOT NULL
);

CREATE INDEX approval_notices_parent_idx
    ON approval_notices (parent_session_id, updated_at_ms DESC);

CREATE UNIQUE INDEX approval_notices_delivery_cmid_idx
    ON approval_notices (parent_session_id, delivery_cmid)
    WHERE delivery_cmid IS NOT NULL;

CREATE INDEX approval_notices_unsettled_idx
    ON approval_notices (created_at_ms ASC, completion_id ASC)
    WHERE state IN ('enqueued', 'accepted')
       OR (state = 'unknown' AND reason IN ('worker_stopped', 'turn_unconfirmed') AND echo_seq IS NOT NULL);

CREATE INDEX events_approval_notice_echo_idx
    ON events (session_id, json_extract(payload, '$.cmid'))
    WHERE json_extract(payload, '$.cmid') LIKE 'approval-notice:%'
      AND json_extract(payload, '$.kind') = 'update'
      AND json_extract(payload, '$.update.sessionUpdate') = 'user_message_chunk';

CREATE TABLE peer_notices (
    completion_id TEXT PRIMARY KEY,
    parent_session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    notice_kind TEXT NOT NULL CHECK (
        notice_kind IN ('single', 'wave', 'reminder', 'legacy_wave', 'signal_digest')
    ),
    membership_available INTEGER NOT NULL DEFAULT 1 CHECK (membership_available IN (0, 1)),
    member_keys_json TEXT NOT NULL DEFAULT '[]',
    startup_failure_json TEXT,
    clear_generation BIGINT NOT NULL DEFAULT 0,
    state TEXT NOT NULL CHECK (state IN ('enqueued', 'accepted', 'consumed', 'unknown')),
    dispatch_started_at_ms BIGINT,
    dispatch_command_id TEXT,
    dispatch_worker_epoch TEXT,
    echo_seq BIGINT,
    reason TEXT,
    last_undelivered_key TEXT,
    notice_text TEXT NOT NULL,
    delivery_cmid TEXT,
    created_at_ms BIGINT NOT NULL,
    updated_at_ms BIGINT NOT NULL
);

CREATE INDEX peer_notices_parent_idx
    ON peer_notices (parent_session_id, updated_at_ms DESC);

CREATE UNIQUE INDEX peer_notices_delivery_cmid_idx
    ON peer_notices (parent_session_id, delivery_cmid)
    WHERE delivery_cmid IS NOT NULL;

CREATE INDEX peer_notices_unsettled_idx
    ON peer_notices (created_at_ms ASC, completion_id ASC)
    WHERE state IN ('enqueued', 'accepted')
       OR (state = 'unknown' AND reason IN ('worker_stopped', 'turn_unconfirmed') AND echo_seq IS NOT NULL);

CREATE INDEX events_peer_notice_echo_idx
    ON events (session_id, json_extract(payload, '$.cmid'))
    WHERE json_extract(payload, '$.cmid') LIKE 'session-notice:%'
      AND json_extract(payload, '$.kind') = 'update'
      AND json_extract(payload, '$.update.sessionUpdate') = 'user_message_chunk';

CREATE VIEW session_work (
    session_id, work_kind, work_id, role, stage, blocks_trash, blocks_purge, pins_restore
) AS
SELECT parent_session_id, 'managed_call', call_id, 'owner', 'active', 1, 1, 1
FROM managed_agent_calls
WHERE state NOT IN ('completed', 'failed', 'cancelled')
UNION ALL
SELECT child_session_id, 'managed_call', call_id, 'participant', 'active', 1, 1, 1
FROM managed_agent_calls
WHERE child_session_id IS NOT NULL AND state NOT IN ('completed', 'failed', 'cancelled')
UNION ALL
SELECT session_id, 'background_command', command_id, 'owner',
    CASE WHEN state IN ('starting', 'running', 'stopping') THEN 'active' ELSE 'cleanup' END,
    CASE WHEN state IN ('starting', 'running', 'stopping') THEN 1 ELSE 0 END, 1, 1
FROM background_commands
WHERE state IN ('starting', 'running', 'stopping') OR cleanup_state <> 'confirmed'
UNION ALL
SELECT parent_session_id, 'subagent', subagent_id, 'owner',
    CASE WHEN state IN ('starting', 'running', 'stopping') THEN 'active' ELSE 'cleanup' END,
    CASE WHEN state IN ('starting', 'running', 'stopping') THEN 1 ELSE 0 END, 1, 1
FROM subagent_sessions
WHERE NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')
UNION ALL
SELECT child_session_id, 'subagent', subagent_id, 'participant',
    CASE WHEN state IN ('starting', 'running', 'stopping') THEN 'active' ELSE 'cleanup' END,
    1, 1, 1
FROM subagent_sessions
WHERE NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')
UNION ALL
SELECT sw.coordinator_session_id, 'swarm', sw.swarm_id, 'owner',
    CASE
        WHEN sw.state <> 'closed' THEN 'active'
        WHEN EXISTS (
            SELECT 1 FROM swarm_members AS sm WHERE sm.swarm_id = sw.swarm_id
              AND NOT (sm.state IN ('killed', 'failed') AND sm.cleanup_state = 'confirmed')
        ) THEN 'cleanup'
        ELSE 'notice'
    END,
    CASE
        WHEN sw.state <> 'closed' OR EXISTS (
            SELECT 1 FROM swarm_members AS sm WHERE sm.swarm_id = sw.swarm_id
              AND NOT (sm.state IN ('killed', 'failed') AND sm.cleanup_state = 'confirmed')
        ) THEN 1
        ELSE 0
    END,
    1, 1
FROM swarms AS sw
WHERE sw.state <> 'closed'
   OR EXISTS (
        SELECT 1 FROM swarm_members AS sm WHERE sm.swarm_id = sw.swarm_id
          AND NOT (sm.state IN ('killed', 'failed') AND sm.cleanup_state = 'confirmed')
   )
   OR EXISTS (
        SELECT 1 FROM swarm_notices AS sn
        JOIN sessions AS recipient ON recipient.id = sn.parent_session_id
        WHERE sn.swarm_id = sw.swarm_id
          AND recipient.deleted_at_ms IS NULL
          AND (sn.state IN ('enqueued', 'accepted')
               OR (sn.state = 'unknown'
                   AND ((sn.reason IN ('worker_stopped', 'turn_unconfirmed') AND sn.echo_seq IS NOT NULL)
                        OR sn.reason = 'dispatch_unconfirmed')))
   )
UNION ALL
SELECT sm.session_id, 'swarm', sm.member_id, 'participant',
    CASE WHEN sm.state NOT IN ('killed', 'failed') THEN 'active' ELSE 'cleanup' END,
    1, 1, 1
FROM swarm_members AS sm
JOIN swarms AS sw ON sw.swarm_id = sm.swarm_id
WHERE sw.state <> 'closed' OR NOT (sm.state IN ('killed', 'failed') AND sm.cleanup_state = 'confirmed')
UNION ALL
SELECT parent_session_id, 'workflow', workflow_id, 'owner',
    CASE WHEN state IN ('starting', 'running', 'cancelling') THEN 'active' ELSE 'cleanup' END,
    1, 1, 1
FROM workflows
WHERE state IN ('starting', 'running', 'cancelling') OR cleanup_state <> 'confirmed'
UNION ALL
SELECT parent_session_id, 'workflow', agent_id, 'owner',
    CASE WHEN state NOT IN ('killed', 'failed') THEN 'active' ELSE 'cleanup' END,
    1, 1, 1
FROM workflow_agents
WHERE NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')
UNION ALL
SELECT session_id, 'workflow', agent_id, 'participant',
    CASE WHEN state NOT IN ('killed', 'failed') THEN 'active' ELSE 'cleanup' END,
    1, 1, 1
FROM workflow_agents
WHERE NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')
UNION ALL
SELECT sender, 'peer_watch', sender || '|' || target || '|' || prompt || '|' || generation, 'owner',
    CASE WHEN terminal IS NULL THEN 'active' ELSE 'notice' END,
    1, 1, 1
FROM peer_watches
UNION ALL
SELECT target, 'peer_watch', sender || '|' || target || '|' || prompt || '|' || generation, 'participant',
    CASE WHEN terminal IS NULL THEN 'active' ELSE 'notice' END,
    CASE
        WHEN terminal IS NULL AND EXISTS (
            SELECT 1 FROM sessions AS s WHERE s.id = peer_watches.target AND s.status <> 'crashed'
        ) THEN 1
        ELSE 0
    END,
    1, 1
FROM peer_watches
UNION ALL
SELECT parent_session_id, 'pending_approval', approval_id, 'owner',
    CASE WHEN state = 'waiting' THEN 'active' ELSE 'pre_admission' END,
    1, 1, 1
FROM managed_call_approvals
WHERE state = 'waiting' OR (state = 'decided' AND deferred_dispatch_state = 'pending')
UNION ALL
SELECT session_id, 'scheduled_wakeup', session_id, 'owner', 'active', 1, 1, 1
FROM scheduled_wakeups
UNION ALL
SELECT session_id, 'automation_run', id, 'owner', 'active', 1, 1, 1
FROM automation_runs
WHERE session_id IS NOT NULL
  AND state IN ('preflight_running', 'session_starting', 'running', 'awaiting_input', 'stopping', 'settling')
UNION ALL
SELECT child_session_id, 'automation_run', run_id || '|' || child_session_id, 'participant', 'cleanup', 1, 1, 1
FROM automation_run_descendants
WHERE cleanup_state <> 'confirmed'
UNION ALL
SELECT n.parent_session_id, 'managed_call_notice', n.completion_id, 'owner', 'notice',
    CASE WHEN n.state IN ('enqueued', 'accepted', 'pending_sync') THEN 1 ELSE 0 END, 0,
    CASE WHEN EXISTS (SELECT 1 FROM sessions AS r WHERE r.id = n.parent_session_id AND r.deleted_at_ms IS NULL) THEN 1 ELSE 0 END
FROM managed_call_notices AS n
WHERE n.state IN ('enqueued', 'accepted', 'pending_sync')
   OR (n.state = 'unknown' AND ((n.reason IN ('worker_stopped', 'turn_unconfirmed') AND n.echo_seq IS NOT NULL) OR n.reason = 'dispatch_unconfirmed'))
UNION ALL
SELECT n.parent_session_id, 'background_command_notice', n.completion_id, 'owner', 'notice',
    CASE WHEN n.state IN ('enqueued', 'accepted', 'pending_sync') THEN 1 ELSE 0 END, 0,
    CASE WHEN EXISTS (SELECT 1 FROM sessions AS r WHERE r.id = n.parent_session_id AND r.deleted_at_ms IS NULL) THEN 1 ELSE 0 END
FROM background_command_notices AS n
WHERE n.state IN ('enqueued', 'accepted', 'pending_sync')
   OR (n.state = 'unknown' AND ((n.reason IN ('worker_stopped', 'turn_unconfirmed') AND n.echo_seq IS NOT NULL) OR n.reason = 'dispatch_unconfirmed'))
UNION ALL
SELECT n.parent_session_id, 'subagent_notice', n.completion_id, 'owner', 'notice',
    CASE WHEN n.state IN ('enqueued', 'accepted', 'pending_sync') THEN 1 ELSE 0 END, 0,
    CASE WHEN EXISTS (SELECT 1 FROM sessions AS r WHERE r.id = n.parent_session_id AND r.deleted_at_ms IS NULL) THEN 1 ELSE 0 END
FROM subagent_notices AS n
WHERE n.state IN ('enqueued', 'accepted', 'pending_sync')
   OR (n.state = 'unknown' AND ((n.reason IN ('worker_stopped', 'turn_unconfirmed') AND n.echo_seq IS NOT NULL) OR n.reason = 'dispatch_unconfirmed'))
UNION ALL
SELECT n.parent_session_id, 'swarm_notice', n.completion_id,
    CASE WHEN n.parent_session_id = sw.coordinator_session_id THEN 'owner' ELSE 'participant' END,
    'notice',
    CASE WHEN n.state IN ('enqueued', 'accepted', 'pending_sync') THEN 1 ELSE 0 END, 0,
    CASE WHEN EXISTS (SELECT 1 FROM sessions AS r WHERE r.id = n.parent_session_id AND r.deleted_at_ms IS NULL) THEN 1 ELSE 0 END
FROM swarm_notices AS n
JOIN swarms AS sw ON sw.swarm_id = n.swarm_id
WHERE n.state IN ('enqueued', 'accepted', 'pending_sync')
   OR (n.state = 'unknown' AND ((n.reason IN ('worker_stopped', 'turn_unconfirmed') AND n.echo_seq IS NOT NULL) OR n.reason = 'dispatch_unconfirmed'))
UNION ALL
SELECT n.parent_session_id, 'workflow_notice', n.completion_id, 'owner', 'notice',
    CASE WHEN n.state IN ('enqueued', 'accepted', 'pending_sync') THEN 1 ELSE 0 END, 0,
    CASE WHEN EXISTS (SELECT 1 FROM sessions AS r WHERE r.id = n.parent_session_id AND r.deleted_at_ms IS NULL) THEN 1 ELSE 0 END
FROM workflow_notices AS n
WHERE n.state IN ('enqueued', 'accepted', 'pending_sync')
   OR (n.state = 'unknown' AND ((n.reason IN ('worker_stopped', 'turn_unconfirmed') AND n.echo_seq IS NOT NULL) OR n.reason = 'dispatch_unconfirmed'))
UNION ALL
SELECT n.parent_session_id, 'peer_notice', n.completion_id, 'owner', 'notice',
    CASE WHEN n.state IN ('enqueued', 'accepted', 'pending_sync') THEN 1 ELSE 0 END, 0,
    CASE WHEN EXISTS (SELECT 1 FROM sessions AS r WHERE r.id = n.parent_session_id AND r.deleted_at_ms IS NULL) THEN 1 ELSE 0 END
FROM peer_notices AS n
WHERE n.state IN ('enqueued', 'accepted', 'pending_sync')
   OR (n.state = 'unknown' AND ((n.reason IN ('worker_stopped', 'turn_unconfirmed') AND n.echo_seq IS NOT NULL) OR n.reason = 'dispatch_unconfirmed'))
UNION ALL
SELECT n.parent_session_id, 'approval_notice', n.completion_id, 'owner', 'notice',
    CASE WHEN n.state IN ('enqueued', 'accepted', 'pending_sync') THEN 1 ELSE 0 END, 0,
    CASE WHEN EXISTS (SELECT 1 FROM sessions AS r WHERE r.id = n.parent_session_id AND r.deleted_at_ms IS NULL) THEN 1 ELSE 0 END
FROM approval_notices AS n
WHERE n.state IN ('enqueued', 'accepted', 'pending_sync')
   OR (n.state = 'unknown' AND ((n.reason IN ('worker_stopped', 'turn_unconfirmed') AND n.echo_seq IS NOT NULL) OR n.reason = 'dispatch_unconfirmed'));

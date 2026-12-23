-- Work that is recorded outside this database holds its session with a row here
-- (specs/changes/chg-n24pzc-hub-sunset, "Work leases"). The first is the run of
-- an automation. `session_work` reads these rows in place of the old
-- `automation_runs` and `automation_run_descendants`, which nothing writes
-- since runs live in the actor ledger.
CREATE TABLE session_work_leases (
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    work_kind TEXT NOT NULL,
    work_id TEXT NOT NULL,
    PRIMARY KEY (session_id, work_kind, work_id)
);

DROP VIEW session_work;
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
SELECT session_id, work_kind, work_id, 'owner', 'active', 1, 1, 1
FROM session_work_leases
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

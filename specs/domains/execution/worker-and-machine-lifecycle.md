---
description: Read before changing Machine worker admission, Provider release binding, execution placement or process containment.
---

# Worker and Machine lifecycle

### req-e10001: Exact session release binding (CR-9)

Session identity includes Machine, Provider, installed version and generation
digest. Ordinary recovery retains the release; upgrades may not silently
repin an old login. A named release reload reserves an idle session and
fences prompts until its replacement is ready.

- Keep the auth-generation runtime home and native identity independent of
  the new release pin.
- Persist rollback intent and target pin together before stopping the old
  worker; reconcile interrupted reload against the surviving identity.
- Reject stale selection, incompatible carry and a prompt winning the race.
- Reconciliation keeps the original account and auth home; a failed
  authentication generation is not a worker release failure. Credential
  refresh or same-account sign-in may admit compatible newer credentials only
  on the selected Machine with current readiness proof; preserve the native
  session rather than start a blank thread. Never fall back to another account.

Source: `src/core/hub_provider_pins.rs`.

- Verified-by: `test:src/core/core_tests.rs::provider_reload_preserves_identity_and_fences_new_prompts`
- Verified-by: `test:src/core/core_tests.rs::named_release_changes_cannot_repin_or_reload_an_old_login`
- Verified-by: `test:src/core/core_tests.rs::provider_reload_reconciles_interrupted_reset_without_migrating_native_identity`
- Verified-by: `test:src/core/core_tests.rs::provider_reload_rejects_a_prompt_that_won_the_race`
- Verified-by: `test:components/server-runtime/src/server/machine_provider_tests.rs::auth_refresh_recovery_requires_newer_ready_credentials_on_the_selected_machine`

### req-e10002: Placement determines execution ownership

The runtime Machine hosts the Provider worker; split execution separately
binds an execution Machine, workspace and target lifetime. Native colocated
execution does not require a remote keeper. The target keeper, not the
transport connection, owns the split executor and its jobs. A lost keeper
requires a new admitted incarnation, not a restart under its old identity.
Placement belongs to the session: a session agent advance keeps the keeper
and the worktree, and Close is sent only when the session is deleted.

Source: `components/machine/src/execution_host.rs`,
`components/machine/src/machine_broker/worker_launch.rs`,
`src/worker/execution_launch.rs`.

- Verified-by: `test:components/server-runtime/src/server/agents/policy/resume_tests.rs::pending_recovery_keeps_the_execution_machine_of_its_binding`

### req-e10003: Recover only proven lost lifetimes

A fresh Describe on the current target connection is required to verify
a binding; reconnect invalidates prior readiness even with a reused epoch.
Recover using the saved binding and committed recovery identity. A target
not yet ready is a wait, not evidence that dispatch failed.

Source: `components/server-runtime/src/server/execution/recovery.rs`.

- Verified-by: `test:components/server-runtime/src/server/execution/recovery.rs::ready_binding_is_invalidated_by_reconnect_even_with_a_reused_epoch`
- Verified-by: `test:components/server-runtime/src/server/execution/recovery.rs::committed_recovery_replay_cannot_replace_its_lifetime_after_reboot`
- Verified-by: `test:components/server-runtime/src/server/execution/recovery.rs::a_target_that_is_not_ready_is_a_retried_wait_not_a_failed_send`

### req-e10004: Idle lifetime convergence

Controller periodically reconciles unverified idle split sessions even
without a new prompt. The pass is bounded (four recovered workers per pass,
30-second interval); fences are rechecked after asynchronous preflight.
Paused, trashed, busy, hibernating and Provider-fenced sessions do not get
replaced by this pass.

Source: `components/server-runtime/src/server/execution/reconciler.rs`.

- Verified-by: `test:components/server-runtime/src/server/execution/reconciler.rs::only_idle_unpaused_sessions_are_reconciled`

### req-e10005: Process-tree containment and exit evidence

Machine-owned process containment must precede native child execution.
Detached descendants remain owned by the containment group. A failed
pre-exec membership check must not run Provider code; leader exit alone
does not prove the tree is gone. Invalid group identity or a changed
namespace view is not evidence of successful termination.

Source: `src/cgroup/containment.rs`,
`components/machine/src/execution_host/process_tree.rs`.

- Verified-by: `test:components/machine/src/cgroup_containment_tests.rs::failed_pre_exec_membership_never_runs_provider_code`
- Verified-by: `test:src/worker_execution/tests.rs::relayed_exit_evidence_retires_a_process`

### req-e1000p: Unattended release adoption respects idle windows

Per-session opt-in defaults off; a one-shot when-idle request and a
Machine fleet maintenance policy are separate choices. Automatic adoption
requires a newer stable release and must not interrupt active work.

- Fleet updates preserve Provider cache windows. Long-unused workers can
  defer adoption until the session is next opened.
- A settled workerless exited session can be repinned without waking it, but
  only after its Machine has reported, on this connection, that it has no
  worker for it.
- A start that the Machine refuses for an earlier worker is not retried. Its
  prompt stays queued, and the session's last status keeps the true reason,
  also after a restart of the Controller, until a person reloads.
- When the connection ends during a reload, what the Machine reports decides,
  and nothing starts by itself. The new worker is taken. The old one gets its
  release back once no stop can reach it. With any other live worker, or while
  the way back has no answer, the session keeps waiting and says so until a
  person reloads. It stops only when no worker was named for longer than any
  start or stop takes: one that is missing may still run and register again.
- A failed unattended update holds that release on its Machine for 24 hours;
  explicit one-shot requests are not subject to that hold.
- Read the individual session's opt-in setting without cloning unrelated
  settings. The frequent update-readiness poll evaluates the current
  visible offer, worker pin and prompt state without materializing the
  full Session list or internal Provider contracts.

Source: `components/server-runtime/src/server/session_provider_updates.rs`,
`src/core/session_broadcast.rs`.

- Verified-by: `test:components/server-runtime/src/server/session_provider_updates.rs::policy_is_opt_in_session_scoped_and_restored`
- Verified-by: `test:components/server-runtime/src/server/session_provider_updates.rs::fleet_idle_threshold_preserves_provider_cache_windows`
- Verified-by: `test:components/server-runtime/src/server/session_provider_updates.rs::a_worker_nobody_uses_waits_for_its_next_open`
- Verified-by: `test:components/server-runtime/src/server/client_commands/upgrade_tests.rs::a_binding_changes_only_after_the_machine_said_there_is_no_worker`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/refused_start.rs::a_refused_start_says_why_and_starts_only_when_a_person_reloads`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/actor/interrupted_update.rs::an_update_beside_an_unknown_worker_waits_for_a_reload`
- Verified-by: `test:src/remote_runtime/interrupted_reload/tests.rs::a_live_worker_that_cannot_be_taken_is_waited_for_and_shown`
- Verified-by: `test:components/server-runtime/src/server/session_provider_updates.rs::automatic_updates_never_downgrade_or_guess_a_version`
- Verified-by: `test:components/server-runtime/src/server/session_provider_updates.rs::provider_update_poll_avoids_full_snapshot_materialization`
- Verified-by: `test:src/core/session_broadcast.rs::provider_update_poll_preserves_offer_and_worker_admission`

### req-e1000s: Worker retirement fences replacement and prompt delivery

Inspection of a crashed session preserves its failure. Explicit preparation
can recycle a crashed worker while retaining the native thread and cwd.
A disconnected runtime Machine defers open reconciliation, not inspection.
Keep the Session selected with its existing history and drafts and report
the temporary Machine wait once its automatic redials have had 30 s, or at
once when the Controller already marked the Machine offline; only absence from the authoritative Session list
permits fallback to another Session.
A crashed-worker drain fences prompt admission and replacement until
retirement evidence arrives. Unacknowledged uncertain effects block drain
admission; stale connection acknowledgements do not settle it.

Source: `src/supervisor.rs`,
`components/machine/src/machine_broker/crashed_drain.rs`.

- Verified-by: `test:src/supervisor.rs::inspecting_a_crashed_session_preserves_the_failure_without_restarting`
- Verified-by: `test:components/server-runtime/src/server/client_commands/open.rs::open_disconnected_machine_retains_session_and_publishes_presence`
- Verified-by: `test:web/src/newSessionWorkspace.test.ts::opening a session on a disconnected Machine keeps the selected history and reports its wait`
- Verified-by: `test:src/supervisor.rs::crashed_session_recycles_worker_and_resumes_native_thread`
- Verified-by: `test:components/machine/src/machine_broker/crashed_drain.rs::full_crashed_drain_fences_prompts_and_emits_retired_notice_on_disconnect`
- Verified-by: `test:components/machine/src/machine_broker/crashed_drain.rs::drain_refuses_legacy_worker_legacy_controller_and_unacked_uncertain_effect`
- Verified-by: `test:components/machine/src/machine_broker/crashed_drain.rs::lost_ack_replays_pending_drain_on_same_epoch_reconnect_and_rejects_stale_connection_ack`

### req-q4fgdy: Remote runtime and target maintain truthful independent authority

For the approved Studio split deployment, the native runtime owns its
Provider API connections, clock, conversation and credentials; project
tools, paths and processes belong to the authenticated bound target.
Provider public egress uses the approved native uplink; cross-host tool
transport uses only the infrastructure owner's approved route.
A missing route/target is unavailable (not permission to run the command
on the runtime Machine); preserve exact operation identity and uncertain
mutation results. Agents do not repair network policy or select alternate
paths. Runtime and target workspace identity are not inferred from names.

Present accurate cwd, OS and shell and the runtime's actual calendar
context; do not mix private transport diagnostics or infrastructure-only
metadata into ordinary tool responses. User/repository/command/MCP data
retain their meaning; no falsification or filtering of actual execution
content. The deployment's runtime timezone is UTC; a process environment
setting alone does not prove time or routing correctness. Recheck actual
runtime API and target transport on IPv4/IPv6 and native initialization,
ordinary execution, reconnect and unknown-result handling after upgrades.
Evidence is bounded to the accepted runtime/target pair, not a guarantee
about Provider eligibility or arbitrary output. Infrastructure-specific
transport configuration remains outside Matrix.

Source: `docs/execution-environments.md#public-egress`,
`src/worker_execution/`, `plugins/claude-code/runtime/context-mod.js`.

- Verified-by: `test:src/worker_execution/tests.rs::lost_mutation_replies_mark_the_effect_uncertain_durably`
- Verified-by: `test:components/machine/src/worker_execution_tests.rs::reconnect_preserves_effect_identity_and_fences_replies`
- Verified-by: `manual:Record owner-approved deployment audit of runtime egress and authenticated target binding, actual process/timezone observations, and clean native-protocol acceptance; not a production test in this draft.`

### req-2e2834: Native background activity is an independent retention pin

Native task lifetime outlives a turn response when the provider reports
background work; preserve confirmed task identity and stop only that
scope. Do not hibernate a worker while active native tasks or uncertain
activity pins remain. Direct-native activity notifications are admitted
only for the matching actual launch contract. Unknown activity holds the
pin; explicit idle cannot clear another source's background ownership,
foreground-only activity is not a fake background row, and optional,
bounded task rows maintain exact membership even at the same count.
Acceptance of a mode's code is not authorization to enable that mode on
another host.

Source: `src/acp_direct_native.rs`, `src/acp_background_tasks.rs`.

- Verified-by: `test:src/acp_direct_native.rs::direct_native_notifications_are_ignored_for_other_launches`
- Verified-by: `test:src/acp_direct_native.rs::direct_native_idle_does_not_clear_another_background_source`
- Verified-by: `test:src/acp_direct_native.rs::direct_native_exact_counts_fold_into_the_legacy_level_and_unknown_is_fail_closed`
- Verified-by: `test:src/acp_direct_native.rs::direct_native_task_projection_bounds_rows_and_fields_without_clearing_unknown_pins`
- Verified-by: `test:src/acp_direct_native.rs::direct_native_delayed_notification_keeps_hibernation_blocked_after_new_turn`

### req-7n6f2k: Observed serialized account admission cannot downgrade silently

In addition to per-account Machine admission (req-a8k2pn), the Controller
durably remembers serialized scope requirements it has observed for the
Machine. Missing inventory, older protocol or unconfirmed admission for
a required scope is not permission to use Concurrent behavior. An explicit
authorized maintenance decision is needed to remove that requirement.
Stop/retry does not allow an old worker reservation to spawn under a
superseded fence. No general serialization or direct-native enablement is
implied for accounts without a requirement.

Source: `components/store/src/store/serialized_requirements.rs`,
`components/machine/src/account_admission.rs`,
`components/wire/src/machine_protocol/account_admission.rs`.

- Verified-by: `test:components/store/src/store/serialized_requirements.rs::account_admission_sqlite_latch`
- Verified-by: `check:test-postgres`
- Verified-by: `test:components/machine/src/account_admission/tests.rs::account_admission_replacement_keeps_operation_and_fences_old_owner`

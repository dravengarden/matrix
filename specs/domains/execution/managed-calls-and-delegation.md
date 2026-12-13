---
description: Read before changing managed call routing, completion notices, background task projection or child session orchestration.
---

# Managed calls and delegation

### req-e1000c: Managed calls preserve their admitted release

Managed children are separate sessions; a crashed managed child cannot be
reloaded onto a different Provider release. Read-only managed sessions
must not send startup or replayed permission overrides.

Source: `src/core/hub_provider_pins.rs`,
`src/acp_session_setup.rs`, `components/server-runtime/src/server/managed_calls/runner.rs`.

- Verified-by: `test:src/core/managed_call_tests.rs::a_crashed_managed_child_is_never_reloaded_onto_another_provider_release`
- Verified-by: `test:src/acp_session_conformance_tests.rs::managed_read_only_never_sends_startup_or_replayed_permission_overrides`

### req-e1000d: Bounded review selection

Managed review selection enforces risk and effort tiers, not just requested
preset names. Continued reviews remain within the declared tier; review
policy and allowed call targets are separate from model evidence. A stored
reviewer family the current generation no longer signs (Codex `sol`) is
ignored rather than invalidating stored preferences.

Source: `components/server-runtime/src/server/managed_calls/selection.rs`.

- Verified-by: `test:components/server-runtime/src/server/managed_calls/selection.rs::routing_tiers_choose_and_bound_reviewers_within_the_family_lists`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/selection.rs::a_continued_review_round_stays_inside_its_declared_tier`

### req-e1000e: Durable completion notice delivery

A terminal call and its notice have separate lifecycle evidence. On restart,
recover notices before send; fence uncertain post-send delivery instead of
resending. Owner withdrawal is durable. Reading the terminal result
consumes and withdraws a queued notice; result relay reservation and
notice claim are mutually exclusive.

Source: `components/server-runtime/src/server/managed_calls/notice_delivery.rs`.

- Verified-by: `test:components/server-runtime/src/server/managed_calls/notice_delivery/tests.rs::restart_recovery_replays_pre_send_fences_post_send_and_respects_owner_withdrawal`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/notice_delivery/tests.rs::reading_terminal_result_marks_consumed_and_withdraws_queued_notice`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/notice_delivery/tests.rs::result_relay_reservation_and_notice_claim_are_mutually_exclusive`

### req-e1000f: Background activity is reconcilable beyond transcript tails

Maintain one durable transcript anchor per task identity. Reconnect
reconciles anchored observations against current worker incarnation and
watermark; terminal updates outside the recent tail must still repair
the original row. Passive command output reads do not consume completion
notices. A native task is never classified as an undeliverable Matrix result.
Only an explicit terminal non-delivery notice reason (parent_unavailable or
turn_not_completed) that will not be retried on wake is undeliverable;
owner unavailability alone and queued notices remain unknown.

Source: `components/server-runtime/src/server/background_tasks.rs`,
`components/server-runtime/src/server/background_commands.rs`,
`components/server-runtime/src/server/session_tasks/projection.rs`.

- Verified-by: `test:components/server-runtime/src/server/background_tasks_tests.rs::sqlite_background_tasks_reconciliation_contract`
- Verified-by: `test:components/server-runtime/src/server/background_commands/passive_read_tests.rs::sqlite_task_output_keeps_command_completion_notices`
- Verified-by: `test:components/server-runtime/src/server/session_tasks/projection.rs::delivery_projection_requires_affirmative_evidence`
- Verified-by: `test:components/server-runtime/src/server/session_tasks/projection.rs::hibernated_owner_only_pins_explicitly_lost_matrix_notice`

### req-e1000g: Child lifecycle is independent of parent presentation

Native child sessions project one live row; stopping one child must not
stop its parent. Durable subagent IDs accept legacy and short forms.
Explicit model selection must match advertised options, including grouped
options; the selected model persists for child worker launch.

Source: `src/acp_subagent_routing.rs`,
`components/server-runtime/src/server/subagents.rs`.

- Verified-by: `test:src/acp_session_conformance_tests.rs::a_child_session_is_one_live_row_and_stops_alone`
- Verified-by: `test:components/server-runtime/src/server/subagents.rs::durable_subagent_id_accepts_legacy_hex_and_short_crockford`
- Verified-by: `test:components/server-runtime/src/server/subagents.rs::validate_requested_model_checks_advertised_flat_and_grouped_options`
- Verified-by: `test:components/server-runtime/src/server/subagents.rs::child_model_preference_persists_on_hub_for_worker_launch`

### req-e1000h: Swarm status respects participant visibility

Controller owns swarm membership and board state; worker status must
redact peer initial prompts and private fields, including plan channels
not visible to that actor. Stopping or closing is a state transition,
not permission to expose other members' private data.

Source: `components/server-runtime/src/server/swarms.rs`,
`components/server-runtime/src/server/swarms/board.rs`.

- Verified-by: `test:components/server-runtime/src/server/swarms.rs::worker_status_redacts_peer_initial_prompt_and_private_fields`

### req-e1000j: Workflow results obey the declared closed schema

Workflow coordination is Controller-owned; execution is target-hosted.
Validate supported schema keywords before admission and validate finish
values against the admitted schema. Bound the canonical finish JSON to
240 KiB rather than accepting an unbounded tool result.

Source: `components/server-runtime/src/server/workflows.rs`,
`components/server-runtime/src/server/workflows/schema.rs`.

- Verified-by: `test:components/server-runtime/src/server/workflows/schema.rs::closed_schema_rejects_unsupported_keywords_and_validates_instances`
- Verified-by: `test:components/server-runtime/src/server/workflows/schema.rs::finish_value_enforces_canonical_240kib_budget`

### req-e1000q: Workflow admission and completion are separately durable

Admission is idempotent for the same operation and argument digest;
conflicting arguments fail. The initial state is starting, with a
separately reserved synchronous wait if requested. Workflow completion
uses a reserved, typed notice identity rather than a new user prompt.

Source: `components/store/src/store/workflows/`,
`components/server-runtime/src/server/workflows.rs`.

- Verified-by: `test:components/store/src/store/workflows/tests.rs::sqlite_workflows_lifecycle_and_agents`

### req-e1000r: Swarm turn settlement requires a durable turn boundary

Member start records its initial turn notice; accepted delivery and
persisted turn-end evidence allow the turn to settle. A silent completed
turn still emits a system note to the board.

Source: `components/server-runtime/src/server/swarms/reconcile.rs`,
`components/store/src/store/swarms/`.

- Verified-by: `test:components/store/src/store/swarms/tests.rs::sqlite_swarms_conformance`

### req-rdx9ea: Watch recovery uses the original prompt and durable turn facts

Resolve watched prompt progress from current Hub evidence first; when that
is insufficient, wait for the bounded write-behind barrier for the target
Session and its ordering dependencies, then consult Store echo/dispatch/turn
evidence, including full final text and tool-call count beyond the retained
tail. An independent failed Session lane does not invalidate a confirmed
target turn. Failed, lost or unacknowledged target evidence delays
observation; never fabricate Unknown or Finished. Restart re-arms known queued/running
work using the original deadline and Session identity; preserve exact notice
and dispatch IDs and already-settled results. A recycled Session ID, an
expired watch or unmatched turn cannot authorize replay.

Delegated completion reports deterministic tool-call counts from the
observed finished turn, without inventing worktree evidence. Idle delegated
workers may hibernate after the admitted cache/context window (at least
30 minutes for the delegated path), never while an open watch, in-flight
work, queue or native background pin prevents reclamation. Need for native
resume remains independent of hibernation.

Source: `components/server-runtime/src/server/peer_notices.rs`,
`components/server-runtime/src/server/peer_notices/recovery.rs`,
`components/server-runtime/src/server/session_context/rollover.rs`.

- Verified-by: `test:components/server-runtime/src/server/peer_notices.rs::peer_watch_live_long_turn_waits_for_durable_reply_and_tools`
- Verified-by: `test:components/server-runtime/src/server/peer_notices.rs::peer_notice_prompt_progress_reads_a_finished_reply_after_restore`
- Verified-by: `test:components/server-runtime/src/server/peer_notices.rs::peer_notice_prompt_progress_retries_a_turn_end_racing_the_durable_read`
- Verified-by: `test:components/server-runtime/src/server/store_writer_tests.rs::freeze_lineage_prefix_fails_ack_when_target_session_events_were_dropped_as_poisoned`
- Verified-by: `test:components/server-runtime/src/server/store_writer_tests.rs::scoped_prompt_evidence_does_not_bypass_a_global_predecessor`
- Verified-by: `test:components/server-runtime/src/server/peer_notices/recovery.rs::peer_watch_rearms_a_restored_running_or_queued_prompt`
- Verified-by: `test:components/server-runtime/src/server/peer_notices/recovery.rs::peer_watch_recovery_and_live_poll_defer_failed_reads_then_finish_from_store`
- Verified-by: `test:components/server-runtime/src/server/peer_notices/recovery.rs::peer_watch_recovery_refuses_a_recycled_session_id`
- Verified-by: `test:components/server-runtime/src/server/peer_notices.rs::peer_notice_turn_facts_are_only_for_delegated_finished_turns`
- Verified-by: `test:components/server-runtime/src/server/session_context/rollover.rs::rollover_hibernates_idle_delegates_at_thirty_minutes_only_without_a_watch`

### req-cx63ra: Codex new work runs GPT-6.3-Astra only

The Codex Plugin signs only `gpt-6.3-astra` presets (`astra-6-3-<effort>`),
defaults to `medium`, and Codex routing rows name only `gpt-6.3-astra`:
routine, elevated and declared high-risk reviews and design reviews,
economy, analysis, context asks and noncritical delegation use `medium`.
Only the critical class automatically selects `high`. Routine reviews
still allow explicit `low` or `medium`. Fresh managed calls and agent-created sessions
that name a `gpt-6.2-*` model or a retired Codex preset are refused with
`model_retired`; continuations of existing children resolve their recorded
preset on the child's pinned generation and are never refused or
substituted for being on 6.2.

- Verified-by: test:components/server-runtime/src/server/managed_calls/selection.rs::codex_routing_uses_only_astra_6_3_tiers
- Verified-by: test:components/server-runtime/src/server/managed_calls/selection.rs::fresh_codex_calls_refuse_retired_6_2_models
- Verified-by: test:components/server-runtime/src/server/managed_calls/selection.rs::a_6_2_review_child_continues_without_substitution

### req-cx63rb: Astra efforts above high need explicit human approval

Any Astra effort other than `low`, `medium`, `high` or unset is restricted:
it is never chosen automatically, and a review, analysis or agent-created
session naming it is admitted only on an explicit human request or approval
(chat request or approval in the owner turn, or Matrix UI `Allow once`);
otherwise it is refused with `astra_max_approval_required`. Owner reviewer
preferences never bypass the gate.

- Verified-by: test:components/server-runtime/src/server/managed_calls/coordinator/astra_gate.rs::restricted_efforts_cover_everything_above_high
- Verified-by: test:components/server-runtime/src/server/managed_calls/coordinator/astra_gate.rs::classifies_positive_negated_conditional_and_non_max_astra_mentions

### req-cx63rc: Path-derived risk never selects Codex's critical row

In route resolution, Codex automatically selects its `critical` row only for
declared `critical` risk with a category and a non-empty reason. A critical
class derived from `high` or repository paths is capped at `elevated`
for Codex and reported as a hint, while other Providers' classes are
unchanged.

- Verified-by: test:components/server-runtime/src/server/managed_calls/selection/resolve.rs::codex_caps_path_derived_critical_at_elevated

---
description: Read before changing session agent rows, agent-scoped runtime frames, native conversation attribution, session agent advance or agent-scoped Machine journals.
---

# Session agents

A session is a stable conversation served by a sequence of session agents,
each with its own Provider, account and native conversation. Exactly one
agent is active; retired agents are permanently stopped but keep their
native, retention and revocation scope. Until the in-place switch ships,
every session has one agent and the agent advance runs only from the
Controller/Machine test harness.

### req-sg1a01: Session agents mirror the projection until the strict check

Every session has a `session_agents` row per agent, keyed by
`(session_id, agent_no)`, with exactly one `active` row, plus one activation
segment per activation. Agent 1 is backfilled from `sessions`. Until a
strict-check release, the `sessions` agent columns are authoritative. Every
writer of an agent column, on both backends, updates the active agent row in
the same transaction, and a structure test rejects any writer outside that
inventory. An idempotent startup reconciler inserts missing agents and
segments and copies drifted projection values, including rows written by a
rolled-back Controller. Restore projects the active agent number, and the
durable-store copy covers the new tables.

- Verified-by: test:components/store/src/store/session_agents.rs::agent_one_is_backfilled_and_mirrors_every_projection_writer
- Verified-by: test:components/store/src/store/session_agents.rs::reconciler_repairs_rows_written_by_a_rolled_back_controller
- Verified-by: test:components/store/src/store/session_agents.rs::restore_projects_the_active_agent_number
- Verified-by: test:components/store/src/store/copy.rs::copy_contract_covers_the_complete_migrated_schema

### req-sg1a02: Runtime frames carry the launching agent's number

`StartSession`, `WorkerSnapshot`, worker events and crashed-worker drain
frames carry an optional `agent_no`, omitted for agent 1. The Machine binds
each worker handle to the verified agent of the launch that spawned or
adopted it and stamps that value; it never trusts a worker-reported value.
The Controller refuses a frame, snapshot or placeholder from a non-active
agent before any projection, account signal, turn end or uncertain-effect
record. For every session with a reported launch, it requires agent number,
Provider, account and execution binding to match; release pins remain
reconcilable.

- Verified-by: test:src/remote_runtime.rs::frames_from_a_retired_agent_are_rejected
- Verified-by: test:src/remote_runtime/highwaters.rs::retired_agent_turn_end_and_uncertain_effect_are_not_recorded
- Verified-by: test:src/core/hub_provider_pins.rs::default_account_snapshot_with_another_agent_identity_is_rejected

### req-sg1a03: Native conversations are attributed to their agent

Native roots, subagent observations and transcript anchors record their
agent. Legacy subagent events are attributed through the session's agent
activation segments, so an agent that is switched back keeps every segment.
A root is released only by a change within its agent, and a replaced root is
kept with its session (req-6d2x7p in session-deletion-lifecycle); an agent advance
releases nothing and never adds the retired agent's native id to the
cleared-native fence. Purge enqueue, rearm, purge `operation_id`, child-UUID
guards and fork scopes use the attributed agent's Provider and account.
Reference checks consider every agent of every surviving session.

- Verified-by: test:components/store/src/store/native_conversation_purges/tests.rs::agent_advance_is_not_a_native_release
- Verified-by: test:components/store/src/store/native_conversation_purges/tests.rs::purge_scope_uses_each_agents_provider_and_account
- Verified-by: test:components/store/src/store/native_conversation_purges/tests.rs::switch_back_segments_attribute_legacy_subagent_events
- Verified-by: test:components/store/src/store/native_conversation_purges/tests.rs::references_cover_retired_agents
- Verified-by: test:src/core/runtime_epoch_fence.rs::advance_does_not_blocklist_the_retired_native_id

### req-sg1a04: Full Clear discards every agent's native conversation

A full Clear releases and enqueues the roots and attributed child ids of
every agent of the session, each under that agent's scope. It clears every
agent's native id and records each discarded id in the cleared-native fence,
all in the one transaction that deletes the transcript, so no switch back
resumes cleared history. The rollover and fork reset discard only the active
agent's context. The store returns the merged fence, which the Hub installs.
The fence holds at least `max(8, 2 × agent count)` ids.

- Verified-by: test:components/store/src/store/native_conversation_purges/tests.rs::clear_releases_every_agents_native_conversations_under_their_own_scope
- Verified-by: test:src/core/clear_conversation.rs::hub_installs_the_merged_fence_returned_by_clear

### req-sg1a05: Purge guards and retention cover retired agents

On both backends, a hard purge or expired prompt-dispatch purge waits while
an uninstall of any agent's Plugin is unfinished. Auth-generation pins,
including both retention adapters' Controller inputs, and Plugin package
generation retention, including the catalog retention pass, include every
agent of every unpurged session.

- Verified-by: test:components/store/src/store/session_lineage/pg.rs::purge_waits_for_uninstall_of_any_agent_provider
- Verified-by: test:components/store/src/store/prompt_dispatches.rs::expired_dispatch_purge_waits_for_any_agent_provider_uninstall
- Verified-by: test:components/store/src/store/auth_generation_retention.rs::retired_agents_pin_their_auth_generation
- Verified-by: test:components/server-runtime/src/server/background_jobs/auth_retention.rs::named_retention_includes_retired_agent_pins
- Verified-by: test:components/server-runtime/src/server/background_jobs.rs::catalog_retention_keeps_retired_agent_digests

### req-sg1a06: Machine journals and agent-distinguishing interfaces use a session agent key

Machine protocol 73 advertises session agents. Agent 1 keeps the legacy
session-keyed worker-exit, donor, stop and preparation files in their
existing formats. Agents ≥ 2 use versioned files under a separate
`session-agents/` root that no older scanner reads, with preparations keyed
by session, operation and agent. These files outlive session deletion exactly
as the legacy files do.

The following take a `SessionAgentKey` newtype rather than a bare session id,
so a missed call site fails to compile, and a structure test rejects a bare
session-id parameter in them:
- account admission reservations and worker evidence;
- worker-exit journal access;
- stop command identity;
- the advance journal.

The key has no conversion from a string. Stop command ids keep the legacy
hash for agent 1 and include the agent above it.

Account stop, quiesce, candidate scans, owner stop handling and startup stop
recovery concern only the current agent and stay session-keyed. A command or
recovered marker naming an agent other than the current one, taken from the
advance journal with agent 1 when absent, is refused without any effect. An
agent advance does not touch the session deletion, incarnation or cleanup
namespaces.

- Verified-by: test:components/machine/src/machine_plugins/account_stop/worker_exit.rs::journals_are_scoped_by_session_agent
- Verified-by: test:components/machine/src/machine_plugins/account_stop/worker_exit.rs::agent_one_keeps_the_legacy_slot_formats
- Verified-by: test:components/machine/src/machine_broker/session_agents.rs::agent_journals_survive_delete_session_during_revocation
- Verified-by: test:components/machine/src/machine_broker/session_agents.rs::stop_naming_a_non_current_agent_is_refused_without_effect
- Verified-by: test:components/machine/src/machine_broker/session_agents.rs::startup_recovery_ignores_a_retired_agents_legacy_stop_marker
- Verified-by: test:components/wire/src/session_agent_key.rs::agent_distinguishing_interfaces_take_no_bare_session_id
- Verified-by: test:components/wire/src/provider_account.rs::account_stop_command_id_keeps_the_legacy_hash_for_agent_one

### req-sg1a07: Agent identity changes only through a recoverable advance of a fully stopped agent

The Machine refuses a declaration or ensure whose agent number, Provider or
account differs from the session's recorded current agent. A declaration
without an agent number matches the current agent when its Provider and
account do, and is accepted as today while agent 1's identity is unrecorded.

`AdvanceSessionAgent` carries the source and target agent references: agent
number, Provider and account, never auth generation or release pins, which
change within an agent. Agent-1 sessions have no advance journal; the first
advance creates it from the Controller-supplied source, and an abort for a
session without a journal writes only the abort tombstone. Without a
journal, the source must be agent 1; no declaration, worker or exit receipt
is required, so hibernated, default-account and never-launched sessions
advance too.

**Rule A.** The source agent must be fully stopped: its worker tree exit
confirmed, every account stop or quiesce for it settled, and no admission
held. On a Direct Machine a settled exit receipt for the source's account
is authoritative. Without one, the exit proof also covers predecessor-era
workers (req-dx7e2a), and an adopted named worker settles its receipt as
req-dx7e2b describes. The Machine journals the exit proof with the advance,
and the Controller stores it with the retired agent. A retired agent is
therefore permanently stopped.

The Machine refuses an aborted operation, answers an exact replay with the
same receipt, and answers pre-effect refusals distinctly. A committed
advance clears the session's in-memory and staged reset declarations, and
only the quiescence entries created by stops of the source agent.

The Controller holds an asynchronous per-session advance reservation and
persists the planned and stop-requested phases before writing the command.
`AdvanceSessionAgent` requires the Direct era fence protocol; query and
abort keep protocol 73. The Controller plans a new advance, and moves a
planned advance to stop-requested, only on a Machine at that protocol or
later; otherwise the plan stays abortable.
It persists the Machine receipt on arrival. It aborts only from the planned
phase or through a durable Machine abort tombstone, never from a read-only
query, and otherwise commits forward after disconnect or either side's
restart. The commit flushes buffered writes, then in one transaction
allocates the marker sequence and writes the new agent, the retirement with
its exit evidence, the segment, the projection, the `agent_switched` marker
and the committed phase. Below protocol 73 the Controller launches no
session whose active agent is not 1.

- Verified-by: test:components/machine/src/machine_broker/session_agents.rs::declare_refuses_agent_identity_change_without_advance
- Verified-by: test:components/machine/src/machine_broker/session_agents.rs::advance_requires_exited_tree_is_idempotent_and_survives_restart
- Verified-by: test:components/machine/src/machine_broker/session_agents.rs::advance_refuses_an_unsettled_stop_and_records_exit_evidence
- Verified-by: test:components/machine/src/machine_broker/session_agents.rs::first_advance_creates_the_journal_and_abort_without_journal_writes_only_a_tombstone
- Verified-by: test:components/machine/src/machine_broker/session_agents.rs::abort_tombstone_refuses_a_late_advance_from_an_old_connection
- Verified-by: test:components/machine/src/machine_broker/session_agents.rs::advance_after_an_in_place_auth_transition_matches_the_current_agent
- Verified-by: test:src/remote_runtime/session_agent_advance.rs::advance_recovers_after_disconnect_and_either_restart
- Verified-by: test:components/store/src/store/session_agents.rs::advance_commit_is_atomic_on_both_backends
- Verified-by: test:components/wire/src/machine_command_protocol.rs::advance_requires_the_direct_era_fence_protocol_while_query_and_abort_stay_at_73
- Verified-by: test:src/remote_runtime/session_agent_advance.rs::advance_is_neither_planned_nor_resumed_below_the_direct_era_fence_protocol

### req-dx7e2a: Direct worker absence proof covers predecessor-era workers

On a Direct Machine, Rule A exit proof for a source agent that has no
settled worker-exit receipt for its account must also cover workers that an
earlier broker started without a launch-owner record. This applies to
default-account and never-launched named-account sources alike. A settled
receipt for the agent's account stays authoritative.

**The fence.** Brokers keep a durable socket-custody record. A broker
starts with the fence raised in memory and decides custody before it
attaches durable state. Custody is broken, which raises a durable
predecessor-era fence, when any of these holds:

- the broker inherits its socket from systemd;
- the record is missing or unreadable, or a boot identity is unknown;
- on the same boot, the record no longer identifies the socket at the path.

A known boot change clears the fence only when the socket path is absent or
still holds the recorded socket; any other socket or a failed stat is
broken. The broker persists the fence before it replaces the socket.
Custody I/O failure never stops the broker; it keeps the fence raised in
memory.

**The proof.** While the fence is raised, an advance needs an at-advance
proof, taken under the session lifecycle gate and the Direct PID lock:

- The broker selects candidates among live processes of its uid by command
  name, against worker binary names truncated to the platform's name
  length.
- No candidate other than this incarnation's owned PID may have arguments
  naming this Machine's worker socket and the session.
- An unreadable command name of a live process, unreadable arguments of a
  candidate that is still alive, or a platform without enumeration is not
  proof.
- A scan that finds no unowned worker for any session clears the fence
  durably.
- A fresh launch, its PID, its exit, an exited or absent owner record, the
  absence of a recorded process group, and adoption of a reconnecting peer
  never clear the fence or satisfy the proof.

**Compatibility.** Launch-owner and worker-exit record formats stay
unchanged, so the previous Machine release can run on the same store.
Returning from it raises a new fence.

Source: `components/machine/src/machine_broker/session_agents.rs`,
`components/machine/src/machine_broker.rs`.

- Verified-by: test:components/machine/src/machine_broker/session_agents.rs::rollback_gap_refuses_advance_until_current_direct_owner_exits
- Verified-by: test:components/machine/src/machine_broker/session_agents.rs::direct_custody_break_raises_a_durable_era_fence
- Verified-by: test:components/machine/src/machine_broker/session_agents.rs::boot_change_clears_the_fence_only_for_an_absent_or_recorded_socket
- Verified-by: test:components/machine/src/machine_broker/session_agents.rs::inherited_listener_breaks_custody_and_fence_starts_raised
- Verified-by: test:components/machine/src/machine_broker/session_agents.rs::era_proof_filters_by_command_name_and_fails_closed_only_on_live_unreadable_candidates
- Verified-by: test:components/machine/src/machine_broker/session_agents.rs::settled_exit_receipt_stays_authoritative_and_unreceipted_sources_need_the_era_proof
- Verified-by: test:components/machine/src/machine_broker/session_agents.rs::machine_wide_era_proof_clears_the_fence_across_restart
- Verified-by: test:components/machine/src/machine_broker/session_agents.rs::custody_write_failure_starts_the_broker_with_a_raised_fence

### req-dx7e2b: An adopted contained Direct worker's exit settles its exact launch receipt

When a broker adopts a reconnecting Direct worker, it binds exit
settlement to the session's current unsettled worker-exit receipt only
when all of these hold:

- the receipt is for a named account and carries containment;
- that account equals the current agent's account when one is recorded, or
  otherwise agrees with any declaration the broker holds;
- the peer process is a member of exactly that receipt's containment group
  (same directory and inode on the recorded boot).

A later registration of the same process may fill a binding that an
earlier one skipped, but never replaces a binding. After the worker's
process group is gone, the broker settles the receipt for that exact launch
only through passive containment-empty confirmation. It never signals
during that confirmation, and process-group absence alone is never subtree
proof.

- If confirmation fails for any reason, the broker releases the leader's
  PID ownership but leaves the receipt unsettled. Replacement and advance
  stay fenced until the group is confirmed empty or an explicit containment
  stop records the exit.
- Once the exact launch is settled, the launch owner is marked exited if it
  still matches the adopted epoch and PID.
- Adoption without a qualifying receipt, account or membership binds no
  settlement.
- A receipt that names a different launch is never written.

Source: `components/machine/src/machine_broker/session_agents.rs`,
`components/machine/src/machine_plugins/account_stop/worker_exit.rs`.

- Verified-by: test:components/machine/src/machine_broker/session_agents.rs::adopted_named_direct_exit_settles_exact_containment_receipt
- Verified-by: test:components/machine/src/machine_broker/session_agents.rs::adopted_named_direct_exit_with_live_descendant_stays_fenced_until_containment_stop
- Verified-by: test:components/machine/src/machine_broker/session_agents.rs::adopted_named_direct_without_matching_membership_binds_no_settlement
- Verified-by: test:components/machine/src/machine_broker/session_agents.rs::adopted_binding_checks_recorded_and_unrecorded_agent_accounts
- Verified-by: test:components/machine/src/machine_broker/session_agents.rs::reconnect_after_skipped_binding_fills_the_settlement_slot

### req-sg1a08: Placement survives an agent advance

Split bindings and their keepers belong to the session. An advance keeps the
keeper and never closes it, and it is refused before any effect when the
target Provider cannot accept the binding's executor. A colocated account
change rebinds the finalized binding with every marker-attested field
unchanged. A first move to Antigravity direct-native attests the session's
existing worktree, dirty or not. It reuses an existing marker only with all
of its fields, and for an in-place marker also the workspace, source path and
inode, and refuses a foreign or missing one.

- Verified-by: test:components/server-runtime/src/server/execution/sessions.rs::split_binding_survives_agent_advance_and_close_stays_deletion_only
- Verified-by: test:components/server-runtime/src/server/colocated_preparation.rs::colocated_account_rebind_keeps_marker_identity
- Verified-by: test:components/store/src/session_workspace/colocated.rs::attest_existing_dirty_session_worktree

### req-sg1a09: Readers understand the agent switch marker

`agent_switched` is a non-destructive context boundary. Every Rust, SQL and
Web reader uses one of two owned predicates: destructive Clear, which the
marker is not, or context boundary, which includes Clear, rollover and the
marker. A structure test rejects marker literals elsewhere.

- History boundary, renewal, answer-id, turn lookup, delegation delivery,
  pinned-document, managed-call history and user-turn readers recognise the
  marker.
- Timeline replacement, history drops, authority resets, attention, plan and
  missing-turn reconciliation keep reacting to Clear only.
- Turn-cache renewal classification keeps reacting to rollover only.
- A resumed native context counts as holding a user turn.
- The marker is session activity but not turn activity.

Turn-cache resume attribution scopes the previous turn, the opening prompt
and every window query to the same agent's segments, and reads Provider and
account from that agent. It resets after a non-resuming activation and
classifies a resuming switch-back as an agent switch, after renewal and
before hibernation and the other causes. New `_v2` partial indexes
cover it; the predecessor indexes stay. Experiment assignments, MCP call
facts, turn cache facts and cache events record their agent; metrics join
the agent; and each session keeps one assignment per experiment until S2.
MCP binding policies decode an agent-scoped placement. The Web shows the
marker as a boundary.

- Verified-by: test:components/store/src/context_rollover.rs::agent_switched_is_a_context_boundary
- Verified-by: test:components/store/src/context_rollover.rs::no_marker_literal_outside_the_clear_and_boundary_owners
- Verified-by: test:src/core/runtime_reconciliation.rs::agent_switch_after_a_completed_turn_is_not_an_interruption
- Verified-by: test:components/store/src/store/turn_cache_facts/tests.rs::resume_attribution_compares_turns_of_the_same_agent
- Verified-by: test:web/src/canonicalTimeline.test.ts::agent_switch_does_not_drop_earlier_history
- Verified-by: test:src/core/context_rollover.rs::history_boundary_and_renewal_pending_recognize_agent_switched
- Verified-by: test:src/core.rs::resumed_agent_switch_preserves_the_native_context
- Verified-by: test:components/store/src/store/sqlite/startup.rs::restore_index_reads_agent_switched_through_the_v2_index
- Verified-by: test:components/store/src/store/experiments/queries.rs::one_assignment_per_experiment_until_s2_and_metrics_join_the_agent
- Verified-by: test:components/server-runtime/src/server/mcp_bindings.rs::schema_two_placement_is_agent_scoped
- Verified-by: test:web/src/contextBoundaries.test.ts::agent_switched_marker_renders_a_boundary

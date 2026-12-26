---
description: Read before changing Plugin uninstall confirmation, durable intent, compensation or receipt-based resolution.
---

# Plugin uninstall lifecycle

### req-phr0gt: Exact scoped uninstall and bounded retention (CR-10)

Uninstall targets exactly one installed Plugin on one Machine, never all
Machines or an account's Service credentials. Preview records the exact
installation version/digest/contract and revision, the Actor, all affected
session IDs and the subset with active turns. A non-Agent Plugin has no
session impact. The preview expires in ten minutes, is single-use, and
confirmation rechecks the original actor, scope, installation and impact.
Active-turn cancellation requires separate explicit consent; automation or
declared membership must not infer it from a removal decision or drain lease.

Confirmation must expose the Machine, Plugin, affected idle/active counts,
what stops versus drains, retained data and the absolute purge deadline
(`purge_after_ms`, computed as preview time plus three days). Session history
is soft-deleted on completed Agent uninstall; Service auth, source projects
and user worktrees are untouched. A reinstall is not a restore. This applies
to admitted Operator confirmations, not a requirement to reintroduce a
mutation button into the read-only GUI (req-6m3v9d).

Source: `components/server-plugins/src/server/lifecycle.rs`,
`components/server-plugins/src/server/plugin_uninstall.rs`,
`src/local_operator/converge.rs`.

- Verified-by: `test:components/server-plugins/src/server/plugin_uninstall/tests.rs::foreign_or_incomplete_confirmation_does_not_consume_the_owner_preview`
- Verified-by: `test:components/server-runtime/src/server/provider_uninstall_tests.rs::only_an_in_flight_turn_requires_active_uninstall_confirmation`
- Verified-by: `test:web/src/providerManagementOwners.test.ts::uninstall confirmation requires a current unexpired plan and explicit active-session consent`
- Verified-by: `test:components/store/src/store/plugin_operations/tests.rs::sqlite_plugin_uninstall_transaction_contract`

### req-e3kjct: Durable intent is the lifecycle fence (CR-10)

Serialize install, uninstall and affected runtime admissions per
(Machine, Plugin). The Service owns a durable exact intent (including the
original live-worker set) and records Prepared before any worker or Machine
mutation. A preflight must prove that the admitted Machine step can execute;
current Operator and original connection authority are rechecked at every
effect boundary. The admitted coordinator survives observer loss; restart
recovers its unfinished slot as NeedsReconcile without replaying a mutation
or stopping other workers.

The transition from MachineUninstalled to Completed commits the exact
session soft-deletes and operation receipt atomically in the Service Store.
An uncertain commit may not be interpreted as half-success or trigger a
blind inverse. Only committed completion detaches the session rows and marks
the installation slot uninstalled. Reconciliation reads are not writes.

Source: `components/server-plugins/src/server/plugin_uninstall.rs`,
`components/store/src/store/plugin_operations.rs`.

- Verified-by: `test:components/server-plugins/src/server/plugin_uninstall/tests.rs::current_authority_is_required_at_each_durable_effect_boundary`
- Verified-by: `test:components/server-plugins/src/server/plugin_uninstall/tests.rs::observer_drop_does_not_cancel_admitted_execution`
- Verified-by: `test:components/server-plugins/src/server/plugin_uninstall/tests.rs::forced_task_interruption_recovers_the_persisted_remote_window`
- Verified-by: `test:components/store/src/store/plugin_operations/tests.rs::sqlite_reopen_preserves_every_interrupted_phase_without_replaying_it`
- Verified-by: `test:components/store/src/store/plugin_operations/tests.rs::concurrent_slot_claims_accept_one_intent`

### req-d3j41r: Pre-effect interruption has one local resolution (CR-10)

`abort_before_effects` applies only to a NeedsAttention interruption proven
to originate from Prepared (Interrupted/StorageFailure, no recorded cause)
before any worker or Plugin mutation. A fresh
Operator confirmation binds the new actor, action, target, complete original
operation snapshot and bounded process-local permit. Compare and swap the
snapshot and commit the resolution receipt and Aborted state together; keep the
original intent, history and failure evidence. A repeated exact resolution
can observe the same receipt, not execute a new mutation.

The resolution does not touch sessions, workers or Machines, renew forward
authority, or clear later-phase or unrelated-slot fences. Expired,
changed, ambiguous or live-coordinator state refuses.

Source: `components/store/src/plugin_operation/resolution.rs`,
`components/store/src/store/plugin_operations.rs`,
`components/server-plugins/src/server/plugin_uninstall/resolution.rs`.

- Verified-by: `test:components/server-plugins/src/server/plugin_uninstall/resolution/tests.rs::previews_bind_new_actor_action_target_and_are_bounded_one_use`
- Verified-by: `test:components/server-plugins/src/server/plugin_uninstall/resolution/tests.rs::detached_resolution_closes_only_its_slot_and_replay_is_evidence_only`
- Verified-by: `test:components/server-plugins/src/server/plugin_uninstall/resolution/tests.rs::changed_or_expired_resolution_never_clears_a_fence`
- Verified-by: `test:components/store/src/store/plugin_operations/tests/resolution.rs::sqlite_no_effect_resolution_contract`

### req-f6xp3d: Compensation requires a proven precondition (CR-10)

Only a correlated definitive Machine rejection or proof that the local
soft-delete did not commit can admit an otherwise authorized inverse. The
inverse must reverify/reactivate the retained exact signed generation and
restore the original live-worker set on the original connection. Never
compensate an unknown result, lost connection, expired/revoked approval or
a committed delete; never bypass journaled admission with legacy reactivation.
The current durable live executor explicitly refuses reactivation without
a separately verified recovery step. The injected-effects compensation
fixtures demonstrate the state machine, not production inverse support.
A reload enqueue is not restored native readiness. Restore failure or
unverified worker recovery stays NeedsAttention with both primary and
compensation evidence; only proven compensation releases its fence.

Source: `components/server-plugins/src/server/plugin_uninstall.rs`.

- Verified-by: `test:components/server-plugins/src/server/plugin_uninstall/tests.rs::ambiguous_or_unsent_remote_result_never_replays_or_reactivates`
- Verified-by: `test:components/server-plugins/src/server/plugin_uninstall/tests.rs::local_commit_failure_compensates_but_committed_delete_never_does`
- Verified-by: `test:components/server-plugins/src/server/plugin_uninstall/tests.rs::compensation_and_worker_reload_cannot_use_revoked_forward_approval`
- Verified-by: `test:components/server-plugins/src/server/plugin_uninstall/tests.rs::accepted_worker_reload_is_not_a_verified_restoration`

### req-pxxf22: Machine receipts bind the exact uninstall effect (CR-10)

Use the closed protocol-10-or-newer durable uninstall step and query, with
the complete Service intent digest, Machine identity and exact installation.
Read/query can inspect retained evidence without admitting a write.
An identical step returns its durable receipt without executing twice;
changing parameters, generation/revision or owner cannot reuse it.
A partial effect, death between effect and durable result, or missing final
receipt remains unknown. Require the appropriate writer/reader floor,
current authority and installation CAS; a read-only or older peer cannot
claim a new durable step. Unresolved evidence may not be evicted to make room.

The admitted removal clears only its Machine installation and materialized
runtime/auth state; it leaves Service login and retained signed generations
needed by leases/recovery. Refuse live named credential materializations,
unresolved login candidates and malformed account scope before mutation
rather than claim a cleanup the current lifecycle cannot prove.

Source: `components/machine/src/machine_plugins/operations.rs`,
`components/machine/src/machine_plugins/uninstall.rs`,
`components/server-plugins/src/server/plugin_uninstall.rs`.

- Verified-by: `test:components/machine/src/machine_plugins/operations/tests.rs::durable_duplicate_and_reopen_never_repeat_the_effect`
- Verified-by: `test:components/machine/src/machine_plugins/operations/tests.rs::changed_parameters_cannot_reuse_a_receipt_or_change_its_target`
- Verified-by: `test:components/machine/src/machine_plugins/operations/tests.rs::interrupted_effect_reopens_fenced_and_unknown_without_replay`
- Verified-by: `test:components/machine/src/machine_plugins/operations/tests.rs::receipt_flush_failure_never_claims_applied`
- Verified-by: `test:components/machine/src/machine_plugins/operations/tests.rs::same_release_reinstall_rejects_stale_preview_and_retains_exact_receipt`
- Verified-by: `test:components/machine/src/machine_plugins.rs::signed_provider_installs_exact_runtime_and_uninstalls_as_one_unit`

### req-abhkgn: Exact verified removal can settle a zero-session interruption (CR-10)

Explicit offline host maintenance is a separate bounded, journal-owner-locked
operation. It may finish recorded failed cleanup for the matching removal
state only, preserving the original receipt. A present active link may be
rolled forward only when it is the exact pending removal and original
installation, never a reinstalled/different release. It is not permission to
repeat an unknown forward uninstall or erase credentials.

Controller resolution `complete_verified_removal` is limited to a
zero-session Uninstalling interruption (NeedsAttention from that phase,
UnknownMachineOutcome/Interrupted/StorageFailure, no cause, exact installation
revision) and the exact Applied durable Machine receipt plus matching current tombstone, under fresh Operator authorization
and connection/snapshot CAS. Record its own resolution audit atomically.
Current absence alone, same-release ABA, legacy ACK, expiry, or changed
enrollment is not proof; no expired command is replayed.

Source: `components/machine/src/machine_plugins/operations/maintenance.rs`,
`components/server-plugins/src/server/plugin_uninstall/reconcile.rs`,
`components/store/src/plugin_operation/resolution.rs`.

- Verified-by: `test:components/machine/src/machine_plugins/operations/maintenance/tests.rs::explicit_offline_recovery_preserves_failure_and_finishes_both_journals`
- Verified-by: `test:components/machine/src/machine_plugins/operations/maintenance/tests.rs::offline_completion_rolls_a_present_active_link_forward`
- Verified-by: `test:components/machine/src/machine_plugins/operations/maintenance/tests.rs::offline_completion_refuses_a_different_active_generation`
- Verified-by: `test:components/store/src/plugin_operation/resolution.rs::complete_removal_requires_exact_applied_tombstone_and_no_sessions`
- Verified-by: `test:components/machine/src/machine_plugins/operations/tests/recovery.rs::recovery_reads_exact_tombstone_after_reader_reopen_and_rejects_same_release_aba`

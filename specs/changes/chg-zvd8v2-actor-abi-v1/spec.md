# Actor ABI v1 and durable Home transitions

## Context

Matrix Next-Gen v5.3, Phase 0.5. A SessionHome must acknowledge work
durably, survive process loss and upgrade Packs without dropping turns.
External services can observe an effect even if the Home loses its receipt.
Recovery must preserve that uncertainty and the original execution boundary.

## Options & Trade-offs

- A single writer serializes reservations and state in one database per
  Home. Accept local write contention to avoid per-session shards, global
  Raft and cross-Home budget escrow. Measure contention under backup load.
- Immutable local blobs avoid large payloads in SQLite. Publication can
  leave orphans. A grace period and staging pins let collection run safely.
- Blue/Green processes cost temporary memory but preserve an intact route
  while a candidate warms. Exclude an experimental worker loader and a
  second deployment backend.

## Decision & Invariants

Rust Core owns transition admission, effect fences and resource lifetime.
Actor Packs express behavior. Capability Providers perform authorized
effects. No Pack can commit around the writer, substitute a new operation
for an uncertain one or widen a host floor. Each Home remains independently
writable for its own sessions. See chg-24jrxg for identity and reachability.

## Migration / Compatibility

1. Prepare SQLite separately with `sqlx 0.9.1`, `rusqlite 0.42+` and
   `libsqlite3-sys 0.40` for the v5.3 WAL-reset and `RUSTSEC-2026-0459`
   upgrade. Preserve applied migration bytes and use a data-preserving
   fixture. Check Workshop writer admission and include `evals.sqlite` in backup.
2. Phase 1a installs the activator before removing ambient root access.
   Split UIDs and cgroups and enforce generic passthrough equivalence from
   the first release. Require zero Domain A drift.
3. Phase 1b gives Workshop and Attic independent writers and CAS roots.
   Validate restored data, journal and floors before opening each Home.
   Never let old and new writers serve the same dataset concurrently.
4. Phase 2 enables the ABI, SDK and Blue/Green after the six tests below.
   Keep old readers usable through trial. If a trial fails, revert routing
   and reconcile recorded intents with their original identities.
5. Phase 3 moves P1–P4 Provider Packs to per-group quota holds. The
   Controller enforces the same holds itself since 2026-12-22 (req-a8k4mg). P5–P8
   cover streaming, Swarms, Evals/Vela/Zion and MutableDoc/Blitz MCP.
   The widget delta preserves the executable-content prohibition.

## Delta

### ADDED req-ab5301: Six Rust primitives and two extension axes

| Primitive | Responsibility |
| --- | --- |
| `Actor` | Own state and propose a transition for one input |
| `Log` | Record the ordered durable history of committed transitions |
| `Message` | Carry addressed input between actors |
| `Wake` | Schedule durable future input |
| `Effect` | Bind an external intent to attempts and a recoverable outcome |
| `Object` | Reference immutable bytes by digest |

Extend only through Actor Packs and Capability Providers. Expose typed
contracts through `@matrix/sdk`. Skills over MCP use progressive discovery
via `matrix_status`, scoped `matrix_read`, explicit `matrix_execute` and
`matrix_receipt` recovery under req-g10001 through req-g10003. Preserve
legacy aliases. P1–P8 add zero primitives or resident tools.

- Verified-by: `test:src/agent_mcp/discovery.rs::resident_tools_and_compatibility_aliases_pass_static_audit_and_budget`
- Verified-by: `test:components/server-agent-api/src/server/agent_api/control_tests.rs::discovery_and_receipts_do_not_dump_the_whole_catalog_or_result`
- Verified-by: `test:contracts/actor-sdk-v1/actor-sdk-v1.test.ts::K1 detaches proposals and records a single log entry per revision`
- Verified-by: `test:contracts/actor-sdk-v1/actor-sdk-v1.test.ts::clock fires due wakes once in stable deadline order`
- Verified-by: `test:components/server-runtime/src/rich_packs/tests/runtime.rs::runtime_adopts_committed_grant_and_accepts_sdk_swarm_proposals`
- Verified-by: `test:components/server-runtime/src/rich_packs/tests.rs::evidence_is_bounded_discovered_and_pinned_before_k1`

### ADDED req-ab5302: K1 commits one atomic Actor transition

One Rust `HomeWriter` per SessionHome runs one `BEGIN IMMEDIATE`
transaction in `home.sqlite3`. Check current actor epoch, authority and
operation identity before mutation. Commit all of the following together.

- Actor state and Log append.
- `seen_ops(owner_scope, op_id, request_digest)` and receipt identity
  under req-g10003. Key uniqueness is on scope and ID. Compare the
  digest as data. A duplicate cannot reserve or enqueue twice.
- Outgoing messages, wakes and `EffectIntent` rows.
- Hard reservations against the static per-host daily cap and CAS
  reference counts for already published Objects.

Refuse stale epochs, conflicting requests and insufficient budget without
partial writes. Expose work and acknowledge only after commit. A competing
transition cannot spend the last allocation twice. External dispatch
happens outside K1. An uncertain effect retains its reservation until
reconciled.

- Verified-by: `test:components/store/src/actor_ledger/tests.rs::concurrent_actors_cannot_overspend_or_leak_partial_rows`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests.rs::intent_dispatch_and_receipt_survive_process_loss`
- Verified-by: `test:components/store/src/actor_ledger/tests.rs::racing_requests_share_one_scoped_receipt`
- Verified-by: `test:components/store/src/actor_ledger/tests.rs::stale_epoch_revision_and_late_completion_cannot_mutate_anything`
- Verified-by: `test:components/server-runtime/src/home_admission/tests.rs::budget_failure_rolls_back_the_whole_transition_even_with_a_new_day_label`
- Verified-by: `test:components/server-runtime/src/rich_packs/tests.rs::swarm_messages_pins_and_holds_commit_atomically`
- Verified-by: `test:contracts/actor-sdk-v1/actor-sdk-v1.test.ts::failed multi-effect admission leaves no mutation or seen operation`

### ADDED req-ab5303: K2 fences durable effects independently of outcomes

Track `ExecutionState` × `EffectOutcome` independently. Stopping an
executor proves nothing about external success. Keep `effect_id` stable
across attempts and durably increase `attempt_generation` for each new
attempt. Commit `MayHaveSent` before dispatch. Accept completion only
for the current epoch and generation. Fence delayed workers and duplicate
receipts from settlement or further state changes.

| Recovery evidence | Required action |
| --- | --- |
| Committed intent, provably never dispatched | Resume under the existing effect identity |
| Class 1 or 2 with a possible send | Reconcile via the Provider's idempotency or authoritative result contract before any safe continuation |
| Class 3 with a possible send and no conclusive receipt | Stop execution as `AbandonedUnknown`, preserve the unknown outcome and never auto-retry |
| Old backup with unverifiable Class 3 history, even if it shows only intent | Enter `Unknown` and prohibit automatic replay |
| Durable terminal receipt | Return the recorded outcome after authorization, without dispatch |

- Verified-by: `test:components/server-runtime/src/actor_runtime/tests.rs::intent_dispatch_and_receipt_survive_process_loss`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests.rs::stale_epoch_and_delayed_attempts_cannot_change_state_or_budget`
- Verified-by: `test:components/store/src/actor_ledger/tests.rs::possible_send_requires_reconciliation_before_continuation`
- Verified-by: `test:components/store/src/actor_ledger/tests/regressions.rs::abandoned_class_three_needs_conclusive_evidence_and_never_restarts`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests.rs::restore_pre_delete_snapshot_never_resurrects_or_proves_non_dispatch`
- Verified-by: `test:contracts/actor-sdk-v1/actor-sdk-v1.test.ts::reconciliation keeps the send flag and fences delayed attempts and receipts`

### ADDED req-ab5304: K3 binds resources to scoped lifetimes

Represent each acquired resource as
`ResourceBinding(ref, scope, owner, generation, expiresAt)`. Validate
scope, owner, live generation and expiry on use and renewal. On expiry or
scope end fence access and release only the matching generation. Late
cleanup must leave any replacement intact. Apply this to tabs, GPUs,
realtime streams, worktrees, remote threads, batch jobs, blobs and MCP
connections. Keep realtime stream data off SQLite.

- Verified-by: `test:components/store/src/actor_ledger/tests.rs::binding_expiry_rebind_and_late_cleanup_are_generation_scoped`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests.rs::resource_changes_follow_k1_and_fence_late_cleanup`
- Verified-by: `test:components/server-runtime/src/rich_packs/tests.rs::stream_bytes_never_reach_sqlite_and_finalize_seals`
- Verified-by: `test:components/server-runtime/src/rich_packs/tests.rs::expired_foreign_revoked_and_superseded_streams_are_fenced`
- Verified-by: `test:contracts/actor-sdk-v1/actor-sdk-v1.test.ts::K3 resource generations fence stale cleanup across scope changes and release`

### ADDED req-ab5305: Home storage publishes durable bytes before references

Verify `sqlite_version() >= 3.54.1`, `journal_mode=WAL`,
`synchronous=FULL` and `foreign_keys=ON` at startup on the relevant
connections. Refuse write admission on mismatch. Use a read-only pool
alongside the single writer of req-ab5312. The `PASSIVE` checkpoint
controller exempts backup connections from reader cancellation. A backup
pins the WAL while it runs. The WAL may grow to 256 MiB meanwhile. At that
cap background writes pause instead of cancelling `VACUUM INTO`.

Keep Plain Local CAS under a UID-isolated `0700` root. For each new blob
use `write temp → digest → fsync(file) → atomic publish → fsync(dir) →
SQLite TX → ACK`. Protect staging through committed reference handoff.
Mutually exclude GC and staging pin acquisition for the same digest.
Recheck pins and references before unlink. Require seven days of grace
for unreferenced bytes, including abandoned publications.

`evals.sqlite` is a purely asynchronous projection. It can lag or be
rebuilt and never participates in admission. Back up sequentially using
`evals.sqlite → home.sqlite3 → CAS → manifest`. Preserve
snapshot references from collection through copy. Publish a manifest
only for a complete set and validate it and referenced bytes on restore.

A checkpoint starts whenever 16 MiB have gathered in the WAL. It copies them
beside the writer, which then copies only what came since. The Controller
also checkpoints the ledger and collects unreferenced Objects every five
minutes.

A backup marks its copy of the ledger as a snapshot. It leaves out the
revocation floors, the epoch record and the Pack deployment store, which stay
on the host. The epoch record holds the highest epoch the Home has issued and
is written before that epoch is used. At startup a marked ledger, or one older
than the record, is recovered as a restore past the recorded epoch. Refuse to
start a restored ledger without the record, and a recorded Home without its
ledger.

No production caller deletes a Home actor yet, so startup supplies no deletion
journal to a restore. The first one that does must supply it here as well.

Preserve reversible Controller Trash, permanent deletion that stops
execution then soft-deletes, and hard purge. Before reopening a restored
Home, replay the current Machine terminal deletion journal over the
snapshot (req-6d2x7h through req-6d2x7k). Fence missing required or
invalid evidence. A snapshot cannot revive deleted work, rewind device
revocation floors or prove a Class 3 effect unsent.

The daily Workshop backup includes the ledger and its referenced Objects, on and
off the host. Close these gaps before the transcript moves into the ledger:

- **Size.** Every backup copies all Objects again, within fixed limits (90 s
  for the snapshot, 60 s for the archive), and keeps 14 days. Copy only new
  Objects and derive the limits from the size.
- **Disk.** The same unit copies the main Store (3 GB) and `evals.sqlite` at full
  speed on the ledger's disk. Pace those copies as well.
- **Checkpoints.** The online copy holds a read on the ledger, which delays
  checkpoints while it runs. The Controller does not see that copy, so the WAL
  cap does not apply to it. Measure the WAL under transcript load.
- **Order.** The host copies the main Store, `evals.sqlite`, then the ledger;
  the order above omits the main Store. Settle one order that covers it. A
  session can also change its owner between two copies. Prevent that during a
  backup, or detect it on restore.
- **Failure.** A failed ledger snapshot still publishes a set, with
  `"home": null`. Once the ledger is in use, such a set must not count as
  complete.
- **Restore.** Only unit tests and the archive check cover a restore. Restore a
  full set of the real size into an empty Home, start the Controller on it, and
  compare counts and digests. The epoch record and the revocation floors are not
  in the set, so this must also show how a lost host is rebuilt.
- **Use mark.** A snapshot from before the ledger was put in use restores an
  unmarked ledger (req-4p2k7j). Define what a restore does then.

- Verified-by: `test:components/store/src/actor_ledger/tests.rs::admission_verifies_each_connection_setting_and_single_writer`
- Verified-by: `test:components/store/src/actor_ledger/tests.rs::passive_checkpoint_exempts_vacuum_and_drains_after_backup`
- Verified-by: `test:components/store/src/actor_ledger/tests.rs::cas_crash_ordering_and_grace`
- Verified-by: `test:components/store/src/actor_ledger/tests.rs::gc_excludes_staging_and_backup_through_handoff`
- Verified-by: `test:components/store/src/actor_ledger/tests.rs::missing_publication_fences_commit_and_incomplete_restore`
- Verified-by: `test:components/store/src/actor_ledger/tests.rs::restore_replays_terminal_journal_revocation_and_unverifiable_intents`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests.rs::cas_digest_before_database_and_pins_across_collection`
- Verified-by: `test:components/server-runtime/src/server/home_admission_http/startup_tests.rs::maintenance_checkpoints_the_serving_ledger_until_shutdown`
- Verified-by: `test:components/server-runtime/src/server/home_admission_http/startup_tests.rs::a_restored_ledger_is_recovered_past_every_epoch_the_home_issued`
- Verified-by: `test:components/store/src/actor_ledger/tests/regressions.rs::origin_recovers_a_rollback_journal_left_by_a_crash`
- Verified-by: manual:Start an isolated Home with SQLite older than 3.54.1 and verify that startup refuses write admission.
- Verified-by: manual:Hold a live-density Home backup across the WAL cap. Restore the snapshot with the current Machine journal and verify readable references and no resurrection.

### ADDED req-ab5306: Blue/Green is the only Pack deployment path

Pre-warm a separate `workerd` candidate. Require effective
`--multithreaded` operation without fallback and non-zero `memoryMb`.
Freeze Skills and MCP definitions as CAS blobs for each generation.
Check the exact candidate under req-ca5302 before an O(1) `ArcSwap`
routing switch. Leave the current process serving on preflight failure.
Route new work to the selected generation and drain the old process to
its deadline. Recover unfinished work through K1 and K2. Retain referenced
blobs while work depends on them. Config updates use validation, atomic
rename, reload and last-known-good fallback.

- Verified-by: `test:components/codeact-runtime/src/bluegreen_pool/tests.rs::rejects_invalid_memory_digests_and_unsafe_args`
- Verified-by: `test:components/codeact-runtime/src/bluegreen_pool/tests.rs::invalid_or_unsupported_launch_never_spawns`
- Verified-by: `test:components/codeact-runtime/src/bluegreen_pool/tests.rs::routes_during_preflight_and_drains_only_after_last_old_turn`
- Verified-by: `test:components/codeact-runtime/src/bluegreen_pool/tests.rs::failed_candidates_are_reaped_without_changing_active_or_fallback`
- Verified-by: `test:components/codeact-runtime/src/bluegreen_pool/tests.rs::forced_drain_fences_the_old_launch_even_after_rollback`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests.rs::blue_green_drains_active_turns_and_consumes_lkg_once`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/regressions.rs::forced_drain_reexecutes_once_on_the_new_launch_for_swap_and_rollback`
- Verified-by: manual:Run workerd under the target cgroup and verify effective threading and memory limits. Switch under sustained traffic, force drain timeout and verify zero dropped turns and stable Skill and MCP bytes.

### ADDED req-ab5307: Host activation distinguishes upgrades from recovery

Install one root-owned activator binary before removing `NOPASSWD sudo`
and other ambient root-equivalent paths from the account that runs agents.
Which account that is stays with owner decision D1 in
`docs/host-isolation-design.md`. The activator spawns its own unit and
accepts no caller executable or script. Apply the same two predicates across all
entry points. Forward deployment requires writer continuity for installed
writers. Rollback, recovery and boot require a reader compatible with the
persisted dataset floor. Advance the release reader floor only after
trial acceptance. Preserve the immutable portable bootstrap floor under
req-6d2x7n.

Forward host changes are recorded and need no approval under req-ca5302.
Rollback to the last accepted release requires no new approval. A compatible reader-only
recovery can start but cannot acknowledge new durable deletions. Preserve
the installed writer requirement for the next forward release.

- Verified-by: `test:components/server-auth/src/deploy_approval/tests.rs::failed_trial_preserves_only_last_accepted_digest`
- Verified-by: `test:components/server-auth/src/deploy_approval/tests.rs::approved_components_can_recover_offline_without_cross_component_authority`
- Verified-by: `test:src/session_deletion_admission/reader_floor.rs::first_floor_is_retained_and_absent_reads_create_nothing`
- Verified-by: manual:Try the same reader-only artifact as a forward downgrade and as compatible recovery. Require refusal then successful read-only startup. Reject a below-floor reader and verify a failed trial leaves the floor unchanged.

### ADDED req-ab5308: Execution and custody are provider-independent

`ExecutionClass = NativePassthrough` launches an unmodified upstream
binary within its declared UID, state root, unit, AppArmor, argv, env
and egress boundary. `CustodyMode = NativeOwned` leaves credentials and
refresh cadence exclusively with the runtime. Core never copies, shares
or independently polls tokens.

Enforce static `placement.toml` and root-owned `machine-floor.toml` rules
for `pin_runtime_host`, `allow_fallback_hosts`, `deny_vendors`,
`allow_duplicate_login` and directional peer RPC allowlists. Apply the
Studio runtime-only boundary of req-4p2k7a on every leg. Rust Core contains
zero provider-specific branches.

The generic pre-release `passthrough_equivalence_check` compares executable
digest, UID, state root, unit properties, AppArmor, argv, environment,
observed egress, initial instructions and MCP tool schema against the
accepted launch. Any difference blocks rollout. Bind policy through
configuration beginning in Phase 1a.

- Verified-by: `test:components/machine/src/passthrough_policy/tests.rs::exact_launch_passes_and_each_single_field_change_fails`
- Verified-by: `test:components/machine/src/peer_runtime/tests.rs::placement_can_only_narrow_directional_floor`
- Verified-by: `test:components/machine/src/peer_runtime/tests.rs::matching_files_cannot_relax_runtime_ceiling_or_duplicate_peers`
- Verified-by: `test:components/machine/src/passthrough_policy/tests.rs::runtime_rpc_ceiling_cannot_be_relaxed_by_configuration`
- Verified-by: `test:components/machine/src/passthrough_policy/tests.rs::peer_rules_require_matching_direction_and_kind`
- Verified-by: manual:Compare the running host with its accepted launch, including observed egress, and verify that no NativeOwned credentials transfer.

### ADDED req-ab5309: Committed work reaches its actor at least once

A Home runs several Pack components side by side. Each has its own accepted
release, slot, memory limit and restart recovery. A turn names its component.
One that names none, and an actor with no recorded component, belong to the
first configured component. An actor never moves to another component.

A committed message, a due wake and an effect report each become one queue
entry in the transaction that commits them. The Controller delivers an entry
as an ordinary turn of the actor's component. The turn's transaction removes
the entry, so a crash leaves it either taken or still queued.

- The operation ID is `matrix.{message|wake|effect}.{epoch}.{entry}`. It is
  stable across retries. Outside callers cannot use operation IDs or input
  types that start with `matrix.`.
- An actor takes one entry at a time, in the order they fall due. A failing
  entry does not hold back later ones, so Packs cannot rely on order. A batch
  covers at most 16 actors.
- A failed turn is retried after 1 s, doubling to 5 min. The tenth failure
  parks the entry. The operator lists parked
  entries and retries or discards them. A missing Pack, a spent budget or a
  backup in progress is retried without counting as a failure.
- A message to a deleted actor does not abort the sender's commit. The
  sender gets a `matrix.undelivered` input with the recipient and the original
  payload, also for a message that was still queued. Other entries of a
  deleted actor are dropped. Entries queued before a restore are
  delivered under the new Home epoch with their original operation ID.

The Controller dispatches only effect kinds it registered for that component,
at most 8 at once and for at most 5 min each. K2 decides what follows an
uncertain send. Class 1 repeats, Class 2 asks its handler what happened, and
Class 3 stops. The actor receives one report per effect, with `unknown` for a
stopped one. An effect of an unregistered kind stays committed and unsent.

A Pack picks its effect's class, so the host marks the kinds that can prompt
an agent. A handler counts as one unless it says otherwise. The Controller
MUST refuse such an effect unsent unless it is Class 3, so an uncertain prompt
is never repeated. Prompts from actors go out one at a time and at least 30 s
apart, starting 30 s after startup, so a restart cannot release a burst. The
handler still sends through the normal dispatch path and its account gates. It
can also report that a prompt cannot go out yet, for example because the worker
is busy. The effect then waits unsent and other prompts pass it.

The ledger schema only grows, and its version stays at the one the previous
release accepts. After a rollback that release opens the ledger, and what it
commits is queued for the next release. That release does not know
`matrix.undelivered`. An answer still queued at a rollback reaches the Pack as
a `matrix.message` from the actor itself, with the answer as its payload.

Source: `components/server-runtime/src/actor_runtime/driver.rs`,
`components/server-runtime/src/actor_runtime/scheduler.rs`,
`components/store/src/actor_ledger/delivery.rs`.

- Verified-by: `test:components/server-runtime/src/server/home_admission_http/pack_deploy_tests.rs::components_deploy_restore_and_deliver_independently`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/driver.rs::messages_and_wakes_arrive_once_across_a_restart`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/driver.rs::a_failing_message_backs_off_parks_and_blocks_nobody`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/driver.rs::uncertain_effects_follow_their_class`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/driver.rs::an_unverifiable_send_is_never_repeated_after_a_restart`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/driver.rs::prompts_go_out_one_by_one_and_are_never_repeated`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/driver.rs::a_pack_cannot_declare_a_prompt_repeatable`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/driver.rs::a_panic_elsewhere_does_not_let_a_second_prompt_overlap`
- Verified-by: `test:components/store/src/actor_ledger/tests/delivery.rs::a_turn_takes_its_delivery_in_the_same_transaction`
- Verified-by: `test:components/store/src/actor_ledger/tests/delivery.rs::deliveries_wait_park_and_resolve`
- Verified-by: `test:components/store/src/actor_ledger/tests/delivery.rs::an_actor_keeps_its_component_and_only_handled_effects_are_due`
- Verified-by: `test:components/store/src/actor_ledger/tests/delivery.rs::the_previous_release_opens_and_extends_the_ledger`

### ADDED req-ev1a10: The Claude boundary is frozen in the gate

Matrix runs the unmodified official Claude Code client. What starts it, what
it is told, where its credentials live, how it reaches the network and what
can make it send a request change only on purpose.

`just claude-boundary-check` compares the sources of this boundary with
`tools/claude-boundary-baseline.json` and fails on any difference:

- worker launch: command, arguments, environment and unit properties
- the `claude-code` Plugin with its adapter, relay and usage collector
- startup instructions and the Matrix MCP tool schema
- credential custody and egress policy
- the pinned worker source and `worker-generation.txt`
- every place in the Controller that can send a prompt, start the usage
  collector or spend a reset, and the pace of that collector

An intended change updates one group with a reason, and the reviewer of the
change accepts it. The baseline records what exists, not what is right. The
usage collector, with its own requests and headers, is existing behavior kept
by owner decision of 2026-12-22.

The check reads source. It does not see the installed state of a host, runtime
values or the worker's own code, which the pinned source holds still.

Source: `tools/check-claude-boundary.ts`.

- Verified-by: `check:claude-boundary-check`
- Verified-by: `test:components/machine/src/machine_broker/worker_launch/claude_baseline_tests.rs::claude_launch_matches_the_recorded_baseline`
- Verified-by: `test:components/machine/src/machine_broker/worker_launch/claude_baseline_tests.rs::claude_launch_under_a_machine_floor_matches_the_recorded_baseline`

### ADDED req-ev1a11: A runtime migration sends Claude nothing more

Moving sessions from the Hub to actors must not raise the risk to a Claude
account. A start, a move, a rollback or a reconnect sends no prompt by itself.
A prompt that may have been sent is never sent again. A restart, or many
sessions moving at once, sends no more prompts and runs no more turns at the
same time than before. Usage collection and resets happen no more often.

The cases in `claude_safety_tests` know only a Controller, its durable state and
a fake Machine. The Hub runs them today; a Session actor runs the same cases
before it may own a Claude session.

Rollout rules:

1. No migration stage deploys to Studio. Machine host, worker, Claude Plugin and
   the desired component and Plugin set for Studio stay as they are. A published
   component can reach a connected Machine by itself, so compare that set
   before and after every Controller release.
2. A Controller release of the migration carries no change of
   `tools/claude-boundary-baseline.json`. Such a change is released alone.
3. Claude sessions move last, after every other provider has moved and has run
   for seven days. Move one idle session first, then wait one day. Then move
   idle sessions one at a time. A busy session, or one with an uncertain prompt,
   does not move.
4. Watch these on Workshop before the first move, one hour after each step and once
   a day, from the Store opened read-only (`mode=ro`) and the Controller logs.
   Never ask Studio or Claude for them.
   - `prompt_dispatches` of `claude-code` sessions: prompts per minute, hour and
     day, `origin`, and more than one dispatch of the same text
   - `runtime_incidents` of `claude-code` sessions by `classification`
   - `providers.anthropic` in `usage-rate-limits.json`: collector starts in the
     last hour, at most 13
   - `matrix logs --directory /var/lib/matrix/logs analyze`
5. Stop, return the moved sessions to the Hub and tell the owner on any of:
   - one new `provider_refusal`, authentication failure or account limit that
     the week before does not explain
   - one prompt sent twice, or a prompt with an origin that is new for Claude
   - more automatic prompts in an hour, or more collector starts, than the
     highest hour of the seven days before
   - `runtime_failure`, `transport_failure` or `protocol_failure` in a day above
     the highest day of the seven days before
   A return sends nothing. Do not retry the step on the same day.

- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::an_uncertain_send_is_never_repeated`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::a_restart_or_a_mass_move_sends_no_more_than_before`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::restarting_and_reconnecting_send_nothing_by_themselves`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::an_overdue_wakeup_fires_once`
- Verified-by: `test:components/server-accounts/src/server/routes/tests/usage_restart.rs::restarts_and_refreshes_do_not_collect_claude_usage_more_often`
- Verified-by: `test:components/server-accounts/src/server/routes/tests/usage_restart.rs::a_collection_cut_off_by_a_restart_is_not_repeated_early`
- Verified-by: `test:components/server-accounts/src/server/routes/tests/usage_restart.rs::a_scheduled_claude_reset_is_sent_once_across_restarts`
- Verified-by: manual:Before and after each migration release compare the desired Studio set and the values of rule 4 with the week before.

### ADDED req-ab5310: History is pruned, receipts and work are not

A receipt is one small `log` row. It stays while an operation, effect, queue
entry, Object reference or history row needs it, and none of these needs the
history. History holds each transition's input and events, and the whole state
once every 64 revisions. The Controller keeps what follows the snapshot before
the last one and prunes the rest every five minutes, in small transactions.

- An Object reference ends when its transition is pruned, has no work left and
  neither the actor's state nor a kept snapshot contains the digest. A Pack
  must therefore keep the digest itself in its state, and an actor that takes
  over a digest from a message must reference the Object in its own turn.
- `refcount` always equals the number of references. The seven days of grace
  start when the last one ends, or at publication if that is later. Until they
  are over the Object stays counted, so the previous release keeps it too. Pins
  and backups protect bytes as in req-ab5305.
- A settled effect keeps its identity for good. Its payload goes once its
  operation can no longer be repeated.
- A deleted actor keeps no history. It is fenced in the commit that deletes
  it. Its queue entries and unsent effects are cleared in the same small steps,
  and nothing of it runs meanwhile.
- Pruning runs as background work of req-ab5312. User commands pass it, and it
  stops for the next pass while a backup keeps the WAL at its cap.

The schema only grows, so the previous release opens the ledger, reads its
receipts and work, and keeps committing. States it writes to `log` move to the
history when this release returns.

Source: `components/store/src/actor_ledger/history.rs`.

- Verified-by: `test:components/store/src/actor_ledger/tests/history.rs::pruning_keeps_two_snapshots_receipts_and_outstanding_work`
- Verified-by: `test:components/store/src/actor_ledger/tests/history.rs::replaced_objects_are_collected_after_grace_and_kept_ones_are_not`
- Verified-by: `test:components/store/src/actor_ledger/tests/history.rs::an_object_in_undelivered_work_survives_pruning`
- Verified-by: `test:components/store/src/actor_ledger/tests/history.rs::an_earlier_release_keeps_a_released_object_for_its_grace`
- Verified-by: `test:components/store/src/actor_ledger/tests/history.rs::expired_releases_go_in_bounded_steps`
- Verified-by: `test:components/store/src/actor_ledger/tests/history.rs::a_deleted_actor_is_fenced_at_once_and_cleared_in_steps`
- Verified-by: `test:components/store/src/actor_ledger/tests/writer.rs::pruning_lets_a_command_pass_and_stops_for_a_backup`
- Verified-by: `test:components/store/src/actor_ledger/tests/history.rs::a_deleted_actor_leaves_no_history`
- Verified-by: `test:components/store/src/actor_ledger/tests/history.rs::a_message_to_a_deleted_actor_answers_the_sender`
- Verified-by: `test:components/store/src/actor_ledger/tests/delivery.rs::the_previous_release_opens_and_extends_the_ledger`

### ADDED req-ab5311: Core rows commit with the message they cause

Rust Core can keep its own tables in the ledger, named `core_<domain>_*`. A
domain declares them as an ordered list of additive steps. Core rows, messages
to actors and Object references of one write commit together or not at all, and
can also join an actor's transition. A recipient sees an ordinary
`matrix.message` from `matrix.core`. Actor names that start with `matrix.` are
reserved, at admission and in the ledger, so no Pack can run or send as that
sender. Each scope and component has a Core sender of its own. A
message to a deleted actor is not queued, Core is told, and the rows still
commit.

Source: `components/store/src/actor_ledger/core_rows.rs`.

- Verified-by: `test:components/store/src/actor_ledger/tests/core_rows.rs::core_rows_commit_with_their_message_or_not_at_all`
- Verified-by: `test:components/store/src/actor_ledger/tests/core_rows.rs::a_transition_and_core_rows_share_one_commit`
- Verified-by: `test:components/store/src/actor_ledger/tests/core_rows.rs::core_messages_respect_scope_deletion_and_reserved_senders`
- Verified-by: `test:components/store/src/actor_ledger/tests/core_rows.rs::each_scope_and_component_has_a_core_sender_of_its_own`
- Verified-by: `test:components/store/src/actor_ledger/tests/core_rows.rs::a_panic_leaves_no_transaction_open`
- Verified-by: `test:components/store/src/actor_ledger/tests/core_rows.rs::core_rows_hold_and_release_objects`

### ADDED req-ab5312: One thread writes the ledger and shares its commits

One thread per Home owns the writing connection. Turns, effect updates and
Core rows reach it as jobs. Jobs that wait together share one commit and one
fsync. Each is a savepoint, so a refused job leaves nothing behind and does
not affect its neighbours. No caller hears of success before the commit is
durable. If the shared commit fails, every caller in it is told so.

- User commands and the host's own bookkeeping commit at once, ahead of
  background work. Background work waits at most 5 ms for company, and one
  commit takes at most 128 background jobs or 1 MiB of them.
- At most 256 commands, and 1024 background jobs or 16 MiB, wait. Beyond that
  a job is refused with `LedgerBusy` before anything is written. Bookkeeping,
  such as the outcome of an effect or a revocation, is never refused.
- A stream is output that already exists, such as a transcript. It waits, shares
  commits and is bounded like background work, but a backup that keeps the WAL
  at its cap does not stop it. Otherwise the worker would have to keep its
  output for the rest of the backup. The WAL can grow past the cap by what the
  streams write until the copy ends.
- Pack calls, Object staging and reads of a snapshot happen outside the
  writer. A job that was accepted is written even if its caller has gone or
  the Home is closing.

Turns of one actor run one at a time, so they queue instead of failing on a
stale revision. A user's turn goes ahead of waiting background turns of the
same actor. Different actors do not wait for each other. K1 and K3 changes of
a turn share its commit, so there is no state between them to recover.

**How a transcript commit runs here.** `HomeWriter::commit` of the transcript
keeps refusing an open commit: it reports success when it returns, and a shared
commit can still roll back then. The host does its two parts instead:

1. It stages the large rows on a blocking thread with `sqlite::stage` and
   `Ledger::cas`. Each staged Object holds a lock that the collector respects,
   until the commit refers to it.
2. It calls `Ledger::core::<TranscriptTables, _>` with
   `WriteClass::Stream { bytes }` and runs `sqlite::apply` in it. `Ok` means
   durable: call `settled`, then acknowledge.
3. Every error, `LedgerBusy` included, goes to `failed`. The outcome can be
   unknown, so the retry repeats the same content and stages it again.

One commit is in flight at a time, so a transcript never fills the queue by
itself. One job of any size is accepted, and a command waits for the job before
it. The transcript writer therefore has to bound what one commit holds, to about
1 MiB, when it catches up after a stall.

A Home MUST carry 20 user turns per second beside 300 appends per second of
Core rows while a backup runs. A turn commits within 10 ms at the median and
50 ms at the 99th percentile, an append within 25 ms at the 99th percentile.

**The median meets the budget. The 99th percentile follows the sync latency of
the disk: fast0 misses it under build load, the root disk met it in one short
run.** The runs in this table are of 2026-12-22 on Workshop, on fast0 (XFS), with an unoptimised build, a 512 MiB ledger and backups back to back in
the second minute. All values are milliseconds, p50 / p99.

| Run | Load average | Turn, no backup | Turn, backups | Append, no backup | Append, backups |
| --- | --- | --- | --- | --- | --- |
| Backups at full speed | 19–26 | not run | 41 / 183 | not run | 39 / 189 |
| Backups at 128 MiB/s | 16–25 | 4.7 / 131 | 4.3 / 124 | 5.9 / 133 | 6.2 / 124 |
| The same, traced | 14–38 | 5.9 / 159 | 3.9 / 49.2 | 6.7 / 158 | 5.8 / 48.9 |

The disk causes the slow commits. In the traced run an unrelated process
overwrote 8 KiB and synced it every 10 ms on the same disk. Of 171 commits
over 20 ms in the first minute, 148 overlapped a sync of that process that took
over 10 ms. Of 7581 commits under 5 ms, none did. Other work wrote most of the
365 MiB/s. In 11.5 s without a stall, at load 30–35, commands took 0.6 / 2.8 and
appends 3.5 / 7.1 in the writer.

The live ledger is on the root disk (ext4), not on fast0. Two probes of five
minutes compared both disks at the same time, with an 8 KiB overwrite and a
sync every 10 ms:

| Disk and call | Load average | p50 | p99 | p99.9 | Maximum | Over 50 ms |
| --- | --- | --- | --- | --- | --- | --- |
| Root, `fdatasync` | 10–26 | 0.07 | 0.41 | 12.3 | 28 | 0 |
| fast0, `fdatasync` | 10–26 | 0.07 | 27.6 | 33.6 | 48 | 0 |
| Root, `fsync` | 7–18 | 0.15 | 0.79 | 19.4 | 44 | 0 |
| Root, `fdatasync` | 7–18 | 0.06 | 0.28 | 9.5 | 26 | 0 |
| fast0, `fsync` | 7–18 | 0.22 | 9.7 | 74.6 | 264 | 106 of 27623 |
| fast0, `fdatasync` | 7–18 | 0.07 | 18.0 | 28.5 | 36 | 0 |

One short run of the load on the root disk met the budget: load 9–12, a 64 MiB
ledger, 20 s for each half and three backups. A turn took 4.8 / 9.8 without
backups and 4.3 / 14.9 with them, an append 4.7 / 7.7 and 4.5 / 9.5. The same
run on fast0 a minute earlier took 3.9 / 192 for a turn and 5.8 / 193 for an
append with backups. The root disk has not carried a 512 MiB ledger or a longer
load.

The bundled SQLite calls `fsync`. Do not tune the writer any further against the
host's disk, and do not move the ledger to fast0.

Stage 6 measures the commit time on the live ledger while sessions move. If the
99th percentile of a turn stays above 50 ms for a day:

1. Move no further session. Sessions that have moved stay, because a slow
   commit delays an answer but loses nothing and repeats nothing.
2. Run a sync probe beside the ledger, with a file of its own on the same disk.
   If it is fast while commits are slow, the fault is ours: fix it before the
   next move.
3. If the disk is slow, find what writes to it and slow that down or move it
   away, backups and builds first.
4. If that is not enough, ask the owner of Workshop for a disk share for Matrix.
   `matrix.service` has `IOWeight=2000`, but no I/O controller uses it today.
   Building SQLite with `fdatasync` also shortens each sync. It rebuilds the
   worker and Machine too, so it is a release of its own.

Source: `components/store/src/actor_ledger/writer.rs`,
`components/server-runtime/src/actor_runtime/lanes.rs`

- Verified-by: `test:components/store/src/actor_ledger/tests/writer.rs::waiting_jobs_share_one_commit_and_commands_go_first`
- Verified-by: `test:components/store/src/actor_ledger/tests/writer.rs::a_full_queue_refuses_commands_but_never_bookkeeping`
- Verified-by: `test:components/store/src/actor_ledger/tests/writer.rs::a_lost_transaction_fails_everyone_in_it_and_nobody_after`
- Verified-by: `test:components/store/src/actor_ledger/tests/writer.rs::closing_writes_what_was_accepted_and_frees_the_home`
- Verified-by: `test:components/store/src/actor_ledger/tests/writer.rs::a_stream_is_stored_while_a_backup_stops_background_work`
- Verified-by: `test:components/store/src/actor_ledger/tests/writer.rs::checkpoints_keep_up_and_survive_a_long_reader`
- Verified-by: `test:components/server-runtime/src/actor_runtime/lanes.rs::commands_pass_background_work_and_abandoned_turns_are_skipped`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/driver.rs::turns_on_one_actor_queue_instead_of_racing`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/driver.rs::core_adds_rows_to_a_turn_and_reaches_an_actor_with_its_own`
- Verified-by: manual:Run `home_carries_peak_load_during_a_backup` on the target host and compare its figures with the budget above.

### ADDED req-sw4rm7: Swarm state lives in an actor

The `swarm` Pack keeps one actor per coordinator session, `swarm:<session>`,
with that session's current swarm: members, tasks, board and read positions.
Closing a swarm and adding a member starts a new one. A member names its
Provider, preset and model as plain data that the Pack never interprets.

The Pack proposes `swarm.start_worker`, `swarm.wake_member` and
`swarm.stop_worker`. The Controller performs them as the coordinator session
through the durable subagent path, so no Pack gets around admission, account,
capacity or worktree checks. The Controller refuses a start or wake whose
member the actor no longer wants. The swarm tables stay in the database, empty
and unused, until a later migration drops them.

Source: `contracts/actor-sdk-v1/swarm/swarm.ts`,
`components/server-runtime/src/server/swarms.rs`,
`components/server-runtime/src/server/swarms/effects.rs`.

- Verified-by: `test:contracts/actor-sdk-v1/swarm/swarm.test.ts::a member starts, is woken, works on a task and is stopped`
- Verified-by: `test:components/server-runtime/src/server/home_admission_http/swarm_pack_tests.rs::a_swarm_adds_posts_claims_finishes_and_survives_a_restart`

### MODIFIED req-6d2x7m @ sha256:10c11dc9c3ce: Writer admission is compile-time and closed

A runtime variable can never enable a writer. The capability is selected only
at build time (`MATRIX_SESSION_DELETION_WRITER_BUILD=schema1`). A default
build is read-only, with no authority reads or namespace effects. A Machine
with an installed writer requires a writer release for every forward
activation, including one that advances its workers. Rollback, recovery
and boot use the reader floor in req-ab5307. Reader-only startup never
confers writer authority or acknowledges a durable deletion.

- Writer admission requires all of the following in release `source.json`.
  - the declared Matrix Machine component, lane `machine`, the exact repository and 40-hex
    revision;
  - a clean, non-bootstrap build,
  - a reader-1/writer-1 journal declaration.
- The running executable must be the selected one, found beside the launcher
  the release resolves to. A release without it fails to build. Authority files must be
  root-owned and not group/world-writable. The floor must bind this Machine
  and this exact dataset path.
- The incarnation writer additionally requires the deletion writer.

- Verified-by: `test:src/session_deletion_admission/owner_writer.rs::default_build_stays_read_only_without_authority_or_namespace_effects`
- Verified-by: `test:src/session_deletion_admission/owner_writer.rs::source_requires_exact_clean_machine_writer_revision`
- Verified-by: `test:src/session_deletion_admission/owner_writer.rs::native_executable_follows_the_renamed_launcher`
- Verified-by: `test:src/session_deletion_admission/owner_writer.rs::floor_is_closed_and_binds_machine_and_exact_dataset`
- Verified-by: `test:src/session_deletion_admission/owner_writer.rs::incarnation_declaration_selects_each_writer_and_stays_closed`
- Verified-by: `test:src/session_deletion_admission/owner_writer.rs::authority_read_rejects_links_special_files_size_and_mutable_permissions`
- Verified-by: `test:components/machine/src/machine_broker/tests/deletion_process.rs::acknowledged_delete_survives_sigkill_and_a_second_reader_death`
- Verified-by: manual:Start compatible recovery on a populated journal and verify existing fences hold and durable writes are refused.

### MODIFIED req-a8k4mg @ sha256:ef129ca23323: Rate and usage limits

- `rate_limited` holds until the usage-reported reset; without one it holds
  `DEFAULT_RATE_LIMIT_MS` (1 h). Resets beyond `MAX_QUOTA_RESET_MS` (8 days)
  are ignored.
- Each refused quota group has a hold with its own end. A hold parks that
  group's sessions and unknown-model sessions; another known group keeps
  running. A refusal of an unknown model holds every group.
- The first dispatch of a group after its hold ends clears the hold, or
  extends it when usage shows the quota still exhausted. It never settles
  another group's hold. A refusal that arrives meanwhile outlives it.
- The durable account record keeps one limit, as before: a second group's
  refusal widens it to the account and the latest end wins. A dispatch the
  holds admit never clears or shortens that limit while it runs. An
  extension that a cleared limit no longer covers is written to it.
- Holds decide only while they are known: observed by this process, named by
  a one-group limit, or restored from the account's actor at exactly the
  current control revision. Otherwise the durable limit decides. No dispatch
  waits for the actor. Admission and every other account state come first.
- `accounts.quota_holds` (Service, live, default on) turns this off: the
  durable limit then decides at once, with nothing to repair.
- Queue scans, the final handoff, worker revival, the parked reason and the
  account card (`quota_holds`) use the deciding holds and name the held group.
  Only an account-wide hold refuses a worker revival. The owner can clear a
  hold that outlasts the limit.
- Until 2026-12-22 the holds were only compared with the limit. Now they
  decide in the Controller, and each difference from the limit is still
  logged once per control revision.
- A Home that runs the `quota-hold` Pack repeats every change of the holds in
  the account's actor and logs whether the committed holds agree. The queue
  is bounded and never delays a dispatch or signal; an actor that missed a
  change first takes over the holds the next one started from. At startup
  the Controller takes over the holds of every `ok` or rate-limited account
  whose actor accounts for exactly its control revision.

Source: `components/store/src/account_controls.rs`,
`components/store/src/account_controls/quota_hold.rs`,
`components/server-accounts/src/server/provider_accounts/controls/quota.rs`.

- Verified-by: `test:components/store/src/account_controls_tests.rs::a_rate_limit_parks_until_it_ends_then_the_next_dispatch_resumes`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/controls/tests/rate_limit_tests.rs::a_second_groups_refusal_widens_the_limit_to_the_account`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/controls/tests/rate_limit_tests.rs::an_ended_limit_whose_quota_is_still_used_up_is_extended_not_cleared`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/controls/tests/quota_hold_tests.rs::a_group_runs_after_its_own_hold_and_leaves_the_widened_limit_alone`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/controls/tests/quota_hold_tests.rs::an_ended_hold_still_used_up_is_extended_under_a_running_limit`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/controls/tests/quota_hold_tests.rs::an_extension_after_the_limit_was_cleared_is_durable`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/controls/tests/quota_hold_tests.rs::a_restart_uses_the_actors_holds_or_the_durable_limit`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/controls/tests/quota_hold_tests.rs::a_refusal_during_a_recovery_outlives_it`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/controls/tests/quota_hold_tests.rs::enforced_dispatch_matches_the_provider_pack_vectors`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/controls/tests/quota_hold_tests.rs::the_real_refusals_replay_like_the_limit_until_a_second_group_is_refused`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/controls/tests/quota_hold_tests.rs::randomized_sequences_never_run_a_refused_group_or_park_another`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/controls/tests/quota_hold_tests.rs::switched_off_every_dispatch_follows_the_durable_limit_exactly`
- Verified-by: `test:components/store/src/account_controls/quota_hold_tests.rs::every_other_account_state_and_admission_come_before_holds`
- Verified-by: `test:components/store/src/account_controls/quota_hold_tests.rs::holds_decide_only_for_the_revision_they_account_for`
- Verified-by: `test:web/src/accountControls.test.ts::known quota holds explain each group's own wait instead of the widened limit`
- Verified-by: `test:contracts/actor-sdk-v1/provider-packs/provider-packs.test.ts::req-a8k4mg separate deadlines admit C immediately, A at T1 and unknown models at T2`
- Verified-by: `test:contracts/actor-sdk-v1/provider-packs/provider-packs.test.ts::an explicit account hold takes precedence, then group deadlines still apply`
- Verified-by: `test:contracts/actor-sdk-v1/provider-packs/provider-packs.test.ts::stale and unsafe reset reports still park refused dispatches for one hour`
- Verified-by: `test:contracts/actor-sdk-v1/provider-packs/provider-packs.test.ts::an exhausted probe extends its group and recovery clears only that group`
- Verified-by: `test:contracts/actor-sdk-v1/provider-packs/provider-packs.test.ts::an earlier wake cannot clear a renewed hold, and exhausted usage can omit its reset`
- Verified-by: `test:contracts/actor-sdk-v1/provider-packs/provider-packs.test.ts::quota holds match the vectors the Controller's holds are held to`
- Verified-by: `test:components/store/src/account_controls/quota_hold_tests.rs::holds_match_the_provider_pack_vectors`
- Verified-by: `test:components/store/src/account_controls/quota_hold_tests.rs::independent_holds_only_ever_admit_what_widening_parks`
- Verified-by: `test:components/store/src/account_controls/quota_hold_tests.rs::an_actors_holds_are_restored_only_at_their_own_revision`
- Verified-by: `test:components/server-runtime/src/server/home_admission_http/pack_deploy_tests.rs::the_quota_hold_pack_repeats_changes_and_survives_restart`

### MODIFIED req-4083bv @ sha256:0db5b9555a0e: Widget documents are typed JSON, never executable apps

Full-DOM Widgets stay deferred through P5–P8. Actor Packs, Skills and
MCP cannot grant executable rendering authority.

Admit bounded nested and flat versioned widget document schemas (the
existing `/1` and `/json-render/1` widget formats) through the same
canonical validator, raw and canonical 24KiB bounds. Read and patch the
canonical representation. Render host-owned component keys and validated
data props. Reject executable control, style and state-binding channels.
Report/table/choice rendering retains the visible authored data and
explicit human decision semantics, not hidden instructions/remote fetches.

Executable `app`, `dom_app`, `mcp_app`, `html_app` are not new publish
inputs and never start a runtime. Historical documents show inert fallback.
Do not restore app frame routes, DOM/QuickJS/Worker runtime, tool dispatch
or old browser version enrollment. An old browser retry may observe the
exact recorded user-prompt occurrence via the retained app receipt path;
changed occurrence content conflicts, previously unrecorded sends return
`app_retired`, never a newly admitted app message.

Source: `components/server-runtime/src/widgets.rs`,
`components/server-runtime/src/widgets/json_render.rs`,
`components/server-agent-api/src/server/agent_api/widget_app_messages.rs`,
`web/src/widgets/widgetDocument.ts`.

- Verified-by: `test:components/server-runtime/src/widgets.rs::retired_widgets_cannot_be_created_and_patch_keeps_their_fallback`
- Verified-by: `test:web/src/widgets/widgetDocument.test.ts::retired executable widgets parse as their inert fallback`
- Verified-by: `test:web/src/widgets/WidgetView.test.ts::choices render their question and option labels, never option values`
- Verified-by: `test:web/src/widgets/WidgetView.test.ts::images in the inline carrier show their alt text, never a remote fetch`
- Verified-by: `test:components/server-runtime/src/rich_packs/tests.rs::both_formats_share_canonical_revisions_and_guarded_patches`
- Verified-by: `test:components/server-runtime/src/rich_packs/tests.rs::raw_and_canonical_bounds_are_independent`
- Verified-by: `test:components/server-runtime/src/rich_packs/tests.rs::retired_kinds_and_nested_channels_are_denied_before_publication`
- Verified-by: `test:components/server-runtime/src/rich_packs/tests.rs::reports_preserve_inert_text_but_reject_hidden_fields`

### MODIFIED req-ev1a05 @ sha256:1d7d39a49c0f: Environments never change what Claude or its runtime sees

Starting in Phase 1a bind Studio `claude-code` to `NativePassthrough` and
`NativeOwned` under req-ab5308. Pin Studio with no fallback or second
login. Require the generic `passthrough_equivalence_check` before every
release.

An environment must not change the Claude runtime's executable, version,
arguments, variables, unit properties or egress. It must not change the first
message, discovered instructions, hooks, skills or tool definitions that
Provider startup builds from the target. It never carries, stores or proxies an
Anthropic subscription credential. No environment may make Claude run on, or
fall back to, another Machine.

The test suite compares the assembled startup context with and without an
environment, using a project whose shell supplies a
different `git`, sets `GIT_DIR` and whose hook writes `CLAUDE.local.md`. Before each production step, compare
executable digest, arguments, variable names, unit properties and observed
egress address on Studio. Any difference blocks rollout.

This lowers operational risk. It does not guarantee Anthropic's account
decisions.

The launch code takes no environment input. A launch comparison test holds this
now that the Controller carries an environment.

- Verified-by: test:plugins/claude-code/runtime/startup.test.mjs::startup context ignores the project environment
- Verified-by: test:components/machine/src/machine_broker/worker_launch.rs::claude_launch_is_identical_with_an_environment
- Verified-by: `test:components/machine/src/peer_runtime/tests.rs::gate_checks_each_canonical_field_and_rejects_malformed_descriptors`
- Verified-by: `test:components/machine/src/passthrough_policy/tests.rs::pin_allows_only_the_pinned_host_or_an_explicit_fallback`
- Verified-by: `test:components/machine/src/passthrough_policy/tests.rs::duplicate_login_requires_opt_in_and_never_overrides_a_vendor_denial`
- Verified-by: manual:Compare the Studio Claude launch and egress address before and after each rollout step
- Verified-by: manual:Compare the Studio baseline with the candidate, including hooks and Skills. Refuse fallback placement and duplicate login.

### MODIFIED req-g10003 @ sha256:ccd178615b7b: Explicit effect and durable receipt

An admitted control write survives a caller disconnect. Admission keys
the operation by owner and parent session and compares its request digest.
Same operation and digest reuses the receipt. Conflicting input is refused.
A pending/unknown outcome is not success. Recover the original operation
rather than retrying under a new identity. Current authority is checked
before returning a replay receipt.

Actor admission maps `operation_id` to `op_id` under the owner and
parent session scope. Keep `seen_ops` for 30 days from admission. Reject
envelopes older than 30 days even after collection. Retention expiry
never authorizes replay of an unresolved effect.

Source: `components/server-agent-api/src/server/agent_api/control/apply.rs`.

- Verified-by: `test:components/server-agent-api/src/server/agent_api/control_tests.rs::slow_admitted_writer_survives_the_short_submission_reply`
- Verified-by: `test:components/store/src/store/agent_api_operations.rs::concurrent_submission_crash_and_receipt_are_owner_and_parent_scoped`
- Verified-by: `test:components/store/src/store/agent_api_operations.rs::reopened_store_keeps_pending_uncertain_and_completed_non_replayable`
- Verified-by: `test:components/server-agent-api/src/server/agent_api/control_tests.rs::peer_wait_replay_keeps_legacy_operation_identity`
- Verified-by: `test:components/store/src/actor_ledger/tests.rs::scoped_replay_conflict_and_admission_retention_survive_restart`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests.rs::duplicate_operations_race_replay_conflict_and_expire_by_scope`
- Verified-by: `test:components/server-runtime/src/home_admission/tests.rs::replay_survives_restart_and_binds_every_request_parameter`
- Verified-by: `test:components/server-runtime/src/home_admission/tests.rs::ledger_revocation_and_deletion_still_fence_replays`
- Verified-by: `test:contracts/actor-sdk-v1/actor-sdk-v1.test.ts::op replay ignores object order, rejects conflicts and never requeues delivered work`

### MODIFIED req-4p2k7g @ sha256:e9bdccdb586a: Retain worker and writer boundaries

Host-only releases bind the retained worker flake input's exact worker generation
and native execution runtime. They retain its source receipt in
`retained-worker-source.json`. Recovery preserves existing executor digests.

- Retention requires byte-identical native wire, SDK and dependency interface
  files. A changed interface needs a separately accepted worker maintenance
  boundary, not a forced host-only artifact.
- Ordinary and bootstrap Machine builds are reader-only. Bootstrap omits
  the desired-generation argument. Ordinary builds carry it.
- Both writer variants are non-bootstrap. One retains the accepted workers, the
  other advances them. They declare Session deletion and incarnation
  reader/writer schema 1. Other variants declare reader 1, writer 0. A target
  with an installed writer takes a writer variant for every forward
  activation. Rollback, recovery and boot check reader compatibility
  under req-ab5307. Writer startup admission remains separate from
  artifact construction.

Source: `flake.nix` (retained-worker-interface-compatible and
machine-release-matrix).

- Verified-by: `check:retained-worker-interface-check`
- Verified-by: `test:src/session_deletion_admission/owner_writer.rs::source_requires_exact_clean_machine_writer_revision`
- Verified-by: `test:src/session_deletion_admission/reader_floor.rs::first_floor_is_retained_and_absent_reads_create_nothing`
- Verified-by: manual:Exercise both worker variants and check that recovery never lowers the next forward writer requirement.

## Verification

Phase 0.5 requires strict Vasco validation and a separate live-density
SQLite `FULL` probe covering backup exemption. Phase 2 requires a green
`workerd` cgroup probe, zero dropped turns during Blue/Green and all six
crash and correctness tests below.

| Test | Injection and required observation |
| --- | --- |
| 1. Intent, dispatch and receipt kills | Kill before and after intent commit, around dispatch after `MayHaveSent`, and around receipt commit. Reopen and check atomicity, Class 1/2 reconciliation, Class 3 `AbandonedUnknown` and single settlement. |
| 2. Restore without resurrection | Restore a pre-delete backup with an unverifiable Class 3 intent. Replay the current journal before reconnect. Require terminal IDs remain fenced and the effect stays `Unknown` without dispatch. |
| 3. Duplicate and conflicting `op_id` | Race equal requests and a different digest, then restart. Require one receipt and reservation, conflict for changed bytes, scope isolation and rejection of an envelope older than 30 days. |
| 4. Stale epoch commit | Replace a worker and attempt generation while the old one is paused. Release the old commit and receipt. Neither may change state, refcounts or budget. |
| 5. CAS before DB | Kill after file sync, publish, directory sync and DB commit. Race staging against collection. Every acknowledged reference resolves and only unpinned orphans age out after seven days. |
| 6. Revoked device rejected | Revoke a live generation, restore an older backup and replay its proof through another route. Require disconnect and rejection before K1 with no outgoing effect. |

Phase 3 additionally exercises multi-provider, multi-node and outage
scenarios with independent quota resets and inert historical widgets.

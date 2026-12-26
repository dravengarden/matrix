---
description: Read before changing ACP negotiation, native turn delivery, resume, or split effect settlement.
---

# Turns, steering and recovery

### req-e10006: Native identity is authoritative on resume

An existing native thread resumes through advertised native support.
Unsupported or rejected resume/load must fail visibly without creating an
empty replacement. Replayed history must not duplicate the existing
transcript; new notifications continue. Restore authoritative configuration
before dispatching queued work.

Source: `src/acp_session_setup.rs`, `src/acp_v1_connection.rs`.

- Verified-by: `test:src/acp_session_conformance_tests.rs::rejected_resume_never_tries_load_or_creates_a_blank_session`
- Verified-by: `test:src/acp_session_conformance_tests.rs::unsupported_native_resume_fails_before_session_creation`
- Verified-by: `test:src/acp_session_conformance_tests.rs::load_drops_replayed_history_but_keeps_new_notifications`
- Verified-by: `test:src/acp_session_conformance_tests.rs::resumed_prompt_waits_for_authoritative_config_replies`

### req-e10007: ACP v2 negotiation and insertion reconciliation

A v2 downgrade requires typed unsupported-version evidence and a fresh
process; do not reuse partial v2 initialization as v1. Resume reconciles
retained insertion evidence rather than replaying the prompt. An idle
snapshot may settle its current run; historical usage cannot settle
another run.

Source: `src/acp_v2.rs`.

- Verified-by: `test:src/acp_v2/tests.rs::v2_downgrade_uses_a_fresh_process_and_does_not_reuse_initialization`
- Verified-by: `test:src/acp_v2/tests.rs::unsupported_version_requires_v1_in_typed_error_evidence`
- Verified-by: `test:src/acp_v2/tests.rs::v2_resume_reconciles_retained_insertion_without_replaying_the_prompt`
- Verified-by: `test:src/acp_v2/tests.rs::current_resume_snapshot_settles_an_open_run_and_historical_usage_does_not`

### req-e10008: Steering is not a new turn

Current-turn input must target a running native turn, without cancelling
it or opening a new prompt. A self-started native cycle requires its exact
cycle identity. Idle steering is refused.

A session is Busy before its agent has opened the turn. While the captured turn
is still current, the Controller offers a steer again after each proven
non-delivery, for at most 20 seconds. It never repeats an unknown outcome and
never addresses another turn. When the captured turn has ended or did not open,
the receipt is `not_delivered` with `reason: "turn_unavailable"`.

Source: `src/acp.rs`, `src/acp_direct_native.rs`.

- Verified-by: `test:src/acp_session_conformance_tests.rs::current_turn_injects_without_cancel_or_new_prompt_and_refuses_idle`
- Verified-by: `test:src/acp_session_conformance_tests.rs::a_self_started_cycle_is_steerable_only_by_its_exact_name`
- Verified-by: `test:src/remote_runtime/notice_recovery.rs::steer_rejection_distinguishes_first_handoff_from_reconnect_uncertainty`
- Verified-by: `test:src/remote_runtime/notice_recovery.rs::native_steering_refusal_disarms_echo_but_accepted_ack_does_not`
- Verified-by: `test:components/server-runtime/src/server/send_delivery.rs::steer_refused_at_turn_boundary_has_a_durable_not_delivered_receipt`
- Verified-by: `test:components/server-runtime/src/server/send_delivery.rs::steer_waits_for_its_captured_turn_to_open`

### req-e10009: Turn completion is not background activity

Native idle activity alone must not settle a pending prompt or clear
failure. Background work can survive the prompt response; it must retain
its independent activity projection and worker pins. ACP v2 terminal stop
targets the assigned terminal, not foreground or sibling work.

Source: `src/acp_prompt_finish.rs`, `src/acp_background_tasks.rs`,
`src/acp_v2/keeper_tasks.rs`, `src/acp_v2/terminals.rs`.

- Verified-by: `test:src/acp_session_conformance_tests.rs::native_idle_never_finishes_a_pending_prompt_or_clears_a_failure`
- Verified-by: `test:src/acp_session_conformance_tests.rs::native_background_tasks_project_activity_without_holding_the_prompt`
- Verified-by: `test:src/acp_v2/tests.rs::v2_terminal_stop_checks_assignment_and_leaves_foreground_and_sibling_running`

### req-e1000a: Reconcile uncertainty rather than repeat effects

Lost mutation results are durable unknown outcomes, distinct from refused
reads. Track uncertainty across worker reopen and advance its observation
sequence. Reconnect preserves effect identity and fences stale replies;
process obligations remain until closure, not merely leader exit.

Source: `src/worker_execution/ledger.rs`,
`components/machine/src/execution_host/ledger.rs`.

- Verified-by: `test:src/worker_execution/tests.rs::lost_mutation_replies_mark_the_effect_uncertain_durably`
- Verified-by: `test:components/machine/src/worker_execution_tests.rs::reconnect_preserves_effect_identity_and_fences_replies`
- Verified-by: `test:src/worker_execution/tests.rs::relayed_exit_evidence_retires_a_process`

### req-e1000b: Restored turns require matching completion evidence

A Controller-restored busy turn waits for its own worker and Machine;
a placeholder or idle snapshot cannot silently settle it. Match completion
to the restored turn. Partial stream failure can retain the native worker
but must not replay completed work.

A Machine that connects reports its idle workers first and then repeats the
events that nobody acknowledged. A worker that reports without the restored turn
is therefore not yet evidence against it: the session stays Busy, with its slot
taken, until the end of the turn or the last event that the worker had reported
arrives, for at most 15 seconds after its first report. Then its history decides.
Nothing leaves the queue meanwhile. The look at the turn, the row about it, the
beginning of the wait and the end of the turn exclude each other.

An end that arrives later adds a status row that corrects the earlier one. After
another Controller restart in between, the earlier status stays, and a person goes
on. Managed calls and subagents wait for a repeated end only while their Machine
has been connected for less than 15 seconds; a later one does not reopen a call or
a subagent that failed.

A stop that somebody asked for outlasts a cancelled end that arrives after the
interruption: an automatic prompt that came back undelivered waits for a person,
also one that waited for its execution Machine, and after another restart. A turn
that finishes before the stop reaches it lets the queue go on, as without a restart.

In a running Controller, a turn whose Machine is connected and reports no worker
for it is over after 60 seconds of unbroken connection and absence. The session is
Interrupted with a reason of its own, and everything in its queue waits for a
person. Only when the history shows the end of the turn does the queue go on. A
Stop ends such a turn at once and sends nothing; the Machine is not told, because
it would keep the stop for the next worker. A worker that comes later with the turn
makes the session Busy again, and hears of a stop then. A late normal end lifts the
interruption. A managed call whose child lost its worker fails once; what comes
later does not reopen it.

Source: `src/remote_runtime/turn_end.rs`, `src/core/runtime_reconciliation.rs`,
`src/core/runtime_reconciliation/absent_turns.rs`, `src/remote_runtime/absent_worker.rs`,
`src/acp_prompt_finish.rs`.

- Verified-by: `test:src/core/runtime_reconciliation_tests.rs::connected_worker_adopts_restored_busy_turn`
- Verified-by: `test:src/core/runtime_reconciliation_tests.rs::idle_worker_cannot_silently_settle_a_restored_busy_turn`
- Verified-by: `test:src/core/runtime_reconciliation_tests.rs::persisted_completion_only_settles_its_own_restored_turn`
- Verified-by: `test:src/acp_session_conformance_tests.rs::partial_stream_failure_keeps_native_session_without_replaying_completed_work`
- Verified-by: `test:src/remote_runtime/restart_replay_tests.rs::a_turn_whose_end_is_still_repeated_is_not_reported_as_cut_off`
- Verified-by: `test:src/remote_runtime/restart_replay_tests.rs::a_worker_that_repeats_nothing_is_judged_in_time`
- Verified-by: `test:src/remote_runtime/restart_replay_tests.rs::a_sweep_does_not_judge_a_worker_that_has_just_reported`
- Verified-by: `test:src/remote_runtime/restart_replay_tests.rs::an_end_that_arrives_with_the_judgement_still_counts`
- Verified-by: `test:src/remote_runtime/restart_replay_tests.rs::an_end_that_comes_too_late_corrects_the_history`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/runner/stopped_child/tests.rs::a_call_whose_child_was_cut_off_fails_once_its_machine_had_its_time`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/interrupted.rs::a_stop_that_is_answered_late_still_waits_for_a_person`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/interrupted.rs::a_turn_that_finishes_despite_a_stop_lets_the_queue_go_on`
- Verified-by: `test:components/session-rules/tests/session.rs::a_normal_end_after_a_stop_lets_the_queue_go_on_as_without_a_restart`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/without_worker.rs::a_turn_without_a_worker_is_over_after_a_while_and_what_waits_stays`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/without_worker.rs::a_late_worker_has_its_turn_again_and_its_end_goes_on`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/without_worker.rs::a_stop_without_a_worker_ends_the_turn_at_once_and_sends_nothing`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/actor/without_worker.rs::a_turn_without_a_worker_is_over_and_only_a_person_goes_on`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/runner/stopped_child/tests.rs::the_parent_of_a_child_without_a_worker_hears_of_it_once`

### req-v8hqq5: Advertise only implemented ACP client capabilities

Native CLI retains file, terminal, model and conversation ownership; ACP v1
client initialization omits fs/terminal capabilities, and advertises the
implemented typed compaction, notices, form/URL elicitation and subagent
surfaces. ACP v2 uses its negotiated supported capability set (req-e10007).
Keep typed updates instead of inferring lifecycle from fallback prose; native
child updates stay scoped to their child and fold into one bounded parent
row. Standard ACP tool name wins over older Provider metadata for tool
presentation and the ScheduleWakeup bridge.

For Codex-family session/new, resume and fork, carry a bounded 15-second
MCP startup wait within the startup watchdog. The pinned adapter also
awaits enabled safe configured and injected MCP names, excluding explicitly
disabled, colliding or invalid names; managed startup does not widen its
tool set. Session/load or other families do not receive that unused key.
A failed MCP startup is visible, not silent success. Do not assert that
native MCP waits are supported by every adapter.

Source: `src/acp.rs`, `src/acp_v2.rs`,
`plugins/codex/runtime/launch.mjs`, `plugins/codex/runtime/memory.mjs`,
the signed codex-acp delta.

- Verified-by: `test:src/acp.rs::initialize_advertises_typed_compaction_notices_elicitation_and_subagents`
- Verified-by: `test:src/acp.rs::the_standard_tool_name_wins_over_the_claude_meta_name`
- Verified-by: `test:src/acp.rs::codex_thread_openers_wait_a_bounded_time_for_mcp_startup`
- Verified-by: `test:plugins/codex/runtime/launch.test.mjs::ordinary startup awaits enabled configured and injected servers`

### req-t8gvbq: Elicitation uses the shared permission channel

Form and URL `elicitation/create` become a scoped permission request with
`_cowboy.elicitation`, accept/decline choices and native request identity.
Current Web renders form fields and sends accepted content only to the
pending request; legacy clients retain the two choices. Record only the
elicitation outcome in transcript resolution, not its answer content.
Preserve supported plain-text option previews and auto-resolution timing.
A matching `elicitation/complete` resolves a still-pending URL request
exactly once; after response or cancellation do not resolve it again.

Source: `src/acp.rs`, `src/acp_client_requests.rs`,
`src/acp_v1_connection.rs`, `web/src/ElicitationFields.tsx`.

- Verified-by: `test:src/acp.rs::a_form_elicitation_is_presented_and_answered_as_a_permission`
- Verified-by: `test:src/acp.rs::a_url_elicitation_offers_done_and_accepts_without_content`
- Verified-by: `test:src/acp.rs::elicitation_payloads_keep_option_previews_and_codex_auto_resolution`
- Verified-by: `test:src/acp_session_conformance_tests.rs::an_agent_completed_url_elicitation_is_accepted_and_resolved_once`

### req-bmzax7: Prompt suggestions are live advice, never submitted work

A predicted next prompt is an optional live `session_info_update`
`_meta.promptSuggestions` update. Parse the first non-blank bounded
suggestion; an empty list, new user turn or dismissal clears it. Offer it
only for an empty composer (Desktop ghost text accepts via Tab). Accepting
fills the editor, never sends; typing wins. Do not store or restore it as
conversation or queue state. No imitation of another client identity to
enable a feature.

Codex's pinned adapter declares its own optional suggestions switch and
does not predict in managed calls; delegated Codex creation sets that switch
off only when the exact package supports it (no invalid configuration sent
to old releases). The ordinary native title mechanism is separate; do not
imply that every other Provider publishes a suggestion.

Source: `web/src/promptSuggestions.ts`,
`web/src/composer/promptSuggestionExtension.ts`,
`web/src/composer/dynamicPlaceholder.ts`,
`components/server-runtime/src/server/session_api/delegation_creation.rs`,
`third_party/codex-acp/patches/0008-cowboy-prompt-suggestions.patch`.

- Verified-by: `test:web/src/promptSuggestions.test.ts::prompt suggestion updates parse the first non-blank text and an empty list clears`
- Verified-by: `test:web/src/promptSuggestions.test.ts::a held suggestion is replaced, cleared by the adapter, a new turn, or a dismissal`
- Verified-by: `test:web/src/promptSuggestions.test.ts::the editor ghost shows only in an empty document and typing ends it`
- Verified-by: `test:web/src/composer/dynamicPlaceholder.test.ts::dynamicPlaceholder omits the placeholder widget while a prompt suggestion is visible`
- Verified-by: `test:components/server-runtime/src/server/session_api/delegation_creation.rs::delegation_and_agent_spawn_codex_preferences_require_the_pinned_package_flag`

### req-hd4k8w: An accepted prompt survives a Controller crash

Every prompt the Controller accepts stays in the session's durable queue
until its worker handoff commits, whether it was queued or dispatched at
once: submit, forced and front submit, draft activation, scheduled draft
and wakeup. The copy is saved before the dispatch starts
and is never shown as a queued row. The handoff transaction removes it and
writes the in-flight record; from then on only the in-flight recovery rules
decide, so a prompt that may have reached the provider is never sent again
from the queue. Other queue writes in between keep the copy.

The worker may receive the prompt only once no stored copy can remain. A
handoff that overlaps another queue commit therefore waits for that commit
and saves the queue again before transmission. A restored row whose
in-flight record also exists becomes a recovery draft that only a person can
send.

Prompts with a ledger of their own keep no queue copy: a managed call prompt
is submitted again by its parent's call, a completion notice by its delivery
ledger.

A prompt that waited for its worker when the Machine connection dropped, and
was never transmitted, returns to the queue and waits for the Machine. It then
goes out by itself, in its turn and through the same gates as before: Pause,
the account's hold and the spacing after an outage. This holds for every
provider and across a Controller release. A prompt whose transmission had begun
becomes a recovery draft instead. After a crash of the Controller neither it
nor the prompts behind it go out until the session is used again.

A crash of the Controller can leave a prompt that was handed over and not yet
acknowledged. Neither the queue nor the drafts nor the transcript shows it.
Shortly after the Machine has reported its workers, or after ten minutes
without the Machine, each such prompt of any provider is visible again. It is
in the transcript when its worker has it. Otherwise it becomes one recovery
draft, with a note that its delivery is unknown. The stored transcript decides
this, also for a session that is not in memory. A prompt it has becomes no
draft, and while it cannot be read the prompt keeps its record and no draft is
made. A cancel of the prompt gets one answer. While a worker may still show
that it has the prompt, the prompt waits for that answer. It is never sent by
itself, and a client that submits it again adds nothing. When the worker shows
the prompt after the draft was made, the same Controller process removes the
draft unless the owner changed it. After a further restart the draft stays, and so
does one that the browser made first. The actor of a session keeps with the draft
under which message IDs its prompt left and whether anybody changed it, so such a
draft goes after a further restart as well: the agent has the prompt then, and the
timeline shows it. It also goes when the timeline had the prompt before the actor
had stored the draft. A draft of a prompt that the worker returned stays.

The same holds while the Controller runs. When a worker ends with a prompt that
it accepted and never showed, the prompt becomes such a recovery draft. A prompt
that was cut off by a lost Machine connection also gives its draft up when the
agent shows it later. Until a person decides, the draft says that the prompt may
already be running.

A completion notice has a delivery ledger, but the ledger shows its text to nobody.
So the same holds for a notice that was handed over and never answered: after a
start, after each new connection of its Machine, and when the worker that had
accepted it ends while the connection stays. It is in the transcript, or it waits
elsewhere under its own identity, or it becomes one draft with its whole text, which
only a person sends. Nothing is decided before the Machine has reported its workers
and the session's worker has repeated its events. After a start only the ledger tells
which events are here. For a session whose transcript is not in it, an idle worker counts
as having repeated everything once it has sent nothing for 60 seconds of an unbroken
connection. An event of the worker and a new connection begin that time again. No time
limit replaces anything else: a Machine that is away or has not reported its workers,
output that is missing, and a worker that starts, works or has a prompt. While
its Machine is connected, a notice that has to wait is in the log once for each reason.
It does not hold up the start, and neither what other sessions wait for nor a notice
that fails again and again delays the others. Each round looks at a fixed number of
records, however many sessions there are. A message with the ID of a notice that came
from somebody else does not show the notice, and what is not clear waits. The recovery
of an execution cannot wait: there it becomes a draft. No worker is started or woken for
this. When the agent shows the notice after all, the same Controller process removes the
unchanged draft. After another restart the draft stays also then, until a person removes
it. The draft says for as long as it exists, also after a restart, that the agent may
already have it. Sending all drafts at once leaves it out.
When the worker of a notice ends after a person has removed or sent its draft, the draft can
come back once. It is labelled the same way, and nothing sends it by itself.

The notice of an actor is not in question here. Its actor keeps the text and ends the
wait the same way, with a draft in its own list. After a lost connection it first waits
up to four minutes for the answer. While a session still moves to its actor, its notice
waits until the actor has the session, or until the next start if the move was not
finished. An actor gives a session back only when none of its prompts is on its way, and
one that nobody can confirm goes back as a draft. The Hub makes no second draft of it.
Known gaps: the record of such a notice stays after the return, and the log names it
once. While any notice still waits for an answer, no list shows its text.

A prompt that was written to its Machine again after a lost connection, and is then
refused, becomes such a recovery draft whatever the reason of the refusal, also when the
Controller itself refuses the repeat. Only the refusal of its first and only write gives
it back to the queue. The record of a handed-over prompt goes once its draft is stored.
A prompt that its worker gave back waits in the queue alone: a later refusal of the same
command changes nothing.

A fired wakeup is deleted in the transaction that stores its prompt. The
prompt's id names the scheduled time, so a replay finds the first prompt.
A superseded generation neither fires nor deletes the newer wakeup.

The Claude CLI wakes itself, so a request for a wakeup of a session on an
Anthropic Provider arms nothing in Matrix. A session with an actor hears a
request of one worker once, however often the worker repeats it. A wakeup of
such a session that an earlier release stored ends without a prompt when it is
due, but not before the Machine had time to report its workers. If none runs
then, the timeline says that the wakeup was not sent. A handoff brings no
wakeup to such a session and says the same there.

Wakeups and scheduled drafts that came due while the Controller was down
fire one at a time per provider account, oldest first, 15 seconds apart. One
whose session still waits for its Machine to reconnect waits for that too.
Timers that come due while the Controller runs are not spaced. The limit of
100 consecutive wakeups without an owner turn survives a restart: the count
is read from the session's recorded dispatches.

A wakeup or scheduled draft that comes due while its session is in the Trash
is not sent, then or later. It is kept as an ordinary draft without a time,
and the timeline says why; only a person sends or schedules it again. A
restore, a restart and a restore followed by a restart change nothing about
that. One still ahead when the session is restored keeps its time.

A failed session may be started again by a wakeup, a scheduled draft or a
completion notice. For `claude-code` this happens once: if that worker fails
too, all three wait, and the timeline says so once. Wakeups and drafts keep
their schedule, notices stay queued and undelivered. A message, a retry or a
cancel by the owner, or a turn that ends normally, starts the count again. The
owner's message goes first; the notices follow one per turn, and overdue timers
fire in turn. A scheduled draft that came due and went back to the drafts counts
too when a program and not the owner sends it: it is the one start, or the program
is refused and the draft stays. The same holds when a program sends a queued
wakeup, scheduled draft or notice now, also if that request first waits for the
Machine or the account, and when a program retries a turn whose prompt was one
of them, however often it was retried before. The owner can always send and retry
them. The count is stored with
the session and survives a restart. An
older Controller ignores it. Other providers have no such limit.

The prompt API answers 202 only after the Store commit. If the commit is
not confirmed within five seconds it answers 503 `prompt_save_unconfirmed`,
an unknown outcome: the prompt may still run, and a retry with the same
operation id is safe. WebSocket clients keep their outbox until a queue row
or the echo confirms the prompt.

A restored prompt is an ordinary queued row without explicit intent. It runs
through the same account gates as any other when its session's worker
reconnects, at most one per session at a time; the restore itself sends
nothing. A session whose worker is gone shows it as queued until it is sent
or resumed.

Source: `src/core/hub_in_flight.rs`, `src/core/dispatch_wait.rs`,
`src/core/lost_handoffs.rs`, `components/server-runtime/src/server/startup_tasks.rs`,
`src/remote_runtime/notice_recovery/teardown.rs`, `src/core/hub_queue/submit.rs`,
`src/core/hub_wakeup.rs`, `src/core/hub_queue/missed_timers.rs`, `src/scheduler.rs`,
`components/server-runtime/src/server/session_api/prompt_admission.rs`.

- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests.rs::an_idle_submit_survives_a_crash_before_handoff`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests.rs::an_idle_forced_submit_survives_a_crash_before_handoff`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests.rs::a_fired_scheduled_draft_survives_a_crash_before_handoff`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests.rs::a_fired_wakeup_survives_a_crash_before_handoff_and_replays_once`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/wakeups.rs::only_an_agent_that_does_not_wake_itself_gets_a_wakeup`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/actor/wakeups.rs::a_request_that_is_repeated_after_its_wakeup_arms_nothing`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/wakeups.rs::a_wakeup_that_an_earlier_release_stored_is_retired`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/actor/wakeups.rs::a_stored_wakeup_of_claude_is_retired_in_the_actor`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests.rs::a_stale_wakeup_generation_neither_fires_nor_deletes`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests/trash_timers.rs::timers_due_in_the_trash_stay_unsent_through_restore_and_restart`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests/trash_timers.rs::timers_due_while_down_in_the_trash_stay_unsent`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests/trash_timers.rs::a_restore_settles_what_no_timer_did`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests/trash_timers.rs::timers_still_ahead_at_restore_keep_their_time`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests/trash_timers.rs::a_wakeup_confirmed_in_the_trash_is_settled_at_restore`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests/trash_timers.rs::a_wakeup_due_during_a_move_that_fails_still_runs_once`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests/trash_timers.rs::timers_due_during_a_move_stay_unsent_after_the_restore`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::timers_missed_in_the_trash_send_nothing_after_restore_and_restart`
- Verified-by: `test:src/core/hub_wakeup_tests.rs::overdue_timers_leave_one_at_a_time_per_account`
- Verified-by: `test:src/core/hub_wakeup_tests.rs::timers_due_while_running_do_not_wait_for_each_other`
- Verified-by: `test:src/core/hub_wakeup_tests.rs::an_overdue_wakeup_waits_for_its_machine`
- Verified-by: `test:src/core/hub_wakeup_tests.rs::a_restart_keeps_the_consecutive_wakeup_count`
- Verified-by: `test:src/core/hub_queue/automatic_restart_tests.rs::a_failed_claude_session_restarts_once_for_everything_nobody_asked_for`
- Verified-by: `test:src/core/hub_queue/automatic_restart_tests.rs::a_message_of_the_owner_goes_first_and_the_rest_follows`
- Verified-by: `test:src/core/hub_queue/automatic_restart_tests.rs::the_count_survives_a_restart_and_an_older_controller_ignores_it`
- Verified-by: `test:src/core/hub_queue/automatic_restart_tests.rs::a_program_starts_a_failed_session_once_with_a_returned_timer`
- Verified-by: `test:src/core/hub_queue/automatic_restart_tests.rs::a_program_does_not_start_a_failed_session_with_a_parked_timer`
- Verified-by: `test:src/core/hub_queue/automatic_restart_tests.rs::a_program_starts_a_failed_session_once_with_a_queued_prompt`
- Verified-by: `test:src/core/hub_queue/automatic_restart_tests.rs::a_send_now_of_a_program_that_waits_starts_no_failed_session`
- Verified-by: `test:src/core/hub_queue/automatic_restart_tests.rs::a_program_retries_an_automatic_prompt_of_a_failed_session_once`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/returned_draft.rs::a_program_does_not_retry_a_failing_automatic_prompt_again_and_again`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/returned_draft.rs::a_program_does_not_restart_a_failing_session_again_and_again`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/returned_draft.rs::a_program_does_not_restart_a_failing_session_from_its_queue`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests.rs::a_handed_off_prompt_is_not_restored_to_the_queue`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests.rs::a_restart_never_resends_a_claude_prompt_that_may_have_been_sent`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests.rs::a_claude_handoff_during_another_queue_commit_is_not_sent_again`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests.rs::a_handoff_waits_for_a_queue_snapshot_taken_before_it`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests.rs::a_completion_notice_keeps_no_queue_copy`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests.rs::queue_changes_in_the_window_keep_the_accepted_prompt`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests.rs::a_dispatch_returned_to_the_queue_leaves_one_row`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests.rs::a_managed_prompt_keeps_no_queue_copy`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests.rs::an_accepted_answer_follows_the_store_commit`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::a_prompt_returned_from_a_lost_claude_launch_goes_out_once`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::a_prompt_returned_from_a_lost_launch_of_another_provider_goes_out_once`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::a_lost_launch_and_a_release_send_the_prompt_once`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::a_lost_launch_and_a_crash_send_nothing`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::a_prompt_returned_after_the_gate_goes_out_when_released`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::a_returned_prompt_the_owner_cancelled_stays_away`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::prompts_returned_together_go_out_in_turn`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::prompts_returned_together_wait_for_the_hold`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::a_prompt_whose_transmission_began_stays_a_draft`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::a_crash_before_the_worker_answers_leaves_the_prompt_in_the_transcript`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::a_crash_after_a_lost_prompt_leaves_one_draft`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::a_crash_without_a_worker_leaves_one_draft_of_claude`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::a_crash_without_a_worker_leaves_one_draft_of_another_provider`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::a_crash_and_an_absent_machine_leave_one_draft`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::a_late_echo_takes_an_unchanged_draft_away`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/rewritten.rs::a_prompt_that_is_refused_after_a_repeat_waits_for_a_person`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/rewritten.rs::a_prompt_that_is_refused_at_once_goes_back_and_leaves_once`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/rewritten.rs::a_prompt_that_the_controller_refuses_to_repeat_waits_for_a_person`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/rewritten.rs::a_crash_beside_the_draft_neither_loses_nor_doubles_it`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/rewritten.rs::a_returned_prompt_leaves_once_and_makes_no_draft`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/actor/rewritten.rs::a_prompt_that_is_refused_after_a_repeat_becomes_a_draft_of_its_actor`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/lost_workers.rs::a_prompt_whose_worker_is_gone_is_a_draft_or_in_the_transcript`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/lost_workers.rs::a_late_echo_takes_back_the_draft_that_nobody_changed`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/refused_notice/reconnected.rs::a_notice_that_was_lost_with_its_connection_is_one_draft`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/refused_notice/reconnected.rs::a_flapping_connection_makes_no_draft_of_a_notice_that_its_worker_has`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/refused_notice/reconnected.rs::a_late_echo_takes_the_draft_of_a_notice_back`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/refused_notice/reconnected.rs::a_busy_session_does_not_delay_the_notice_of_another`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/refused_notice/reconnected.rs::a_notice_waits_as_long_as_its_machine_is_away`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/refused_notice/reconnected.rs::a_notice_that_ended_with_its_worker_is_one_draft_without_a_new_connection`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/refused_notice/reconnected.rs::a_notice_of_the_process_before_waits_without_holding_up_the_start`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/refused_notice/reconnected.rs::a_start_waits_for_what_the_worker_did_meanwhile`
- Verified-by: `test:src/remote_runtime/notice_recovery/unanswered_tests.rs::an_idle_worker_that_stays_quiet_has_repeated_everything`
- Verified-by: `test:src/remote_runtime/notice_recovery/unanswered_tests.rs::a_worker_that_is_not_idle_is_waited_for_without_a_limit`
- Verified-by: `test:src/remote_runtime/notice_recovery/unanswered_tests.rs::the_time_of_an_idle_worker_needs_an_unbroken_connection`
- Verified-by: `test:src/remote_runtime/notice_recovery/unanswered_tests.rs::missing_output_of_an_idle_worker_is_waited_for_without_a_limit`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/refused_notice/reconnected.rs::the_draft_of_a_notice_belongs_to_a_person`
- Verified-by: `test:src/remote_runtime/notice_recovery/unanswered_tests.rs::notices_that_keep_failing_leave_the_others_their_turn`
- Verified-by: `test:src/remote_runtime/notice_recovery/unanswered_tests.rs::a_round_looks_at_a_fixed_number_of_records`
- Verified-by: `test:src/remote_runtime/notice_recovery/unanswered_tests.rs::a_message_of_somebody_else_does_not_show_a_notice`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/actor/lost_workers.rs::a_notice_that_was_lost_with_its_connection_is_a_draft_of_the_actor`
- Verified-by: `test:src/remote_runtime/notice_recovery/unanswered_tests.rs::delivery_a1_x1_a_notice_without_an_answer_becomes_one_draft_after_a_restart`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/actor/lost_workers.rs::a_prompt_whose_worker_is_gone_becomes_one_draft_unless_the_agent_showed_it`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/actor/lost_workers.rs::a_late_echo_takes_back_the_draft_that_nobody_changed`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/actor/lost_workers.rs::an_echo_before_the_draft_is_stored_takes_it_back`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/actor/lost_workers.rs::an_echo_that_the_actor_did_not_hear_of_takes_the_draft_back_after_a_restart`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests/lost_handoffs.rs::an_echoed_prompt_of_a_cold_session_becomes_no_draft`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests/lost_handoffs.rs::an_echo_before_the_restored_tail_is_found`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests/lost_handoffs.rs::a_prompt_the_transcript_does_not_have_becomes_one_draft`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests/lost_handoffs.rs::an_unreadable_transcript_keeps_the_record`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests/lost_handoffs.rs::a_cancelled_prompt_without_a_worker_becomes_one_draft`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests/lost_handoffs.rs::a_cancel_after_the_restart_is_answered_once`

### req-wjm7f3: Queue scheduling is independent of delivery preference and Stop

Persist manual Pause per session and preserve it across restart. Pause stops
automatic queue drain, not the running native turn, and does not rewrite
previously admitted delivery modes. Delivery preference is revisioned in
the Controller, shared by Queue/Settings and independent of the pending
rows. Explicit send of an admitted item may make progress while paused
when idle and otherwise eligible; it neither resumes the queue nor jumps
past an unresolved safety hold. Manual send and reconnect/resource waiting
retain stable intent; a newer worker/turn must not replace a captured
current-turn target. A pause that was set because prompts may already have
been sent ends only when a person resumes, and only a person sends past it;
its reason survives restarts and moves, and an unknown reason counts as one.

Next turn (including Queue first) is durable queue admission; Steer and
capability-gated Next checkpoint target the captured current turn.
Checkpoint support is negotiated, not inferred from the Provider name;
runtime acceptance is not model consumption. An unsupported/changed turn
is refused, never silently converted to interrupt. When the receipt proves that
the captured turn was unavailable, the Web page that made the send runs the same
message as the next turn, ahead of queued rows; a receipt first read after a
reload stays the owner's decision. Web's independent Stop
does not send the draft. No implicit resume, bulk fallback or skipped
earlier obligation.

Source: `src/core/hub_queue.rs`, `src/core/hub_queue/submit.rs`,
`components/server-runtime/src/server/send_delivery.rs`,
`web/src/deliveryPolicy.ts`.

- Verified-by: `test:src/core/core_tests.rs::queue_pause_survives_restore_and_is_removed_with_the_session`
- Verified-by: `test:src/core/core_tests.rs::paused_empty_queue_holds_submit_but_explicit_send_once_does_not_resume`
- Verified-by: `test:src/core/hub_queue/drain_policy_tests.rs::pause_holds_the_auto_drain_but_not_a_manual_send`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/settled.rs::only_a_person_goes_past_the_pause_of_a_settled_session_in_the_hub`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/settled.rs::only_a_person_goes_past_the_pause_of_a_settled_session_with_an_actor`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/settled.rs::an_unknown_reason_waits_for_a_person_and_keeps_the_session_in_the_hub`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/settled_pause.rs::a_wakeup_of_a_settled_session_waits_for_a_person`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/settled_pause.rs::a_scheduled_draft_of_a_settled_session_waits_for_a_person`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/settled_pause.rs::a_notice_to_a_settled_session_waits_for_a_person`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/settled_pause.rs::the_superagent_does_not_reach_a_settled_session`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/settled_pause.rs::nothing_goes_to_the_worker_of_a_settled_session_without_its_queue`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/settled_pause.rs::a_person_resumes_a_settled_child_and_nothing_more`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/actor/settled_pause.rs::a_wakeup_of_a_settled_actor_waits_for_a_person`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/actor/settled_pause.rs::a_notice_to_a_settled_actor_waits_for_a_person`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/actor/settled_pause.rs::the_superagent_does_not_reach_a_settled_actor`
- Verified-by: `test:components/server-runtime/src/server/send_delivery.rs::rollout_drain_current_turn_delivery_options_gate_retained_workers`
- Verified-by: `test:components/server-runtime/src/server/send_delivery.rs::current_turn_options_keep_idle_capabilities_without_a_live_target`
- Verified-by: `test:src/core/core_tests.rs::client_recovery_drafts_require_explicit_individual_delivery`
- Verified-by: `test:web/src/store/queueDelivery.test.ts::native receipt operations coalesce before dispatch and own their deadlines across socket reconnect`
- Verified-by: `test:web/src/desktop/shell/ResilienceSurfaces.test.ts::held native delivery distinguishes receipt observation, refusal and saved-source ownership`

### req-p4ebaq: Pause-before-send and exact draft settlement

The current "Queue & pause drain" / "Send & pause" choice first waits for
authoritative Pause confirmation, then durably enqueues the captured
prompt, without stopping the active turn. Offline, refused or timed-out
Pause must not enqueue or clear content. Capture session, editor/draft
revision, text, attachments and operation identity at activation; asynchronous
acknowledgement cannot erase later typing, a different target or a different
buffer. Keep the editor on failure; after durable transfer only settle the
captured source. Dismissal does not submit. An uncertain receipt is an
observation/reconciliation path, never automatic duplicate send. Keep IME
and held-key ownership before native/menu handlers.

Source: `web/src/store/queueActions.ts`,
`web/src/composer/ComposerOverlays.tsx`,
`web/src/desktop/prompt/usePromptSendController.ts`.

- Verified-by: `test:web/src/durableDelivery.integration.test.ts::failed durable mutation keeps the source editor authoritative`
- Verified-by: `test:web/src/desktop/prompt/promptToolbarPolish.test.ts::click and Mod+Enter share the Desktop delivery choice; scheduled buffers remain save-only`
- Verified-by: `manual:Run just desktop-browser-gate with the pinned browser fixture for delivery and keyboard behavior (parameterized recipe).`
- Verified-by: `manual:Send & pause conformance fixture must show Pause before one enqueue; withheld Pause acknowledgement gives no enqueue and keeps the source editor.`

### req-jw29ch: An unknown Interrupt retains its durable drain fence on rollback

Web no longer offers Interrupt & send, but the target-bound legacy
Controller effect and receipt readers remain. Admission requires the exact
worker/turn, stable operation and supported protocol/delivery controls; write
the durable delivery hold before cancellation, wait for matching turn
settlement, then send one replacement while preserving manual Pause and
other queued items. An ambiguous cancellation or settlement remains
unknown and holds automatic drain across restart. Release requires a person, the
matching operation and a connected idle worker, and never replays the replacement.
An agent or an automation is refused: the hold stays and nothing drains.
No generic Resume clears this safety hold.

A rollback after use must retain the persistent `session_delivery_hold`
reader/dispatch guard (a descendant revert with the bridge, not a binary
ignoring the record); do not erase the hold to make rollback possible.
Receipt lookup and recovery are distinct from sending.

Source: `components/server-runtime/src/server/send_delivery.rs`,
`src/core/hub_queue.rs`, `src/core.rs`.

- Verified-by: `test:src/core/core_tests.rs::interrupt_hold_blocks_drain_and_only_its_owner_can_replace_once`
- Verified-by: `test:src/core/core_tests.rs::interrupt_hold_survives_restore_and_session_deletion_removes_it`
- Verified-by: `test:src/core/core_tests.rs::repeated_interrupt_admission_cannot_cancel_or_drain_again`
- Verified-by: `test:components/server-runtime/src/server/send_delivery.rs::rollout_drain_current_turn_hold_release_still_requires_idle_worker`

### req-k7dm0s: Provider-ended background tasks settle without user action
A background task that the provider runtime ended itself (native time
limit, kill, or a confirmed owner cancellation) must reach a terminal task
status once its target exit is proven, without a human Stop. It stays
active (`stopping`) only while target exit is unproven. A task the
provider already ended must never be sent another native stop.
- Verified-by: manual:claude-code runtime regression tests for deadline, unknown-target and late-confirmation stops (`node --test plugins/claude-code/runtime/tools.test.mjs`)

### req-q7ex3d: Delegated executors route questions to their planner
A session created by delegation with an executor profile must not be able
to put a native question in front of the human. Its question reaches the
planner through the executor contract's `needs_context` report. Removing
a question tool must never turn into a silent empty answer.
- Verified-by: manual:Provider executor-profile tests for claude-code, codex and antigravity question tools

### req-q7ex3e: Tool-permission asks carry their reason
Every tool permission a Provider runtime raises for the human records
which rule decided it and why, in the stored request.
- Verified-by: manual:claude-code runtime decide() reason propagation test

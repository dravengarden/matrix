---
description: Read before changing account preference scopes or writes, Provider account controls, rate limits, logout or host Operator delegation.
---

# Account preferences, controls and Operator delegation

UI-edited per-user state lives in the database; Service-wide authority lives
in the Service config file (see `specs/domains/platform-configuration.md`).

### req-a8k4ma: Closed typed preference scopes

- Preferences are stored per user and scope. Writable scopes: `about`,
  `trash`, `doc_translation`, `superagent`, `context_rollover`, `skills`;
  `delegation` is read-only.
- A scope without defaults is `unknown_scope` on read and
  `invalid_preferences` on write. Unknown fields, including `owner`, are
  rejected.
- `about` accepts only `usage_order`, `machine_order` and
  `usage_top_bar_hidden`; order lists hold at most 256 unique IDs of 1–128
  `[A-Za-z0-9_.:-]` characters, and an empty list restores the default.
- `trash.retention_days` is 1–365 (default 30). Discovery is the static
  `schema()`.

Source: `components/store/src/store/preferences.rs`,
`components/server-runtime/src/server/preferences.rs`.

- Verified-by: `test:components/store/src/store/preferences.rs::closed_schema_rejects_unknown_fields_duplicate_ids_and_unbounded_input`
- Verified-by: `test:components/server-runtime/src/server/preferences.rs::preferences_http_input_rejects_authority_and_unknown_fields`

### req-a8k4mb: Revision CAS with exact-replay receipts

- An update takes the owner's writer row, then looks up the receipt keyed by
  `(owner, operation)`: same request hash replays the stored result; a
  different hash is `operation_reused`.
- A stale `expected_revision` returns a conflict carrying `current` and writes
  nothing; otherwise the revision increments and value plus receipt commit in
  one transaction. Of concurrent writers on one revision, exactly one wins.
- HTTP maps outcomes to 200 `committed`, 409 `revision_conflict` and 503
  `outcome_unknown`.

Source: `components/store/src/store/preferences.rs`.

- Verified-by: `test:components/store/src/store/preferences.rs::sqlite_preferences_survive_reopen_and_serialize_concurrent_writes`
- Verified-by: `test:components/store/src/store/preferences.rs::replaying_a_committed_legacy_operation_succeeds_under_stricter_validation`

### req-a8k4mc: Person-only scopes and session-keyed agent writes

- `delegation`, `skills` and `doc_translation` are person-only: the Agent API
  refuses them with `owner_only_preference`; HTTP refuses non-person callers
  with 403. A `doc_translation` write validates only its patched account and
  Machine references, for a new operation
  ([req-9d4t6f](../doc-translation.md#req-9d4t6f-translation-account-and-machine-selection)).
- Agent operation IDs become `agent-sha256(parent_session, operation)`, and
  the owner is re-checked from the live parent session.
- HTTP writes must carry a `dataset` (body or `x-cowboy-dataset`) matching the
  authenticated account, else 409 `dataset_changed`.
- Commits announce scope and revision only to the affected user.

- Account authority follows the verified `RequestCaller::is_person()` at both
  boundaries. Agent API writes that create an Account, enable it or its
  browser, select a default, mutate shares or links, admit, clear, unblock,
  start login, promote credentials, plan a transition, revoke, log out or
  reset a browser fail with `owner_only_preference`. Equivalent HTTP writes
  including credential submission and both Provider and Plugin auth
  aliases for start, submit, commit and logout return 403 with that code for every
  non-person and for any automation device even with inconsistent caller
  metadata. An owner principal, revision and confirmation flag confer no
  exception. Person writes retain the existing authorization and concurrency
  checks. Reads, ordinary account rename, disabling, blocking, unadmitting,
  retrying stop fences and cancelling or reconciling existing operations
  keep their current permissions, including auth event reads and request
  cancellation through both aliases.

- Verified-by: `test:components/server-accounts/src/server/provider_accounts.rs::http_account_edits_never_accept_authority_or_credentials`
- Verified-by: `test:components/server-agent-api/src/server/agent_api/account_actions.rs::account_action_caller_matrix`
- Verified-by: `test:components/server-agent-api/src/server/agent_api/control_tests.rs::account_control_caller_matrix`
- Verified-by: `test:components/server-auth/src/server/product_auth_api_tests.rs::provider_auth_alias_caller_matrix`
- Verified-by: `test:components/server-accounts/src/server/routes.rs::account_http_caller_matrix`
- Verified-by: `test:components/server/src/session_task_stop_tests.rs::mounted_provider_auth_alias_caller_matrix`

Source: `components/server-agent-api/src/server/agent_api/actions.rs`,
`components/server-runtime/src/server/preferences.rs`.

- Verified-by: `test:components/server-agent-api/src/server/agent_api/actions.rs::skills_scope_refuses_agents_at_both_write_layers`
- Verified-by: `test:components/server-agent-api/src/server/agent_api/actions.rs::document_operation_identity_is_parent_scoped_and_stable`
- Verified-by: `test:components/server-runtime/src/server/preferences.rs::skills_http_is_dataset_bound_person_only_and_migrates_by_group`
- Verified-by: `test:components/server/src/doc_translation_preference_tests.rs::doc_translation_preferences_are_person_only_and_validated`

### req-a8k4md: Retired preference scopes

- `delegation` reads as `{prefer_sol_for_new_sessions:false, retired:true}`
  at its stored revision without rewriting stored bytes. An exact replay of a
  committed operation returns its original result; a new operation is
  `operation_retired` (HTTP 410).
- `subscriptions` is no longer a scope (no defaults, absent from the schema,
  writes invalid); only a legacy read helper serves old Web clients.

Source: `components/store/src/store/preferences.rs`.

- Verified-by: `test:components/server-runtime/src/server/preferences.rs::retired_delegation_http_preserves_envelope_and_replays_only_committed_writes`
- Verified-by: `test:components/store/src/store/preferences.rs::the_retired_subscriptions_scope_stays_readable_read_only`
- Verified-by: `test:components/store/src/store/preferences.rs::the_retired_legacy_label_preference_is_no_scope`

### req-a8k4me: Service admission is Service config

- Antigravity account admission is the Service config key
  `accounts.antigravity_admitted`, changed only through a revision-checked
  config patch and reloaded under the controls writer lock, so no later
  dispatch runs under the old admission.
- Admit/unadmit require the Service owner (`permission_denied`) and apply only
  to Providers that need admission (`action_unsupported`). Named Claude
  accounts support controls without admission.

Source: `components/server-accounts/src/server/provider_accounts/controls/http.rs`.

- Verified-by: `test:components/server-accounts/src/server/provider_accounts/controls/tests.rs::admission_and_account_state_gate_dispatch_and_revival`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/controls/tests.rs::phase3b_named_claude_account_supports_kill_switch_without_service_admission`

### req-a8k4mf: Account states and the kill switch

- Any `AccountState` other than `ok` parks queued prompts and worker
  revivals; `suspended`, `blocked` and `needs_attention` also stop units.
- Backend signals never lower a more severe state or replace an owner block.
- `block` requires `confirm:true`; the `blocked` state and one stop fence per
  account Machine are written durably before any Machine is contacted.
- `clear`/`unblock` require the reviewed `expected_revision`; `clear` on a
  blocked account is `account_blocked_use_unblock`.
- Fence operation IDs derive from `(account, machine, action, revision)`.

Source: `components/store/src/account_controls.rs`,
`components/server-accounts/src/server/provider_accounts/controls.rs`.

- Verified-by: `test:components/store/src/account_controls_tests.rs::owner_actions_follow_the_kill_switch_rules`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/controls/tests.rs::the_kill_switch_fences_durably_before_any_machine`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/controls/tests.rs::a_signal_never_replaces_a_block_written_before_it`

### req-a8k4mn: A refused named Claude account

A named `claude-code` account is held in `verification_required` when a turn or
worker ends with one of these closed signals, never because of text:

- **Sign-in rejected**: ACP `authRequired`, or `errorKind`
  `oauth_org_not_allowed`. The hold ends when the same Machine has completed a
  newer sign-in. No timer, probe or usage read ends it. A late report of a
  replaced sign-in changes nothing.
- **`errorKind` `verification_required` or `account_on_hold`**: only the owner's
  `clear` ends it; a new sign-in does not.
- The same signals count when a worker ends while it starts or restores a
  session, before any turn. A sign-in that neither the turn nor the store
  knows is held as `unknown_login_rejected`, which only `clear` ends.

While held, queued prompts stay in order, steering stays in the queue, side
questions and worker launches are refused, and running turns go on. The hold is
checked again where a prompt, steering or launch is first written to the
Machine: what was never written waits, what was written keeps the ordinary
uncertain-delivery handling.

The Controller acknowledges the worker event that carries a refusal only once
the hold is stored. If it cannot be stored in time, or the Controller stops
first, the Machine reports the event again.

A side question has no turn ending. The worker's fixed sentence that the
provider needs a new sign-in holds the account as a rejected sign-in, at once.
After an ending that may hide a refusal, the account takes no further side
question until a person has cleared one that showed it. Only a person asks one,
one at a time per session and account, at a limited rate per account. The account
is checked again where the question is written to the Machine, and one that
cannot be written is dropped with an error, never sent later
([side questions](../../../docs/side-questions.md)).

A Machine that reads one of these signals from a failed worker start does not
start another worker generation: that would ask the refused account again.
Every other failed start falls back as before.

After release the sessions that existed then each start once, one per account
every 15 seconds, whatever reason their queue shows. This is decided for the
queue and again at the Machine write.

The same spacing, on the same clock, applies after an outage: when the
Controller starts, when a Machine connects, and when sessions that were cut off
from their Machine can go on. Queued prompts, wakeups, scheduled drafts and
completion notices all wait for their session's turn, in their session's order.
A new Controller process does not know what the last one sent, so the first
start waits the full 15 seconds. The account has recovered once no session
waited for a minute; from then on nothing is delayed. Sessions created after
the outage are not delayed either. Other providers are not spaced here.

This spacing is kept in memory, so by itself it sets no limit to what a
Controller starts that crashes again and again. After two unplanned starts
within 10 minutes, the sessions of named Claude accounts start no worker until
the process has run for 10 minutes. That includes the new sessions of agents,
calls, workflows and automations, and every session whose maker is not certain.
Wakeups, scheduled drafts and completion notices do not go to a running worker
either, and no automation starts a run on Claude. What a person or another agent
sends to a running worker goes out, and running turns go on. No worker is
replaced either: reloading a session or clearing its conversation is refused
while its worker runs, and a replacement that is already under way waits, with
the prompts for it. What has to wait
shows why, can be cancelled and waits on after a restart. Afterwards all of it
starts in turn, as after an outage. For a call, neither this time nor the wait
for its turn counts as time to start.

Only a person who is signed in at a browser or an app starts a worker during the
loop: once, with the first prompt that a person sends to a session made by hand.
Without a prompt it does not start, and if its worker ends, the next one waits.
The normal admission of the account applies. A device credential, such as that of
the command line, is no proof, neither for the session nor for the prompt,
because a program can use it too. A person's prompt counts only with the row that it
adds to the queue: one that is refused, or repeats a prompt that is there, changes
nothing.

A start is planned if somebody asked the process before to stop (SIGTERM or
SIGINT). That process writes this down as soon as it is asked. A machine that
went down without that counts only if it happens twice. A loop that has begun
ends only when one process has run for 10 minutes, whatever was planned. The
record, `controller-starts.json` in the data
directory, is not in the Store, which may be what fails. It uses the time since
boot and never the time of day. If it cannot be read or written, the process
starts as one of a loop. Without a record no start has been counted yet.

Used-up quota, a content refusal, HTTP
429, an ambiguous 403 (`authentication_failed`) and unknown errors hold nothing
here. A disabled account that Claude Code reports as `invalid_request` has no
code of its own and is not detected.

One rejected sign-in per account is remembered, because Claude signs in and
runs on the single Machine that host policy pins.

- Verified-by: `test:components/store/src/account_controls/claude_hold.rs::only_closed_codes_hold_the_account`
- Verified-by: `test:components/store/src/account_controls/claude_hold.rs::text_quota_and_unknown_failures_hold_nothing`
- Verified-by: `test:components/machine/src/machine_broker/tests/account_refusal.rs::a_refused_account_is_not_asked_again_by_another_generation`
- Verified-by: `test:components/machine/src/machine_broker/tests/account_refusal.rs::any_other_failed_start_still_falls_back`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::a_rejected_sign_in_holds_the_account_until_the_next_one`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::a_requested_verification_holds_until_a_person_releases_it`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::steering_waits_for_the_hold_in_the_queue`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::a_command_past_the_account_gate_still_waits_for_the_hold`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::a_live_worker_is_not_interrupted_or_asked_aside_while_held`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/aside.rs::a_sign_in_rejected_beside_a_turn_holds_the_account`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/aside.rs::an_unclear_ending_stops_side_questions_until_a_person_cleared_it`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/aside.rs::only_a_person_asks_beside_a_turn`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/aside.rs::one_side_question_runs_per_session_and_account`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/aside.rs::side_questions_pass_the_checks_of_other_sends`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/aside.rs::a_side_question_is_never_repeated_and_starts_no_worker`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/aside.rs::a_question_that_waited_is_checked_again_and_never_sent_later`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/aside.rs::clearing_a_question_frees_its_turn_once_the_worker_confirmed_it`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/aside.rs::a_refused_stop_leaves_the_question_its_turn`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/aside.rs::a_late_confirmation_frees_only_the_question_that_was_cleared`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/aside.rs::a_fenced_plugin_is_sent_no_question_that_waited`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/aside.rs::an_uncertain_question_is_told_and_keeps_its_turn`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/aside.rs::no_question_passes_between_an_ending_and_what_it_says`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/aside.rs::a_question_keeps_its_turn_until_the_hold_is_stored`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/aside.rs::an_account_is_asked_at_a_limited_rate`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::a_refusal_found_on_reconnect_comes_before_waiting_work`
- Verified-by: `test:src/remote_runtime/account_gate.rs::options_wait_with_the_launch_of_a_held_account`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::a_crash_before_the_hold_is_stored_loses_no_refusal`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::a_worker_refused_while_it_starts_holds_the_account`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::released_sessions_start_in_turn_whatever_they_wait_for`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/controls/tests.rs::a_rejected_sign_in_of_unknown_generation_is_held_for_a_person`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/controls/claude_pace.rs::a_released_account_starts_one_session_per_gap`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/controls/claude_pace.rs::a_new_process_starts_one_session_per_gap_and_then_delays_nothing`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::after_an_outage_the_sessions_of_an_account_start_in_turn_crash`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::after_an_outage_the_sessions_of_an_account_start_in_turn_release`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/mod.rs::after_an_outage_the_sessions_of_an_account_start_in_turn_connection`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/crash_loop.rs::a_loop_of_five_crashes_starts_no_more_than_the_first_one_may`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/crash_loop.rs::what_waited_during_a_loop_leaves_once_and_in_turn_afterwards`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/crash_loop.rs::planned_restarts_hold_nothing_back`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/crash_loop.rs::a_clock_that_goes_back_does_not_release_the_brake`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/crash_loop.rs::only_a_session_that_a_person_opens_by_hand_starts_during_a_loop`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/crash_loop.rs::a_refused_or_repeated_prompt_of_a_person_starts_nothing`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/crash_loop.rs::a_new_session_that_waits_leaves_once_or_is_cancelled`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/crash_loop.rs::a_running_worker_is_not_replaced_during_a_loop`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/crash_loop.rs::a_planned_restart_does_not_end_a_loop_early`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/crash_loop.rs::a_call_waits_with_the_worker_of_its_child`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/crash_loop.rs::a_call_that_waits_can_be_cancelled`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/actor/after_restarts.rs::prompts_that_never_left_wait_for_the_end_of_a_crash_loop`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/actor/after_restarts.rs::an_actor_starts_nothing_by_hand_in_a_crash_loop`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/controls/crash_brake.rs::a_record_that_cannot_be_used_brakes`
- Verified-by: `test:components/server/tests/controller_lifecycle.rs::only_a_start_after_a_kill_is_unplanned`
- Verified-by: `test:src/project_placement.rs::controller_rejects_repeated_anthropic_pins_before_rollback`
- Verified-by: `test:src/supervisor.rs::claude_reader_floor_rollback_preserves_host_pin`

### req-a8k4mg: Rate and usage limits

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

### req-a8k4mh: History-preserving logout

- Logout requires `confirm:true`, a `blocked` account and a confirmed stop on
  every Machine (`confirmation_required`, `account_not_blocked`,
  `account_stop_unconfirmed`); HTTP refuses portable scopes.
- One idempotent operation per control revision stays pending while a Machine
  is offline and is delivered once on reconnect. The credential generation is
  cleared; account and history remain.
- Unblocking before delivery cancels unreached Machine targets.

Source: `components/server-accounts/src/server/provider_accounts/controls/logout.rs`,
`components/store/src/account_controls.rs`.

- Verified-by: `test:components/server-accounts/src/server/provider_accounts/controls/tests/logout_tests.rs::logout_after_a_confirmed_kill_switch_keeps_history_and_waits_for_the_machine`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/controls/tests/logout_tests.rs::unblocking_before_the_machine_is_reached_cancels_the_logout`
- Verified-by: `test:components/store/src/account_controls_tests.rs::logout_needs_the_kill_switch_and_is_idempotent_per_revision`

### req-a8k4mj: Host Operator delegation grant (CR-12)

- `cowboy operator enable` writes a `{schema:1, generation}` grant, mode
  0600, in a Service-owned 0700 directory. Missing, linked, hard-linked,
  wrong-schema, permissive or shared-directory grants are refused.
- The socket accepts only the Service UID or root via kernel peer
  credentials (403 otherwise).
- Approvals bind the grant generation and listener lifetime; re-enabling,
  removal or loosened permissions invalidate in-flight approvals forever.
- The actor is `Admin{account:"unix-uid:<uid>"}`; host delegation never
  satisfies a Product login.

Source: `src/local_operator.rs`,
`components/server-auth/src/server/operator_approval.rs`.

- Verified-by: `test:src/local_operator/tests.rs::host_grant_is_explicit_private_revocable_and_epoch_bound`
- Verified-by: `test:src/local_operator/tests.rs::host_policy_refuses_symlinks_hardlinks_wrong_schema_and_shared_directories`
- Verified-by: `test:components/server-auth/src/server/operator_approval/tests/installation.rs::host_installation_uses_the_same_budget_and_cannot_revive_after_revocation`

### req-a8k4mk: Operator Plugin install by exact release

- `cowboy operator install` requires `--version`, `--digest` and
  `--operation-id`; there is no shell command.
- Installation uses the same `OperatorApproval` path as the browser, bound to
  the exact release and target with a 5-minute installation budget (capped
  by a Cardea grant's own expiry).
- Convergence uses a deterministic `<machine>-<plugin>-<version>-converge`
  operation ID and never downgrades. It would skip a Plugin whose Machine
  reports an active session lease, but Machines report zero, so running
  sessions do not hold an upgrade back.

Source: `src/local_operator.rs`, `src/local_operator/converge.rs`,
`docs/agent-driven-plugin-release.md`.

- Verified-by: `test:src/local_operator/tests.rs::install_cli_requires_a_version_digest_and_durable_operation_identity`
- Verified-by: `test:src/local_operator/converge/tests.rs::an_operation_identity_is_stable_and_accepted`
- Verified-by: `test:components/server-auth/src/server/operator_approval/tests/installation.rs::installation_binds_complete_release_target_original_credential_and_budget`

### req-a8k3sq: Operator approvals re-checked on use (CR-12)

- An `OperatorApproval` is neither cloneable nor serializable. Binding it to
  an uninstall or telemetry intent is one-way and kind-specific.
- Each use re-checks budget, Service, request digest and current operator
  (revocation, disable, role, agent parent drift); a failure is sticky. It
  never falls back to auth-off.

Source: `components/server-auth/src/server/operator_approval.rs`.

- Verified-by: `test:components/server-auth/src/server/operator_approval/tests.rs::cookie_revocation_role_changes_and_user_disable_are_rechecked_and_sticky`
- Verified-by: `test:components/server-auth/src/server/operator_approval/tests.rs::authority_binds_the_complete_intent_and_never_falls_back_to_auth_off`

### req-v2p601: Let a person group same-Vendor Identities reversibly

Target `specs/domains/accounts/preferences-and-controls.md`. Add an owner-only
link/unlink preview in Settings → Accounts. Show both handles, Vendor, affected
Credentials and post-change grouping. Require explicit confirmation of one
upstream identity and selected primary. Recheck person, owner, current signed
Vendor, registry membership, lifecycle, source lineage and expected revisions
inside the write. Refuse stale, incomplete, revoked, mixed-owner or cross-Vendor
inputs atomically. Expose at most ask_owner through MCP. Never infer consent
from matching labels, emails, fingerprints, models or quota observations.

Classify grouping as C under req-v2c010 and keep raw facts analytical.
Add identity_links as a presentation overlay in PostgreSQL and SQLite and
`components/store/src/store/copy.rs`. Key by owner_user_id and member Identity ID,
with same-owner and Vendor composite references to identities for member and
primary. Lock involved roots in ID order, compare group revisions, forbid
self-links, chains and cycles. Attach only independent leaves to a root.
Unlink a leaf by deleting its edge. Detach all leaves before changing root.
Advance affected Identity revisions and audit actor, operation ID, before/after
IDs and result in the transaction. Deduplicate retries by owner and operation.
Ignore invalid enrichment and render independent Credentials. Preserve
provider_accounts.entitlement_id, source IDs, Entitlements, quota_pools,
secret material, custody, generation, browser links and Agent slugs.

Group the Account Card by effective primary with distinct Entitlements and
Credential rows, including subscription and API key for one upstream account.
Keep each action keyed to its original Credential. Use confirmed Vendor
badges G for Google, O for OpenAI and A for Anthropic with accessible full
names. Fall back to Vendor text for unmapped values. Keep P4 account refs
stable and expose authorized grouping via Identity links.

- Verified-by: manual:Race link against unlink and revocation on both stores, copy and restart, verify independent sign-in and exact restoration, and deny agent and foreign-owner writes.

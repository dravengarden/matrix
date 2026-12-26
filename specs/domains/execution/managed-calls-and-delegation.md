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

### req-e1000d: Review defaults and temporary call limits

Use risk and effort tiers for automatic selection. Keep existing tier and
round enforcement for other Providers. While the temporary switch is on,
only exact Provider IDs `claude-code`, `codex` and `antigravity` receive
the following exceptions for fresh and continued calls, including Skill
Config routing and both design and implementation reviews.

- Remaining quota percentages never exclude a candidate or lower its preset.
- Accept explicit signed presets across tiers and model families, including
  Fable, without a Fable request check. The caller's own model is an
  ordinary candidate. Ignore review round caps.
- Retain signed preset validation, retirement rules, child pins, account
  permission, availability and all placement restrictions.

Review policy and allowed call targets are separate from model evidence. A stored
reviewer family the current generation no longer signs (Codex `sol`) is
ignored rather than invalidating stored preferences.

Source: `components/server-runtime/src/server/managed_calls/selection.rs`.

- Verified-by: `test:components/server-runtime/src/server/managed_calls/selection.rs::routing_tiers_choose_and_bound_reviewers_within_the_family_lists`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/selection.rs::a_continued_review_round_stays_inside_its_declared_tier`

- Verified-by: manual:Exercise all three Providers offline with 1% remaining, explicit above-tier and same-model presets, Fable and exhausted fresh and continuation budgets. Compare default routing and a non-exempt Provider.

### req-ct2g2g: The caller's own agent is a call target, tried last

A session's own agent family is a default call target that a person can
switch off or pin. Automatic selection orders every other vendor before it,
ahead of tier priority. Settings saved before it was configurable keep it
allowed, also under a policy frozen at admission. Image calls on it require
`self_images`, off by default.

Which agent is a session's own follows the Provider it runs now and is never
stored. A fork, continuation or delegation onto another family carries the
agents its source could call and adds none. A fixed default whose relation to
the session changes is dropped, and so is a grant to use the source's own
account for images.

Source: `components/server-runtime/src/server/agent_tools.rs`.

- Verified-by: `test:components/server-runtime/src/server/agent_tools.rs::calls_are_on_by_default_and_try_other_families_first`
- Verified-by: `test:components/server-runtime/src/server/agent_tools.rs::older_settings_keep_the_own_family_until_a_person_switches_it_off`
- Verified-by: `test:components/server-runtime/src/server/agent_tools.rs::frozen_grants_from_before_the_own_family_was_a_target_still_admit_it`
- Verified-by: `test:components/server-runtime/src/server/agent_tools.rs::a_fork_works_out_its_own_agent_again`
- Verified-by: `test:components/server-runtime/src/server/agent_tools.rs::a_fork_drops_choices_whose_meaning_changed_with_its_family`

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

### req-ce2vpv: A result that may be missing is shown

While a call's result may not have reached the agent and no person has written
to the session since, the session says so. Nothing is sent again.

Source: `components/server-runtime/src/server/managed_calls/notice_delivery/missing_results.rs`.

- Verified-by: `test:components/server-runtime/src/server/managed_calls/notice_delivery/missing_results.rs::an_unconfirmed_result_is_missing_until_a_person_writes`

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

### req-rf7c1d: A child whose call ended before its prompt does not stay starting

When a call ends before its prompt was sent (for example
`configuration_unconfirmed`), the worker of its fresh child is deleted and the
Machine reports nothing more about it. The Controller therefore settles a child
that is still `starting` as `exited`, so that it is not shown as starting for
good and the cleanup of finished children reaches it. A child that crashed keeps
its status and reason; a continued conversation keeps its status.

The same holds for a call that is cancelled, or answered by an identical review,
before it asked for a worker. If a cancelled call may have asked for one, its
child is settled only where the connected Machine shows no worker.

Source: `components/server-runtime/src/server/managed_calls/runner/refused_child.rs`.

- Verified-by: `test:components/server-runtime/src/server/managed_calls/runner/refused_child/tests.rs::a_child_whose_call_ended_does_not_stay_starting`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/runner/refused_child/tests.rs::a_child_that_crashed_keeps_its_reason`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/runner/refused_child/tests.rs::the_child_of_a_review_that_another_one_answered_does_not_stay_starting`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/runner/refused_child/tests.rs::the_child_of_a_review_cancelled_while_it_waited_does_not_stay_starting`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/runner/refused_child/tests.rs::a_cancelled_call_declares_no_unknown_worker_stopped`

### req-w8q3hd: A call that waits says for what

An active call whose agent does not work yet names in its answers and in the web
view what it waits for: the identical earlier review, or the quota group with the
end of its limit. A call whose prompt a quota limit holds is not shown as running.
A call for an explicitly chosen preset whose quota is used up for more than one
hour is refused at once, with that end; nothing is recorded or sent, and no other
model takes its place. This changes no gate and no hold.

Source: `components/server-runtime/src/server/managed_calls/waiting_for.rs`,
`components/server-runtime/src/server/managed_calls/coordinator/quota_refusal.rs`.

- Verified-by: `test:components/server-runtime/src/server/managed_calls/waiting_for/tests.rs::a_call_whose_prompt_waits_for_a_quota_says_so_and_is_not_running`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/waiting_for/tests.rs::a_review_that_an_earlier_one_will_answer_names_it`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/coordinator/quota_refusal/tests.rs::a_chosen_preset_whose_quota_is_used_up_for_hours_is_refused_at_once`

### req-e1000h: Swarm status respects participant visibility

The swarm's actor holds membership and the board. The Controller redacts what
a worker sees of it: a peer's session, worktree and errors, the plan, and tasks
in channels the worker does not see. Stopping or closing is a state transition,
not permission to expose other members' private data.

Source: `components/server-runtime/src/server/swarms.rs`,
`components/server-runtime/src/server/swarms/state.rs`.

- Verified-by: `test:components/server-runtime/src/server/swarms/state.rs::a_worker_sees_no_private_fields_of_its_peers`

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

### req-e1000r: Swarm workers settle as durable subagents

A swarm worker is a durable subagent of its coordinator. The subagent path
admits, prompts, settles, notifies and cleans it up, so its limits and refusals
hold for swarms too. The swarm's actor only asks for a start, a wake or a stop.
A start or wake is a prompt: the Controller tries it once and MUST NOT repeat
it when its outcome is unknown. Req-ab5309 spaces these prompts out.

- One swarm causes at most 200 prompts. Every start or wake counts as two,
  because the notice that the turn ended prompts the coordinator.
- A worker takes at most 30 turns. A swarm has at most 16 live members.
- Only the swarm prompts its workers. The subagent API refuses to.
- Without a Home that runs the `swarm` Pack, Swarm reports itself unavailable.

Source: `contracts/actor-sdk-v1/swarm/swarm.ts`,
`components/server-runtime/src/server/swarms/effects.rs`,
`components/server-runtime/src/server/subagents.rs`.

- Verified-by: `test:components/server-runtime/src/server/home_admission_http/swarm_pack_tests.rs::a_swarm_adds_posts_claims_finishes_and_survives_a_restart`
- Verified-by: `test:contracts/actor-sdk-v1/swarm/swarm.test.ts::members that keep naming each other run out of prompts`
- Verified-by: `test:contracts/actor-sdk-v1/swarm/swarm.test.ts::a prompt with an unknown outcome is not proposed again`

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

### req-cx63rb: Astra effort admission during the temporary exception

Apply the following rule outside the req-e1000d exception. Within that
exception, admit explicitly selected signed Astra efforts above high in
managed calls and agent-created sessions without an approval prompt or
refusal. Keep automatic defaults unchanged under req-cx63ra and req-cx63rc.

Any Astra effort other than `low`, `medium`, `high` or unset is restricted:
it is never chosen automatically, and a review, analysis or agent-created
session naming it is admitted only on an explicit human request or approval
(chat request or approval in the owner turn, or Matrix UI `Allow once`);
otherwise it is refused with `astra_max_approval_required`. Owner reviewer
preferences never bypass the gate.

- Verified-by: test:components/server-runtime/src/server/managed_calls/coordinator/astra_gate.rs::restricted_efforts_cover_everything_above_high
- Verified-by: test:components/server-runtime/src/server/managed_calls/coordinator/astra_gate.rs::classifies_positive_negated_conditional_and_non_max_astra_mentions

- Verified-by: manual:Compare offline admission of explicit Astra above high in calls and session creation with automatic Medium selection on routine work.

### req-cx63rc: Path-derived risk never selects Codex's critical row

In route resolution, Codex automatically selects its `critical` row only for
declared `critical` risk with a category and a non-empty reason. A critical
class derived from `high` or repository paths is capped at `elevated`
for Codex and reported as a hint, while other Providers' classes are
unchanged.

- Verified-by: test:components/server-runtime/src/server/managed_calls/selection/resolve.rs::codex_caps_path_derived_critical_at_elevated

### req-v2p501: Give a concrete Agent a stable owner-scoped slug

Generate `<runtime>-<handle>[-qualifier]` from the signed Backend's Runtime
and the Credential's Identity handle. Use the closed prefixes claude, codex,
pi, antigravity, grok and deepseek. Examples include claude-lark, pi-lark,
codex-pika, pi-pika, pi-mole, antigravity-husky and grok-fox. Treat examples
as names only. Validate schema compatibility independently. Accept lowercase
ASCII alphanumeric handle segments separated by single hyphens. Require owner
resolution of absent or conflicting handles. Reserve @ for Routes.

Keep the existing base slug when adding a sibling. For simultaneous imports
prefer subscription then stable Agent ID. Allow api or sub for distinct access
and review for a distinct restricted tool, Skill or MCP set. Reject duplicate
slugs and model-only variants. Persist references by immutable Agent ID.
A handle edit or regrouping offers an explicit rename with collision preview.
Never regenerate saved slugs on read.

Add nullable text slug, alias_of and model_override to agents in new PostgreSQL
and SQLite migrations with `components/store/src/store/copy.rs` parity. Enforce
unique non-null (owner_user_id, slug) including archives and same-owner target
FK. Keep name for old clients. Mirror the nullable default model ID in the
head from the immutable revision in the same expected-current_revision write.
Read historical model and effort only from that revision. Null inherits.
Changes append a revision while keeping Runtime and account_id fixed.
Classify new fields under req-v2c010. Expose bounded defaults and Route
edits through existing Blueprint and MCP writers with fresh Cardea step-up
for widening or incomparable effects. Keep alias migration server-owned.
Reject pair changes on every update path, including stale clients.

- Verified-by: manual:Round-trip both stores and race duplicate creates, PATCH and Blueprint edits against an upgrade. Check old revisions and slug stability.

### req-v2p502: Preserve aliases and replace Agents explicitly

Run an idempotent owner-local migration after existing generation. Preview
model-named heads by ID and revision, including generated variant_of rows. Group only exact binding, authorization,
placement and configuration matches except model and effort. Create or reuse
one canonical head per group with the owner's selected default. Archive each
superseded head with alias_of pointing directly to that live head. Preserve
old names, IDs, generation keys and revision payloads. Exclude aliases from
pickers and generation. Resolve unique legacy names, IDs and original legacy `(Backend, account, preset)`
selector tuples in `agents::legacy` and startup translation for fresh requests
and delegation, preserving the archived alias's model and effort subject to
current gates without regenerating archived keys. Expose the
canonical ID and alias warning. Refuse ambiguous names, chains, cycles, hidden
or archived targets. Leave unresolved groups on the legacy path with a
migration report. Never follow aliases for pinned revisions or recovery.

Add a person-only Replace Agent action in `web/src/agents/AgentsPage.tsx`.
Preview new Credential and Runtime compatibility, slug, affected aliases,
Folders, Routes and Automations. Apply req-v2c010 to the entire replacement plan. On confirmation serialize with the Hub Folder mutation order, drain earlier Folder write-behind snapshots, compare all input revisions including a durable Folder revision, create a new ID, copy only revalidated settings and move explicitly selected future defaults and Route references atomically (publishing committed Folder defaults to the Hub before releasing that order and rejecting stale subsequent Folder snapshots on both stores). Stage changed Automations for fresh approval. Commit together or return conflict with no writes. Replay by
owner and operation ID returns the same receipt. Keep the original available
to unselected references. Refuse archival while live dependencies remain.
Never redirect an alias across Credentials or mutate session_agents,
binding_snapshots, queued calls or native sessions.

- Verified-by: manual:Replay migration and replacement twice, test calls.start/delegation/Folder migration after restart with an archived nondefault preset, race queued Folder write-behind against replacement, and resume a pinned legacy session under its original account.

### req-v2p503: Resolve role intent separately from Agent identity

Use routes for owner-scoped ordered Agent IDs with optional revision pins,
class and a narrowing overlay. Extend the stored Route with a versioned
overlay and revision checked by every writer. Map @reviewer, @triage and
@coder to reviewer, analyst and implementer respectively. Treat the role
contracts in chg-tn61bc as Role Cards. A Preset supplies model and effort
only. An explicit Agent never falls through to another Agent.

Apply req-e1000d and req-cx63rb to the quota, tier and model checks below.
Exclude agent-ineligible targets under req-ap7s01 and req-4q5fn1 before automatic selection.
Use the single chg-tn61bc resolver. Intersect candidates with role requirements,
risk and family rules, Skill Config priorities, account initiation permission,
availability, quota and placement. Preserve resolver Provider order and use
Route order within each eligible tier. Resolve each field from explicit
override, role tier, Workspace default, Agent default then Backend default.
Validate the final pair against class, override policy and restricted model
gates. Reject forbidden explicit requests. Otherwise choose the first eligible
candidate or return a typed refusal. Require a supported overlay before use.
Record Route revision, reasons and chosen Agent revision at admission.
Recovery through `components/server-runtime/src/server/agents/calls.rs` keeps
matrix_agent_revision and rechecks authority without rerouting.
Keep existing Automation model semantics and legacy non-Route selection.

- Verified-by: manual:Compare single and multi-candidate dispatch, pinned recovery, denied overrides, missing Role Cards and exhausted candidates against resolver receipts.

### req-4q5fn1: Matrix Pi Providers honor owner-gated agent-initiated use

For `matrix-pi` and every Provider beginning with `matrix-pi-`, resolve
`AgentInitiated` admission through `req-ap7s01` using the signed Account method
proof and the owner's stored `agent_initiated_use` preference rather than a
hardcoded Provider-wide block: API-key Accounts default to `deny`, subscription
Accounts (such as `matrix-pi-gemini`) default to `allow`, owner allow/deny
toggles take effect across creation, delegation, managed calls, children,
automations, supply admission, and `GET /api/provider-accounts`, and missing or
contradictory signed method evidence fails closed to `deny`. Exclude Accounts
whose effective policy is `deny` from automatic selection and report their
effective `agent_initiated` eligibility through `agents.list`. Preserve
interactive Web and CLI admission and person-only write enforcement for
`SetAgentInitiatedUse`.

- Verified-by: test:matrix_pi_gemini_subscription_defaults_to_allow_and_honors_live_owner_toggles
- Verified-by: test:matrix_pi_api_key_accounts_default_to_deny_and_honor_owner_allow_toggle

### req-k7m3qv: Named presets and concurrent calls need no Agent setup

When `calls.start` or `sessions.delegate` names a Provider and a signed preset
no Agent covers, register that preset's generated Agent and use it, so an owner
can ask for any effort the Provider ships (for example `astra-6-3-max`) without
creating an Agent first. Refuse instead when the owner archived that Agent,
customized the Provider's default Agent, denied agent-initiated use of the
Account, or when the preset is unsigned or retired.

The Tools setting `calls.max_concurrent` (default 3, 1–16, per agent kind and
per session) bounds the managed calls, reviews included, that a session runs at
once. The concurrency of one on generated Agent revisions is a placeholder:
never apply it as a limit on managed calls.

- Verified-by: test:a_signed_preset_named_first_time_gets_one_generated_agent
- Verified-by: test:an_archived_preset_or_customized_default_is_not_bypassed
- Verified-by: test:delegation_and_calls_accept_a_signed_preset_no_agent_used_yet
- Verified-by: test:generated_agents_leave_call_concurrency_to_tools

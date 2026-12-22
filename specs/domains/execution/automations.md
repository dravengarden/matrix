---
description: Read before changing scheduled run admission, dispatch, stopping or automation recovery.
---

# Scheduled automations

### req-e1000k: Automation scheduler retains recovery when disabled

Disabling scheduling suspends due-slot processing and admitted-run dispatch,
not pending stop fences, stopping-run reconciliation or orphaned-run
recovery. The automation's actor wakes the scheduler at the next slot or
deferred run. Sleep is also bounded by the earliest local retry, with a
30-second maximum. After downtime, missed slots run at most once.

Source: `components/server-runtime/src/server/automations/engine.rs`,
`contracts/actor-sdk-v1/automation/`.

- Verified-by: `test:components/server-runtime/src/server/automations/ledger/tests.rs::missed_slots_run_at_most_once`
- Verified-by: `test:contracts/actor-sdk-v1/automation/automation.test.ts::a wake pokes the host once, and an outdated one does nothing`

### req-jp9xgj: The prompt of a run is sent at most once

A prepared run asks for its prompt as an unverifiable effect. It is
proposed once per run, waits behind other prompts, and checks approval,
placement, Account and quota again before it sends. What it needs is only
in memory. After a restart it is therefore refused, and the scheduler
settles the run without a prompt. An uncertain send is never repeated.

Source: `components/server-runtime/src/server/automations/effects.rs`,
`components/server-runtime/src/server/automations/engine/launch.rs`.

- Verified-by: `test:components/server-runtime/src/server/automations/ledger/tests.rs::a_prompt_is_sent_once_and_never_after_a_restart`

### req-e1000m: Automation admission separates owner approval and execution

Operator mutations and browser approval have distinct authority. Browser
step-up rejects stale sessions, CLI, agent and viewer callers. Run sessions
and seen-state updates are owner scoped; dispatch tokens are single-use.
Phase 1A refuses split placement and detects revoked Machines.

Source: `components/server-runtime/src/server/automations/auth.rs`,
`components/server-runtime/src/server/automations/api.rs`,
`src/worker/execution_launch.rs`.

- Verified-by: `test:components/server-runtime/src/server/automations/tests.rs::browser_step_up_boundary_rejects_cli_stale_sessions_agents_and_viewers`
- Verified-by: `test:components/server-runtime/src/server/automations/tests.rs::automation_run_sessions_and_seen_patches_are_strictly_owner_scoped`
- Verified-by: `test:components/server-runtime/src/server/automations/tests.rs::hub_prompt_fencing_and_single_use_dispatch_tokens_for_automation_runs`
- Verified-by: `test:components/server-runtime/src/server/automations/tests.rs::phase_1a_rejects_split_placement_and_detects_revoked_machines`

### req-e1000n: Stopping retains occupancy

Cancel-previous does not release a slot merely by entering stopping.
Pause preserves the circuit latch and blocks manual run until browser
resume. Keep settlement and subsequent admission separate from the
request to stop.

Source: `contracts/actor-sdk-v1/automation/`,
`components/server-runtime/src/server/automations/engine.rs`.

- Verified-by: `test:contracts/actor-sdk-v1/automation/automation.test.ts::overlap skips, queues one, or cancels the previous run`
- Verified-by: `test:contracts/actor-sdk-v1/automation/automation.test.ts::a pause cancels waiting runs, stops live ones and keeps the circuit latched`

### req-e1000t: Checkpoint uncertainty remains recoverable

A quiet preflight commits its target-owned state checkpoint before
terminal settlement. A lost commit reply enters Settling with retry
backoff; it is not a failed or quiet result. Settling stays visible to
active-run recovery, not the stopping-run scan. Explicit checkpoint
refusal instead fails with unchanged state.

Source: `components/server-runtime/src/server/automations/engine/launch.rs`,
`contracts/actor-sdk-v1/automation/runs.ts`.

### req-rf4at2: Approval and execution enforce the revision binding

For `specs/domains/execution/automations.md`, bind the concrete Agent id and
revision, runtime, Backend, Account, model, effort, tools, MCP bindings,
skills and effective constraints to the approved automation revision via
a canonical side-table digest included in the versioned `definition_digest`.
Keep `canonical_config_json`, placement, preset and `provider_account_id`
legacy-compatible. Legacy digest with absent side row retains old behavior.
Reject missing, inconsistent, unsupported or unenforceable versioned evidence
before approval or execution. Runs, retries and recovery use that pinned
binding before capacity admission and never resolve a live Route or Agent.
For v2, hash the length-framed RFC 8785 snapshot under
`cowboy.automation.binding.v1`. Bind that raw SHA-256 digest after the
legacy ASCII definition digest under `cowboy.automation.rev.v2` using
NUL-terminated domains and unsigned 64-bit big-endian byte lengths.
Encode the result as `v2:sha256:<lowerhex>`. Only accept a matching
legacy launch with explicit named Account and placement, null model,
effort and preset, empty tools, MCP bindings and skills, no extra
constraints or read scopes and calls disabled. Revision
deletion cascades to its side row. Verify every grant including follow-up
promotion and recovery. A refusal must leave other automations schedulable.

The Agent edit that restages an automation is a second commit. Until it is
there, the staged revision is refused and the approved one keeps running.
The next start or edit marks the lost one for the owner to stage again.

- Verified-by: test:components/server-runtime/src/server/automations/ledger/tests.rs::a_refused_grant_neither_runs_nor_starves_the_others
- Verified-by: test:components/server-runtime/src/server/automations/ledger/tests.rs::a_revision_is_staged_approved_and_runs_on_its_schedule
- Verified-by: test:components/server-runtime/src/server/automations/ledger/tests.rs::a_crash_before_the_agent_is_saved_leaves_the_approved_revision_running
- Verified-by: test:components/store/src/store/automations/binding.rs::a_grant_holds_only_for_exactly_what_was_bound
- Verified-by: test:components/wire/src/automations.rs::snapshot_digest_covers_execution_parameters

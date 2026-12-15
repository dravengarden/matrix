# Temporarily relax first-party call limits and reserve Matrix Pi for people

## Goal

Pending P10 Unified Runtime Policy Model consolidation, use one documented
Controller switch scoped to the resolved Provider. Keep the gate implementations
available for rollback. Reserve Matrix Pi for interactive use independently
of that switch. Neither change grants permission to run live probes.

## Delta

### MODIFIED req-e1000d @ sha256:65e23251a9b3: Review defaults and temporary call limits

Use risk and effort tiers for automatic selection. Keep existing tier and
round enforcement for other Providers. While the temporary switch is on,
only exact Provider IDs `claude-code`, `codex` and `antigravity` receive
the following exceptions for fresh and continued calls, including Skill
Config routing and both design and implementation reviews.

- Remaining quota percentages never exclude a candidate or lower its preset.
- Accept explicit signed presets across tiers and model families, including
  Fable, without a Fable request check. Same-model avoidance is an automatic
  preference only. Ignore review round caps.
- Retain signed preset validation, retirement rules, child pins, account
  permission, availability and all placement restrictions.

Review policy and allowed call targets are separate from model evidence. A stored
reviewer family the current generation no longer signs (Codex `sol`) is
ignored rather than invalidating stored preferences.

Source: `components/server-runtime/src/server/managed_calls/selection.rs`.

- Verified-by: `test:components/server-runtime/src/server/managed_calls/selection.rs::routing_tiers_choose_and_bound_reviewers_within_the_family_lists`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/selection.rs::a_continued_review_round_stays_inside_its_declared_tier`

- Verified-by: manual:Exercise all three Providers offline with 1% remaining, explicit above-tier and same-model presets, Fable and exhausted fresh and continuation budgets. Compare default routing and a non-exempt Provider.

### MODIFIED req-cx63rb @ sha256:9e9679187d54: Astra effort admission during the temporary exception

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

### MODIFIED req-v2p503 @ sha256:197b9c97932c: Resolve role intent separately from Agent identity

Use routes for owner-scoped ordered Agent IDs with optional revision pins,
class and a narrowing overlay. Extend the stored Route with a versioned
overlay and revision checked by every writer. Map @reviewer, @triage and
@coder to reviewer, analyst and implementer respectively. Treat the role
contracts in chg-tn61bc as Role Cards. A Preset supplies model and effort
only. An explicit Agent never falls through to another Agent.

Apply req-e1000d and req-cx63rb to the quota, tier and model checks below.
Exclude agent-ineligible targets under req-4q5fn1 before automatic selection.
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

### ADDED req-4q5fn1: Reserve Matrix Pi for interactive use

For `matrix-pi` and every Provider beginning with `matrix-pi-`, deny
`AgentInitiated` with `agent_initiated_use_denied` before creating a session
or dispatching work. This overrides both explicit account allow and the
subscription default in chg-2jrrag. Cover creation, delegation, managed
calls, children and automations. Skip these targets in automatic selection
and report `agent_initiated: false`, `usable: false` and the denial reason
to agents through `agents.list`. Preserve account metadata and interactive
Web and CLI admission. Other Providers retain their account policy.

- Verified-by: manual:Check both caller kinds for bare Matrix Pi and its Anthropic, Gemini, OpenAI and DeepSeek variants, including explicit allow and subscription defaults. Confirm discovery and automatic selection agree and all three first-party subscriptions remain eligible.

## Verification

Use offline fixtures only. Preserve OVH and IPv4 confinement for Claude Code
and Matrix Pi Anthropic, Claude Code machine_native execution, Antigravity
IPv4 and sealed browser requirements, and every host and Machine floor.
Run cargo fmt --all -- --check, just structure-check, just check-compact
and just retained-worker-interface-check in the pinned shell before and
after integrating origin/main. Require a compatible retained interface.

# Model routing: model facts, agent cards, risk classes and a single resolver

## Context

Model choice for managed calls and delegated sessions is spread over five
sources with different shapes, and agents reconcile them by reading prose:

| Source | Content | Shape |
| --- | --- | --- |
| `help:"models"` (`models/summary.md`) | tiers, effective routing, evidence | generated Markdown |
| `models/routing.json` via `calls.capabilities().review_selection` | review/analysis tiers and allow rows | structured |
| Skill Config (`skills` preference scope) | review/delegation defaults, quota policy | structured |
| `prepare-delegation` / `dispatch-plan` skill bodies | "default Sol Medium", "no GPT 6.2 for security topics", "no GPT for UI design", "no Astra/Fable" | prose |
| Repository guidance (`AGENTS.md`/`CLAUDE.md`) | which paths are high risk | prose |

Observed consequences (Workshop Controller ledger, `models/field/2026-11-23.json`,
`docs/review-routing.md`):

1. **Over-provisioning.** 511 of 538 GPT reviews in 14 days ran `astra-max`
   (~93% of GPT managed-call tokens). After the 2026-11-21 fix, Codex
   `routine` and `high` still both resolve to `gpt-6.2-sol:max` (median 3.7M
   tokens/review) while `astra-medium` reviews median 0.3M. The paired pilot
   (4 inputs, 14 serious defects) found Sol Max 12/14 at 12.9M tokens versus
   Sol Medium 9/14 at 4.0M: max effort buys recall, but nothing scopes it to
   the reviews that need it.
2. **Evidence gaps default upward.** `models/catalog.json` cannot rank most
   providers ("candidates do not share enough scored tasks"), and there is no
   Claude Opus High vs Max reviewer arm; the current tables fill the gap with
   the strong tier.
3. **Model facts live in prose.** Behavioural facts such as GPT 6.2
   interrupting security-adjacent tasks are written into skill bodies, so a
   model upgrade silently stales them and the upgrade flow never revisits them.
4. **Risk is not machine-readable.** Project risk paths exist only in prose,
   so the Controller cannot enforce or audit them, and every planner re-derives
   them at token cost.

External practice points the same way: routing on (model × reasoning
strategy) pairs with a cost/quality table (RTR, WWW '26), reasoning effort as
a dated model-specific contract whose omission semantics differ per model
("The Price of Thinking", 2026), diminishing and sometimes negative returns
from maximal thinking (ACL 2026 Findings "When More Thinking Hurts"), adaptive
thinking where effort is a soft ceiling and the model already scales thinking
per step (Claude adaptive thinking; Opus 5.5 defaults to `medium`), A2A 1.0
AgentCard/AgentSkill as the role-description shape, OpenRouter/models.dev as
the model-fact catalogue shape (`supported_efforts`, `default_effort`,
pricing), and route receipts recording how much compute a route received.

## Options & Trade-offs

1. **Keep per-skill prose, tune the numbers.** Cheapest change, but every
   planner still re-derives routing, facts still stale on upgrade, and nothing
   is enforced. Rejected.
2. **Let agents read cards and decide.** Cards alone move the facts into data,
   but each agent still spends context reading them and reaches different
   answers. Rejected as the primary path; cards remain readable on demand.
3. **Cards as facts + one Controller resolver + repository risk profile
   (chosen).** Agents declare intent (role, risk, paths, traits); the
   Controller resolves a binding from versioned data and returns a ~200-byte
   answer with its reasons and escalation path. Costs: a new resolver module,
   one new file format, ledger receipt rows. Gains: deterministic choice,
   enforcement, auditability, near-zero agent tokens, and a feedback loop.
4. **Learned/online router (RouteLLM/RTR-style classifier).** Premature: the
   ledger does not yet record outcome quality per route. Receipts from option
   3 are the prerequisite dataset; revisit later.

## Decision & Invariants

### Data layers

| Layer | Location | Owner | Contains |
| --- | --- | --- | --- |
| Executable presets | `plugins/<provider>/provider.json` (existing, signed) | `/matrix:upgrade` | sole authority for what can run |
| Model facts | `models/models.json` (model-keyed, one file) | `model-intel` refresh in the upgrade flow | verified facts only |
| Agent cards | `models/agents/<role>.json` | reviewed by hand | role contracts |
| Evidence + routing table | `models/catalog.json`, `models/routing.json` (existing) | `model-intel` | judgements, per-class rows |
| Project risk profile | `.matrix/risk.toml` in the target repository | the project | classes and traits by path |

**Model facts** are keyed by model, not by provider, so one model sold
through two Providers is described once: `id`, `vendor`, `family`, `released`,
`context_window`, native `efforts[]`, `default_effort` and observed omission
semantics, `adaptive_thinking`, `effort_change_keeps_prefix_cache` (evidence
reference), `behaviours[]` (named, evidence-referenced, e.g.
`security_topic_interruptions`), `verified_at`, `source`. Per-Provider facts
(`billing`: `subscription_quota` | `api`, relative quota) sit under
`offered_by.<provider>`. The file holds no tiers or recommendations and
replaces the descriptive fields of `models/targets.toml`. Validation is
inverted: every signed preset and every routing candidate must resolve to a
model-facts entry (floating aliases such as `opus` resolve through the
Provider's current mapping; presets without a model or effort, such as
`orchestrator-neon` or `grok-high`, resolve through an explicit alias entry),
while native efforts without a signed preset are allowed. The check runs in
`score.ts --audit`, wired into the `provider-runtime-scripts` recipe.

**Agent card** (A2A 1.0 `AgentSkill`-shaped so it can later be published):
`id`, `description`, `version`, `purposes` (call purposes or `delegate`),
`skills[]` (`id`, `name`, `description`, `tags`, `examples`), `requires`
(capabilities/traits), `avoid` (model-fact behaviours, vendors or traits that
disqualify a binding, e.g. trait `ui_design` avoids vendor `openai`; trait
`security` avoids models with `security_topic_interruptions`),
`default_class`, `outcome` (what counts as success for receipts, below) and
the output-contract reference. Cards never name a model or preset. Initial
roles: `reviewer`, `design-reviewer`, `analyst`, `context-asker`,
`implementer`, `explorer`, `ui-designer`.

### Risk classes

| Class | Meaning | Ceiling |
| --- | --- | --- |
| `routine` | default | the routing table's `routine` row per role and Provider |
| `elevated` | hard or sensitive but recoverable | the `elevated` row |
| `critical` | one of three categories, with a concrete `reason` | the `critical` row |

Ceilings are explicit per-class rows in `models/routing.json`, matched by
resolved model and effort as today, never by the literal effort string: a
Provider whose only preset is `deepseek-flash-max`, or `luna-6-max` as a cheap
`context_ask` fallback, stays valid in `routine` because its row lists it.
The table must not list a Provider's strongest compute step (for example
`gpt-6.2-sol:max`, `opus:max`, `gemini-4-neon:xhigh`) below `critical` once
the pilots in Migration step 4 have set the replacement rows.

Critical categories:

- `security_compromise`: a defect could let an attacker take over a system or
  account, or expose credentials or another tenant's or account's data
  (authn/authz, isolation, firewall/TUN/proxy, crypto, sandbox enforcement,
  secret handling).
- `irreversible_destruction`: data loss or corruption that cannot be undone,
  including silent durable-state corruption likely to outlive backup
  retention, destructive migrations and deletions, and unbounded paid spend.
- `blast_radius`: a breaking or incompatible change that can take down many
  hosts, services or users at once with severe harm: fleet-wide deployment
  transactions, rollback and health gates, incompatible wire/schema/registry
  contract changes. Additive optional fields and metadata edits in shared
  schemas are `elevated`, not `critical`.

### Authorization

Stronger-than-ceiling bindings are authorized only through server-verified
channels that exist today: the authoritative owner prompt and owner
preferences inspected by the Astra/Fable gates, and `ask:true` UI approval
where the call path supports it. There is no caller-attested
`user_explicit` field. Fable stays explicit-prompt-only (no `ask:true`).
`sessions.delegate` has no approval queue: it accepts a stronger-than-ceiling
preset only when the owner prompt or owner preferences name it; otherwise it
is refused with `preset_outside_class` and the planner asks the user.

### Resolver

One Controller module `selection::resolve` serves `calls.start` without a
named preset, `sessions.delegate` without a named preset, and the read-only
`models.resolve` preview. Ordered pipeline:

1. Session Tools gates: `CallsPolicy.enabled`, fixed `CallsPolicy.default`,
   opt-in `CallsPolicy.targets`, `ReviewPreferences` family filters.
2. Continuations keep the child's preset (existing lock), checked only against
   the class ceiling of the new round.
3. Caller same-model exclusion for second-opinion purposes and
   `avoid_same_family` for analysis (caller identity comes from the session,
   not the intent).
4. Class = max(declared risk, profile match); a declared class never lowers.
5. Candidate filter: agent-card `requires`/`avoid` against model facts, plus
   availability and fresh quota.
6. Provider order comes from Skill Config (cross-provider priorities,
   `quota_conserve_tiers` below the threshold, delegation `executors`). For
   each Provider in that order the routing table supplies the row for
   (role, class); delegation complexity (`simple`/`standard`/`complex`)
   selects within the row, and the class ceiling caps the result.
7. First runnable candidate wins; none → a typed refusal naming the blocking
   step, never a silent stronger fallback.

`intent`: `role`, optional `risk` + `category` + `reason`, `root` +
`base` (or workspace), optional `paths`, `traits`, Provider preference.
`Resolution`: binding (`provider/preset`, resolved model and effort), `class`,
`why[]`, `escalate_to`, `escalate_when[]`, `estimate` when measured,
`profile` status, input revisions. `models.resolve` accepts a list of intents
sharing one root/base so a multi-task plan costs one Machine round trip.

`sessions.delegate` keeps its synchronous preparation boundary: flags,
prompt contract, write gate and spawn checks run before admission with the
resolved Provider family fixed by the policy and profile; quota-dependent
selection within that family runs after `admit_agent_operation`, and receipt
replay returns the originally resolved binding.

Review round budgets: `routine` and `elevated` keep the routine budget
(1 per task); `critical` keeps today's high budget (3 per task/child).

### Project risk profile

`.matrix/risk.toml` maps path globs to a class and traits; it never names
models and can only raise a class. The Controller cannot read target
worktrees, so a new versioned Machine execution action
(`InspectRiskProfile`) returns, for a root and base: the parsed profile at
base and at head (the stricter applies when the change edits it) and, when a
base is given, the changed paths from `git diff` on the Machine. Caller
`paths` are unioned with derived paths, never substituted, so omitting
`paths` cannot bypass elevation. Delegations without a base apply the profile
to `owns` paths and again to the delivered diff at post-delivery review. The
Machine rejects symlinks and oversize files and matches globs without
backtracking. Fallbacks: profile absent → no change; parse error → class at
least `elevated` with `profile: invalid`; Machine too old or unreachable →
caller class only with `profile: unavailable` in the Resolution and receipt.

### Receipts and escalation

- `models.resolve` is side-effect free (no ledger row, no receipt id) and is
  listed in `READ_OPERATIONS` and the `models` automation scope.
- Admitted `calls.start` and `sessions.delegate` executions write one receipt
  keyed by `call_id` or delegated session id: intent, pipeline step results,
  binding, class, input revisions, profile status. Receipt tables are
  registered in `store/copy.rs`.
- Escalation is an explicit new request carrying optional
  `escalated_from` (call or session id) and `escalation_trigger`
  (`verify_failed_repeat` | `blocked` | `review_conflict` |
  `low_confidence`), so `model-intel` can link attempts.
- Escalation raises effort within the family first; when the next step
  exceeds the class ceiling, it moves to another family at the same class;
  when none remains, it returns to the planner, which may ask the user.
- Outcome per role is defined by its agent card (delegation: STATUS done with
  passing gates; review: completed with a result, never judged by verdict or
  findings count). `model-intel` reports sweet-spot success and escalation
  rates from receipts as field data, separate from benchmark scores.

### MCP surface

Cards are on-demand reading under the existing scope:
`help:"models.facts.<model>"`, `help:"models.agents.<role>"`.
`calls.capabilities()` routing projections (`auto_routing`, `auto_eligible`,
`review_candidates`) are derived from the same resolver and trimmed to
pointers once skills migrate, so the two never disagree and the capabilities
payload shrinks.

### Refresh through the upgrade flow

`/matrix:upgrade` owns model-fact refresh; `model-intel` owns evidence and the
summary. A Provider upgrade (or the daily audit reporting drift) runs:

1. **Inventory:** read the new runtime's native model catalogue and ACP config
   options; regenerate the affected `models/models.json` entries and diff them.
2. **Evidence:** collect only for the current generation of each family (the
   curated set below plus newly offered successors); never benchmark, pilot or
   score a superseded generation. Benchmarks need at least two independent
   lineages (existing `methodology.toml`). Community and user reports
   (forums, issue trackers, practitioner write-ups) are a separate qualitative
   axis: a claim becomes a model-fact `behaviour` only when at least three
   independent sources agree, or one source agrees with Matrix's own receipts
   or ledger; it is never scored. Disagreements stay in `models/report.md`.
3. **Guide for agents:** `models/summary.md` becomes a decision guide, not a
   score dump: per role and class the sweet-spot binding, escalation target and
   triggers, `avoid` facts, confidence and evidence age, within a fixed byte
   budget (target ≤2 KiB). Scores and sources stay in `catalog.json` and
   `report.md`.
4. **Prune:** propose the curated set below and remove everything else.

### Curated preset set

A Provider exposes only presets that earn their place, to cut picker and
routing noise. A preset stays when at least one holds: it is the Provider
default; a routing-table row or escalation path targets it; receipts or the
ledger show use above a small threshold in the last 30 days; the user pinned
it (`keep` list in the delegation Skill Config).

Prune candidates also include, regardless of the rules above: models absent
from the native catalogue or announced as retired; every generation older
than the newest one Matrix runs in that family (for example anything before
Opus 5.5 or GPT-6.2 Sol), removed in the same upgrade that verifies the
successor runs, without waiting for its provisional window (which only delays
tier ranking); effort steps no routing row
uses; and cross-vendor models resold inside another vendor's subscription with
lower quota than the vendor's own Provider (for example Claude or GPT models in
the Antigravity/Gemini Ultra subscription while `claude-code`/`codex` exist).

The upgrade presents the prune list with its evidence (usage, quota, routing
references) and removes presets only in a signed plugin release after the
user approves. Pruning never deletes Catalog history, never breaks a running
session (session drift keeps its pinned preset until it ends), drops pruned
targets from scoring and the summary, and `score.ts --audit` fails when
routing rows, agent cards, Skill Config defaults or skill bodies still name a
removed preset or model.

### Invariants

1. Agents never need to read cards to choose a model.
2. Stronger-than-ceiling bindings come only from `critical` with a category
   and reason, or from server-verified owner authorization.
3. Undecided evidence resolves to the role's sweet-spot row, not the strong
   tier.
4. Profiles and agent cards never name models or presets; a model generation
   change touches `models/models.json`, `routing.json` and plugin presets only.
5. The resolver never silently falls back to a stronger binding.

## Migration / Compatibility

1. **Release N (wire tolerance, no behaviour change):** `CallInput` and
   `Delegate` accept and ignore-or-map the new optional fields (`role`,
   `category`, `paths`, `traits`, `escalated_from`, `escalation_trigger`),
   `risk: "elevated" | "critical"`, and an omitted delegate preset;
   `calls.capabilities()` advertises `routing_resolver: 1`. Skills emit the
   new fields only when that flag is present, so rolling the Controller back
   to N is safe; rollback below N is safe because skills stop emitting.
2. **Release N+1 (shadow):** model facts, agent cards, `models.resolve`,
   `InspectRiskProfile` behind a Machine contract version gate, and receipts
   recorded beside the existing selection without changing it. Seven days of
   shadow receipts are compared with live selections on Workshop.
3. **Release N+2 (resolve):** `calls.start` and `sessions.delegate` use the
   resolver when no preset is named; delegation/review skills shrink to
   "declare role, risk and root/base; use the resolution; state why".
   `risk:"high"` stays accepted: with a critical `category` it maps to
   `critical`, otherwise to `elevated` with a deprecation note.
4. **Initial rows (best judgement, owner-approved 2026-12-10):** ceilings are
   enforced from Release N+2 without waiting for pilots, starting from these
   rows; Skill Config defaults (`ReviewSkillConfig` routine tier,
   `DelegationSkillConfig` executors) move with them.

   | Provider | routine | elevated | critical |
   | --- | --- | --- | --- |
   | codex review | `sol-6-2-high` | `sol-6-2-xhigh` | `sol-6-2-max` |
   | codex delegate | `sol-6-2-medium` | `sol-6-2-high` | `sol-6-2-max` |
   | claude-code review | `opus-high` | `opus-high` | `opus-max` |
   | antigravity review | `gemini-neon-high` | `gemini-neon-high` | `gemini-neon-xhigh` |

   Basis: a 2026-12-10 unadjudicated replay
   (`models/pilots/2026-12-10-sol-high-arm.json`) where Sol High used ~1.0M
   tokens per review versus a 3.7M Sol Max field median and still reported
   6 of Sol Max's 11 high/critical counts; Opus 5.5 defaults to `medium` and
   adapts thinking per step. These rows are revisited by periodic tracking
   (step 7), not by blocking pilots.
5. **Curated set:** the first pass runs with N+1 and prunes only after user
   approval; expected first candidates are Antigravity `claude-opus-high` and
   `claude-sonnet-high`, Codex `luna-6-max` (GPT-6 generation; its current
   use as a cheap fallback must move to a current-generation preset first),
   unused effort steps, and superseded-generation targets and observations in
   `models/`.
6. **Outside Matrix:** Columbus `CLAUDE.md` review policy and Workshop global
   guidance adopt the three classes, and Columbus gains a `.matrix/risk.toml`.
7. **Periodic tracking:** the daily `model-intel` audit reports, per Provider,
   role and class, receipt-based escalation rate, first-pass delegation success
   and review cost; a monthly refresh (or any Provider upgrade) re-runs a small
   blind-adjudicated replay of current-generation arms only (deferred: Sol High
   vs Max adjudication of the 2026-12-10 inputs, Opus 5.5 High vs Max) and
   proposes row changes when escalation rates or adjudicated recall move.

## Delta

### ADDED req-mr7pqd: Model facts are model-keyed and verified

`models/models.json` holds one verified fact entry per model (vendor, efforts,
default-effort and omission semantics, adaptive thinking, evidence-referenced
behaviours, per-Provider billing, `verified_at`, source) and no tiers or
recommendations; every signed preset and routing candidate resolves to an
entry, and signed presets stay the only authority for what can run.

- Verified-by: check:provider-runtime-scripts

### ADDED req-kc4rzt: Agent cards describe fixed roles without naming models

Agent cards under `models/agents/` use the A2A `AgentSkill` shape, declare
purposes, requirements, avoided behaviours/traits, default class and
escalation, and never name a model or preset.

- Verified-by: check:provider-runtime-scripts

### ADDED req-rk3cqs: Three risk classes cap bindings

Resolution assigns `routine`, `elevated` or `critical`, each capped by an
explicit per-class routing-table row; a binding above the ceiling is allowed
only for `critical` with one of `security_compromise`,
`irreversible_destruction` or `blast_radius` and a reason, or through
server-verified owner authorization; otherwise it is refused with
`preset_outside_class`.

- Verified-by: test:components/server-runtime/src/server/managed_calls/selection/resolve.rs::above_ceiling_requires_critical_or_owner

### ADDED req-rs7dtm: One resolver chooses bindings for calls and delegation

Calls and delegated sessions without a named preset, and the side-effect-free
`models.resolve` preview, use the same ordered pipeline (Tools gates,
continuation lock, same-model exclusion, class, fact filters, Skill Config
provider order, per-class rows), returning binding, class, reasons, escalation
target and triggers, an estimate when measured and input revisions; undecided
evidence resolves to the role's sweet-spot row and no step silently falls back
to a stronger binding.

- Verified-by: test:components/server-runtime/src/server/managed_calls/selection/resolve.rs::preview_matches_call_resolution

### ADDED req-pf2rsk: Project risk profiles can only raise risk

A repository's `.matrix/risk.toml` maps path globs to classes and traits, is
read on the Machine at base and head (the stricter applies), is matched
against caller paths unioned with Machine-derived changed paths, never names
models, never lowers a class, and reports `invalid` (at least `elevated`) or
`unavailable` instead of silently passing.

- Verified-by: test:components/server-runtime/src/server/managed_calls/selection/resolve.rs::profile_edit_in_change_uses_stricter

### ADDED req-rc9rcp: Every admitted execution leaves a route receipt

Each admitted call or delegation records one receipt (intent, pipeline
results, binding, class, input revisions, profile status, optional
`escalated_from` and `escalation_trigger`), previews record nothing, and
`model-intel` reports sweet-spot success and escalation rates from receipts
separately from benchmark evidence.

- Verified-by: test:components/server-runtime/src/server/managed_calls/selection/resolve.rs::resolution_writes_receipt

### ADDED req-wg5rfs: The upgrade flow refreshes model facts and the agent guide

A Provider upgrade regenerates its model facts from the native catalogue, collects
evidence only for current models, admits a community behaviour claim only with
three independent agreeing sources or one source plus Matrix's own ledger,
and regenerates a budgeted decision-guide summary (sweet spot, escalation,
avoid facts, confidence, evidence age) for agents.

- Verified-by: check:provider-runtime-scripts

### ADDED req-pr8nsq: Providers expose only a curated preset set

Each upgrade keeps only the newest generation per model family and removes
older generations as soon as the successor is verified; presets that are not
the default, not referenced by routing or escalation, not used in the last 30
days and not pinned by the user, plus retired, superseded,
unused-effort and lower-quota cross-vendor presets, are proposed for removal
with evidence and removed only in a user-approved signed release; no running
session breaks, Catalog history is kept, and a check rejects any remaining
reference to a removed preset or model.

- Verified-by: check:provider-runtime-scripts

## Verification

- Verified-by: check:check-compact
- Verified-by: manual:Release N+1 shadow receipts compared with live selections on Workshop for 7 days before Release N+2

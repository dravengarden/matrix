# P5 Stable Agent names and Routes

## Goal

Let an owner upgrade models without changing references and switch accounts
without silently changing the execution identity of a saved Agent. Build on
the P1 Identity reader (req-v2e001) and P4 Cards (req-v2q004). Keep Runtime
packaging, credential custody, Machine selection and model evidence outside P5.

At dfa9616ce, `components/store/src/store/reader_floor.rs` separates AgentRevision
(runtime, backend_id, account_id, model, effort) from Route (role, class,
agent_ids, pins). `components/server-runtime/src/server/agents.rs` exposes
/api/agents and PATCH /api/agents/{id}. Change the existing writers, including
Blueprint and generated heads in `components/store/src/store/agents.rs`.
This replaces the mutable-account choice in chg-dn35k8 for future edits.

## Delta

### ADDED req-v2p501: Give a concrete Agent a stable owner-scoped slug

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

### ADDED req-v2p502: Preserve aliases and replace Agents explicitly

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

### ADDED req-v2p503: Resolve role intent separately from Agent identity

Use routes for owner-scoped ordered Agent IDs with optional revision pins,
class and a narrowing overlay. Extend the stored Route with a versioned
overlay and revision checked by every writer. Map @reviewer, @triage and
@coder to reviewer, analyst and implementer respectively. Treat the role
contracts in chg-tn61bc as Role Cards. A Preset supplies model and effort
only. An explicit Agent never falls through to another Agent.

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

## Verification

Exercise UI and API with two owners, an old Web client and an in-flight call.
Ship readers before writers. Agent slug/alias changes retain Class A rollback
with compatible revision payloads and legacy references. Classify Route
narrowing overlay enforcement as Class B: persist an incompatible schema
version or admission fence for restricted Routes and block downgrade unless
the prior reader preserves or refuses those restrictions. Disable new edits
before reverting to a writer that permits rebinding. Require parity of live
workers, keepers, credential generations and MCP plans across Controller
restart and Web reload.

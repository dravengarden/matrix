# Agents switch-over: Agent records, legacy translation, Agent-first UI and MCP

## Goal

Ship Migration steps 2 and 4 of the approved architecture `chg-dn35k8` in one
change, on top of the reader floor `chg-gey2h1` (R2) and the caller write
scope `chg-zq1ncj` (R1), so the owner picks an **Agent** (runtime + backend +
account + default model/effort) instead of a Provider plus an account. Owner
decisions (2026-12-13): no shadow observation period (Migration step 3 is
replaced by the deterministic conformance tests below); urgency over phasing.

Out of scope here: harness package consolidation (step 5), Routes for reviews
and delegation beyond translating today's preferences (later change), Browser
records (step 6), cleanup (step 7).

## Decisions

### Anthropic identity pin (chg-dn35k8 Decision 0)

0. Every new path resolves an Agent to a concrete binding and then runs
   today's placement, custody and gate checks unchanged; an Agent can never
   widen them. An Agent bound to a `claude-code` Anthropic subscription or to
   `matrix-pi-anthropic` resolves only to its host-pinned Machine and fails
   closed without a pin. Tests prove this for every new entry point (session
   create, Replace/Fork, automation staging, delegation, managed calls, MCP).

### Data (step 2)

1. **Writers for the R2 tables.** The store gains writers for Account
   metadata, Agents with immutable revisions, and binding snapshots, in both
   PostgreSQL and SQLite with `store/copy.rs` parity, using the schema R2
   shipped (no new columns unless R2 lacks one; any addition is additive).
2. **Account metadata backfill.** On Controller start, for every existing
   account row with no metadata, write `vendor`, `kind`, `credential_schema`
   and `custody` derived from its Provider's signed manifest method (the R2
   readers already know this mapping); ids never change, no merges. Retired
   card-family `default` rows are skipped (history only). Idempotent.
3. **Generated Agents.** Once per owner, generate one Agent per distinct
   `(provider, account, preset)` combination referenced by: existing sessions'
   current bindings, folder defaults, automations, cron, Skill Config delegation
   and review preferences, and Tools target restrictions. Account resolution
   for references without an account uses today's rule including shared-scope
   defaults. Names follow `chg-dn35k8` (`codex`, then `codex-<preset>`, then a
   numeric suffix), unique per owner. References that do not map to exactly one
   Agent are listed in a migration report shown to the owner and keep working
   through the legacy path. Generation never creates or widens an Account.
4. **Legacy projection.** Every new session, call and automation revision
   created through an Agent also writes today's legacy fields
   (`provider_id`, `provider_account_id`, preset, automation revision fields)
   so older readers and rollback keep working (`chg-dn35k8` Migration step 4).

### Owner surfaces (step 4)

5. **Agents page** (primary navigation): list, create, edit, duplicate,
   archive. Create = Runtime → compatible Account (only accounts whose
   credential schema the Backend accepts) → model/effort → name. Editing an
   Agent's account or model creates a new revision; running sessions keep their
   snapshot (`chg-dn35k8` Decision 16) and show "Agent changed" with Switch at
   next turn (where `chg-y04py9` admits it) or Continue in a new session.
   Agent mutations are person-only (R1 rule).
6. **New session**: folder (fills its default Agent) → Agent → optional
   effort/model override within the Agent's policy → Start. No account picker.
7. **Replace / Fork dialog**: the Installation + Subscription pair is
   replaced by an Agent picker (plus Project and Inherit settings as today).
   The interim account preselect stays as the fallback for the legacy path.
8. **Folder defaults** store a default Agent; existing folder defaults are
   translated by Decision 3.
9. **Automations**: staging picks an Agent; approval binds the binding
   snapshot per `chg-dn35k8` Decision 17 (R2 already enforces snapshot reads).
   Agent edits stage binding-only revisions; the Agent edit dialog, when
   stepped up, offers to approve them in the same confirmation.

Implementation note for Decision 9 (R2 req-rf4at2). Automations use the runtime default model. Their immutable placement-specific Agent projection keeps the source identity and revision, runtime, Backend, Account and R2-enforceable tools, MCP bindings and skills (currently empty), with model, effort and preset null. Only changes to those binding fields stage pending revisions for approval. Model and effort edits leave automation revisions unchanged.

### Agent surfaces (MCP)

10. Reads: `agents.list`, `agents.get` (no credentials). Execution:
    `sessions.create({agent, overrides?})`, `sessions.delegate({agent})`,
    `calls.start({agent})`; per-call overrides only narrow (`chg-dn35k8`
    Decision 34). Legacy `provider` / `provider_account_id` / `preset` inputs
    keep working through a read-only lookup over existing Agents
    (`agent_not_found`, `ambiguous_legacy_target`) with a deprecation notice.
    Agent create/update/archive from MCP is refused (person-only).

### Conformance instead of shadow

11. A deterministic conformance suite resolves every legacy reference kind
    (sessions, folders, automations, cron, Skill Config, Tools targets, MCP
    legacy inputs, image calls, continuations) both ways — legacy resolver and
    Agent resolver — and requires identical concrete bindings (account,
    runtime, Machine placement, model, effort, gates). It runs in the gate and
    once against a copy of the Workshop production store before the switch
    release is activated; any mismatch blocks activation.

Implementation note for Decision 11. The store check covers live legacy sessions,
untrashed folder defaults, active revisions of enabled automations and cron,
Skill Config, Tools targets and new MCP requests using distinct current selectors.
Deleted accounts, retired card defaults, closed or trashed sessions and completed
call receipts do not supply launch targets. The gate exercises image and
continuation inputs synthetically. Retired folder presets remain visible in the
migration report and must be refused by both paths.

## Delta

### ADDED req-ag9w01: Agents are named bindings resolved through unchanged checks

In `specs/domains/accounts/provider-accounts-and-isolation.md`: an Agent is
an owner-named, revisioned binding of runtime, backend, account, model and
effort; every execution through an Agent resolves to a concrete binding that
passes today's placement, custody, Anthropic pin and gate checks unchanged,
and writes the legacy projection. Agent mutations are person-only.

- Verified-by: manual:planned — test:components/store/src/store/agents.rs::agent_revisions_are_immutable_and_owner_scoped
- Verified-by: manual:planned — test:components/server-runtime/src/server/agents_tests.rs::anthropic_agent_resolves_only_to_pinned_machine_on_every_entry_point
- Verified-by: manual:planned — test:components/server-agent-api/src/server/agent_api/control_tests.rs::agent_mutations_are_person_only

### ADDED req-ag9w02: Legacy references translate to Agents deterministically

In `specs/domains/accounts/provider-accounts-and-isolation.md`: account
metadata is backfilled without changing ids; one Agent is generated per
distinct referenced (provider, account, preset); unresolved references are
reported and keep the legacy path; the conformance suite proves identical
bindings for every reference kind.

- Verified-by: manual:planned — test:components/server-runtime/src/server/agents_tests.rs::generated_agents_are_unique_idempotent_and_never_widen_accounts
- Verified-by: manual:planned — test:components/server-runtime/src/server/agents_conformance.rs::legacy_and_agent_resolution_match_for_every_reference_kind

### ADDED req-ag9w03: Owners start and switch sessions by Agent

In `specs/ui/web/desktop-cockpit-and-shortcuts.md`:
New session, Replace and Fork pick an Agent instead of a Provider and an
account; the Agents page creates, edits, duplicates and archives Agents;
running sessions keep their snapshot and offer switch or continue on Agent
change.

- Verified-by: manual:planned — test:web/src/agents/AgentPicker.test.tsx::new_session_and_replace_pick_agents_without_account_picker

## Verification

- Verified-by: manual:conformance run against a copy of the Workshop store with zero mismatches before activation
- Verified-by: check:check-compact

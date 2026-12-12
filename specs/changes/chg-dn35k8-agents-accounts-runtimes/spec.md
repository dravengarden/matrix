# Agents, accounts and runtimes: one named execution identity for every path

## Context

Owner request (2026-12-12): the sign-in and account experience is awkward;
redesign accounts, agent runtimes, the named binding between them, sessions,
and the targets of automations, cron, delegation and reviews from a global
view, including the Matrix MCP surface. Three independent proposals (Claude
Opus, GPT Astra 6.3 High, Gemini 4 Neon) converged on the model below; the
owner decided the open points on 2026-12-12.

### What is wrong today (origin/main 7bbbdcb6a)

| Problem | Where |
|---|---|
| Accounts belong to one `provider_id`; defaults are per provider (`Registry.defaults`), so one shared credential needs a default per scope member and the UI fans `set_default` out | `components/store/src/store/provider_accounts.rs:24-58,409-434`; `web/src/SubscriptionManagement.tsx:312-329` |
| Provider packages conflate harness and vendor (`claude-deepseek`, `codex-deepseek`, `matrix-pi-openai/deepseek/gemini`); every shared component release bumps ten packages | `plugins/*`; `components/registry.json` |
| The credential scope is the manifest's `portable_schema`; one vendor key can sit in two scopes (Codex `api-key` vs `openai-api-key-v1`) | `src/provider_catalog.rs:366-425` |
| Native identity methods need a "portable twin"; a Provider whose only method had an identity broke the Providers page ("Authenticated Provider has no UI authentication method") | `components/wire/src/provider_account/portable_contract.rs`; `src/provider_catalog.rs:568-578` |
| The account for managed calls, delegation and most automations is implicit (`resolve_for_create(provider, None)`); folder defaults have no account | `managed_calls/coordinator/readiness.rs:433-450`; `control/delegate.rs:368-410`; `session_folders/defaults.rs:8-21` |
| Presets are `provider/preset` strings referenced by folders, delegation and Skill Config | `components/store/src/store/preferences/skills.rs`; `folder_defaults.rs:99` |
| Hard-coded provider lists and four unrelated "family" notions (browser vendor, call harness prefix, model string, usage provider) | `components/wire/src/provider_account.rs:382-431`; `agent_tools.rs:25-122`; `browser_families.rs:14-22` |

## Options & Trade-offs

1. **Keep provider-scoped accounts, polish the UI.** Leaves every coupling
   above. Rejected.
2. **One universal credential per vendor.** Wrong: OAuth clients differ
   (Antigravity's and Pi's Google sign-ins are separate grants). Rejected.
3. **One account per runtime.** Multiplies sign-ins and hides shared spend.
   Rejected.
4. **Four nouns with one reference direction (chosen).** Account (credential)
   and Runtime (signed harness) are bound under an owner-named **Agent**; every
   execution path names an Agent (or a Route that resolves to one).

## Decision & Invariants

### Nouns

| Noun | Owner | Is |
|---|---|---|
| **Account** | owner | One credential: `vendor`, `kind` (`subscription` \| `api_key`), `credential_schema`, `custody` (`portable` \| `machine_native` + Machines), label, identity, state (`active`, `expiring`, `needs_reauth`, `blocked`, `revoking`, `revoked`), usage view |
| **Runtime** | signed package | A harness (Claude Code, Codex, Antigravity, Pi, DeepSeek Harness, Grok) with `backends[]` |
| **Backend** | inside a Runtime | `{vendor, accepted credential schemas, auth methods, projection and sidecars, placement constraints, model catalog with lineage, presets, usage collector}` |
| **Agent** | owner | A named, owner-unique execution identity: Runtime + Backend + Account + default model/effort + policy |
| **Session** | system | An instance of an Agent; `kind` = `interactive` \| `automation` \| `call` \| `delegation` |
| **Run** | system | One execution of an automation, cron job or workflow step |
| **Route** | owner | A role and risk class mapped to an ordered list of Agents |

"Provider" leaves the product vocabulary. Two approved architectures use
"agent" for other things and are renamed in prose only (identifiers, tables
and files keep their names until a later cleanup):

- `chg-y04py9` session agents (`session_agents`, the per-session sequence of
  Provider/account/native-conversation entries) become **session segments**;
  a segment snapshots the Agent binding it was created from.
- `chg-tn61bc` agent cards (`models/agents/<role>.json`, role contracts)
  become **role cards**.

### Accounts

1. Credential compatibility is decided by `credential_schema`, never by vendor
   name. API keys use vendor-level schemas (`openai.api_key.v1` serves Codex
   and Pi); OAuth sign-ins use client-scoped schemas
   (`google.pi_ultra_oauth.v1` and `google.antigravity_oauth.v1` are different
   grants).
2. There is no `default` account and no per-provider default. Accounts are
   named; references use immutable ids.
3. Custody: every Account is portable (one sign-in, every Machine) except
   where its Backend declares `machine_native` custody with placement
   constraints. Claude Code's Anthropic subscription is `machine_native` on
   OVH; nothing in this change weakens `claude-code=ovh`.
4. A sign-in method is declared once with `{kind, credential_schema, custody,
   flow, identity_extractor}`; the portable twin duplication disappears, and a
   Runtime without a usable method for an Account kind shows an upgrade
   requirement instead of a broken form.
5. Expiry and re-consent move an Account to `needs_reauth`; re-authentication
   keeps the Account id and refuses a silent identity change.

### Runtimes and backends

6. One signed package per harness. Vendor variants are Backends inside it:
   Claude Code {Anthropic, DeepSeek via gateway}, Codex {OpenAI, DeepSeek via
   gateway}, Pi {OpenAI, DeepSeek via gateway, Google AI Ultra}. A Backend can
   be marked unavailable without blocking the Runtime's other Backends.
7. Placement, custody, read-only and executor profiles, structured output and
   model lineage are manifest declarations; Matrix core holds no provider,
   vendor or model list for these decisions.

### Agents

8. An Agent binds `{runtime, backend, account, model, effort}` plus policy:
   `allow_session_override` (`none` \| `effort_only` \| `allowlist` \| `any`),
   placement defaults, tools and MCP bindings, skills, budgets and concurrency,
   and permitted roles. Compatibility is validated when the Agent is saved.
9. The owner can change an Agent's Account (or model) directly. New sessions,
   and the next Run of automations and cron jobs, use the change immediately.
10. A running or hibernated session keeps the binding snapshot of its active
    segment and shows a notice when its Agent changed. Nothing changes until
    the owner chooses:
    - **switch at the next turn** — the `chg-y04py9` in-place switch: once the
      session is dormant, a new segment is created from the Agent's current
      binding, keeping session id, transcript, queue and owned work, with the
      cache-rebuild confirmation. Offered where that switch is admitted
      (owner-interactive session, same Machine, Machine capability present,
      its preconditions hold);
    - **continue in a new session with context** — the existing linked-context
      copy, for every case the switch does not admit.
    Managed-call children, automation-run, orchestrated and system sessions are
    never switched; they finish or fail on their snapshot, and the next Run
    uses the Agent's current binding. When an Account becomes unusable
    (blocked, quota exhausted, re-auth needed), dependent sessions pause with
    the options above. Matrix never switches accounts on its own.

### Targets, routing and gates

11. Every execution entry point takes one target type:
    `{agent} | {route, risk?} | {inherit}` — sessions.create, calls.start (ask,
    review, design review, analysis), sessions.delegate, automations, cron,
    workflow steps (default `inherit`), folder defaults and Skill Config slots.
12. Routes reuse the `chg-tn61bc` resolver (`selection::resolve`) rather than
    adding a second one. Its roles (role cards: `reviewer`, `design-reviewer`,
    `analyst`, `context-asker`, `implementer`, `explorer`, `ui-designer`) and
    risk classes (`routine`, `elevated`, `critical`) are unchanged, plus the
    product roles `interactive` and `automation`. What changes is the
    candidate unit: the Skill Config Provider order and the `provider/preset`
    rows of `models/routing.json` become an owner-ordered Agent list per
    (role, class); class ceilings, role-card `requires`/`avoid`, caller
    exclusion and the profile still filter it, now evaluated on each Agent's
    resolved runtime, model and effort plus its Account health and budget.
    The first runnable Agent wins; none gives the existing typed refusal.
    Receipts record the chosen Agent and its binding snapshot. "auto" means
    "use the Route".
13. Approval gates evaluate the resolved execution, `max(Agent gate, policy
    gate(model lineage, model, effort))`, through the server-verified channels
    of `chg-tn61bc`: Astra at max effort needs explicit owner approval, Fable
    needs an explicit owner request, wherever offered and whatever the Agent
    is called. Routes never auto-select a gated execution.
14. Accounts, Agents, Routes and gates are owner-only: Matrix MCP agent callers
    can read them (credentials redacted) and can only narrow per call.

### Product surfaces

15. **Agents** is a primary navigation destination: one card per Agent (name,
    Runtime · model · Account chips, health, usage roll-up, placement) with
    New session, Edit, Duplicate, Archive. "New agent": Runtime → compatible
    Account (or inline sign-in) → model/effort → name.
16. **Settings → Accounts**: vendor groups; separate cards per Account kind.
    Subscription cards show plan and identity, custody, quota windows and
    reset, Agents using it, Re-authenticate. API-key cards show masked suffix,
    compatible Runtimes, month-to-date spend against an owner-set allowance,
    Agents using it, Rotate key.
17. **Settings → Routes & gates** and **Settings → Runtimes** (advanced).
18. **New session**: folder (fills its default Agent) → Agent → optional
    override chip within the Agent's policy → Start.

### Matrix MCP

19. Reads: `agents.list/get`, `accounts.list/usage` (redacted),
    `runtimes.list`, `routes.list`; `models.resolve` (from `chg-tn61bc`)
    returns the chosen Agent as well as its binding. Owner-only actions: `accounts.*`,
    `agents.create/update/archive`, `routes.set`, `gates.set`. Execution:
    `sessions.create({agent|route, overrides?})`, `calls.start({purpose,
    agent|route, risk?})`, `sessions.delegate({agent|route})`,
    `automations.*({target})`, `folders.defaults_set({default_agent})`. Legacy
    `provider`/`provider_account_id`/`preset` inputs are translated to Agents
    with a deprecation notice during migration.

### Boundaries

20. The Controller resolves Agents and Routes; Machines and workers keep
    receiving concrete runtime, credential projection and placement and need
    no Agent awareness. Legacy manifests are projected into Runtime/Backend
    descriptors by a Controller adapter until their packages are replaced.

## Migration / Compatibility

1. **Reader floor:** Controller, Web, Machine host and worker accept the new
   manifest fields (backends, unified auth methods) and the new stored records
   without emitting them; persisted formats that validation would otherwise
   reject (managed-call records, Skill Config, Tools policy) become
   structural. Deployed everywhere first.
2. **Additive data:** add Account (vendor, kind, credential_schema, custody),
   Agent, Route and gate records beside the legacy registry. Mint named
   Accounts for the legacy `default` lineage; merge only proven shared grants.
   Generate one Agent per `(provider, account, preset)` combination in use
   (names from today's labels: `claude`, `codex`, `neon`, ...). Translate
   folder defaults, automations, cron, Skill Config and review routing into
   Agent or Route targets; report ambiguous references to the owner.
3. **Shadow:** resolve every live decision both ways (account, model,
   placement, tools, gates) and record mismatches; switch gate is zero
   unexpected mismatches for 3 days plus a deterministic conformance matrix
   covering low-frequency paths.
4. **Switch:** UI and MCP move to Agents; legacy inputs translate with
   deprecation notices; harness packages are consolidated (one per harness).
5. **Cleanup:** drop provider-keyed defaults, legacy cards, portable twins and
   hard-coded lists after the rollback window.

Supersedes the deferred, unmerged Matrix draft `chg-rcnnd4` (provider-neutral calls)
and Columbus `chg-ty9hns` G.24-G.25 (account card and spend card). Builds on
`chg-y04py9` (the in-place switch needs its S1-S3 phases; until S2 ships only
"continue in a new session" is offered) and `chg-tn61bc` (Routes are its
resolver with Agents as candidates; migration step 2 translates its routing
rows and Skill Config Provider order).

## Delta

No Living Spec text changes until the switch release; the implementation
changes that follow this architecture will carry requirement deltas for
`specs/domains/accounts/provider-accounts-and-isolation.md`,
`specs/domains/execution/managed-calls-and-delegation.md`,
`specs/domains/execution/automations.md`,
`specs/domains/provider-contracts.md`, `specs/architecture/session-agents.md`
(segment terminology) and the model-routing Living Spec that `chg-tn61bc`
creates.

## Verification

- Verified-by: manual:design reviews by Gemini 4 Neon and GPT Astra 6.3 High recorded with this change, and owner approval of the digest

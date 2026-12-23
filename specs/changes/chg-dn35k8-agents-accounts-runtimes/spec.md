# Agents, accounts and runtimes: one named execution identity for every path

## Context

Owner request (2026-12-12): the sign-in and account experience is awkward;
redesign accounts, agent runtimes, the named binding between them, sessions,
and the targets of automations, cron, delegation and reviews from a global
view, including the Matrix MCP surface. Three independent proposals (Claude
Opus, GPT Astra 6.3 High, Gemini 4 Neon) converged on the model below; the
owner decided the open points on 2026-12-12. Design review round 1 (Astra
`call-yswm6n49`, Neon `call-tj79nt9r`), round 2 (Neon `call-kfya56cs`)
and round 3 (Neon `call-c8qjepwv`) are folded in.

### What is wrong today (origin/main 7bbbdcb6a)

| Problem | Where |
|---|---|
| Accounts belong to one `provider_id`; defaults are per provider (`Registry.defaults`), so one shared credential needs a default per scope member and the UI fans `set_default` out | `components/store/src/store/provider_accounts.rs:24-58,409-434`; `web/src/SubscriptionManagement.tsx:312-329` |
| Provider packages conflate harness and vendor (`claude-deepseek`, `codex-deepseek`, `matrix-pi-openai/deepseek/gemini`); every shared component release bumps ten packages | `plugins/*`; `components/registry.json` |
| The credential scope is the manifest's `portable_schema`; one vendor key can sit in two scopes (Codex `api-key` vs `openai-api-key-v1`) | `src/provider_catalog.rs:366-425` |
| Native identity methods need a "portable twin"; a Provider whose only method had an identity broke the Providers page ("Authenticated Provider has no UI authentication method") | `components/wire/src/provider_account/portable_contract.rs`; `src/provider_catalog.rs:568-578` |
| The account for managed calls, delegation and most automations is implicit (`resolve_for_create(provider, None)`); folder defaults have no account | `managed_calls/coordinator/readiness.rs:433-450`; `control/delegate.rs:368-410`; `session_folders/defaults.rs:8-21` |
| Presets are `provider/preset` strings referenced by folders, delegation and Skill Config | `components/store/src/store/preferences/skills.rs`; `folder_defaults.rs:99` |
| Placement and vendor-request pins are keyed by `provider_id` (`claude-code=studio`), so they cannot express "the Anthropic subscription of Claude Code" separately from another vendor behind the same harness | `src/project_placement.rs:9-89`; `components/wire/src/provider_account.rs:382,431-442` |

## Options & Trade-offs

1. **Keep provider-scoped accounts, polish the UI.** Leaves every coupling
   above. Rejected.
2. **One universal credential per vendor.** Wrong: OAuth clients differ
   (Antigravity's and Pi's Google sign-ins are separate grants). Rejected.
3. **One account per runtime.** Multiplies sign-ins and hides shared spend.
   Rejected.
4. **Four nouns with one reference direction (chosen).** Account (credential)
   and Runtime (signed harness) are bound under an owner-named **Agent**; every
   execution path names an Agent (or a Route that resolves to one), and every
   execution stores the concrete binding it resolved to.

## Decision & Invariants

### Nouns

| Noun | Owner | Is |
|---|---|---|
| **Account** | owner | One credential, extending today's account row (same immutable id): `vendor`, `kind` (`subscription` \| `api_key`), `credential_schema`, `custody` (immutable), label, identity, credential state, usage view |
| **Runtime** | signed package | A harness (Claude Code, Codex, Antigravity, Pi, DeepSeek Harness, Grok) with `backends[]` |
| **Backend** | inside a Runtime | Stable id `<runtime>.<backend>` (`claude-code.anthropic`) with `{vendor, auth methods, projection and sidecars, model catalog with lineage, presets, usage collector}` |
| **Agent** | owner | A named, owner-unique, revisioned execution identity: Runtime + Backend + Account + default model/effort + policy |
| **Binding snapshot** | system | The concrete `{agent_id, agent_revision, runtime, backend, account, model, effort, placement}` an execution resolved to; immutable |
| **Session** | system | Conversation; its existing kinds stay (interactive, automation run, managed-call child, delegated, subagent, swarm member, workflow agent, superagent, system) |
| **Route** | owner | A role mapped to owner-ordered Agents, filtered by the routing table |
| **Browser** | owner | A persistent browser profile with an origin (`account`, `shared`, `general`); an Account links to its own or a shared one |

"Provider" leaves the product vocabulary. Terminology from approved
architectures is kept: `chg-y04py9` session agents (`session_agents`, keyed by
`(session_id, agent_no)` and reused on switch-back) and their activation
spans (`session_agent_segments`) keep their meaning; in prose they are
**session bindings** to avoid the product noun "Agent". `session_agents`
gains nullable `agent_id`, `agent_revision` and `backend_id`. `chg-tn61bc`
agent cards (`models/agents/<role>.json`) are called **role cards** in prose.
Identifiers, tables and files keep their names.

### Anthropic identity pin (cross-cutting, owner requirement)

0. An Anthropic (Claude) subscription identity is used only from the
   host-pinned Machine (today Studio): sign-in, refresh, runtime launch, every
   model request, usage collection, quota reset and browser sessions holding
   its cookies, through every path this change touches — Agent saves and
   edits, Route resolution, account switches and "continue in a new session",
   automations, managed calls and delegation, Backend consolidation, the
   reader floor, shadow resolution, rollback and cleanup. Every check fails
   closed (no configured pin means refused, never allowed), no migration,
   compatibility default or legacy projection may weaken it, and every phase
   specification of this change carries a test row proving it for the paths
   it changes. Browser placement and destination rules are `chg-b11y68`.

### Accounts

1. Credential compatibility is decided by `credential_schema`, never by vendor
   name. API keys use vendor-level schemas (`openai.api_key.v1` serves Codex
   and Pi); OAuth sign-ins use client-scoped schemas
   (`google.pi_ultra_oauth.v1` and `google.antigravity_oauth.v1` are different
   grants).
2. New Accounts are named; there is no new `default` account and no
   per-provider default. Existing ids never change and are never merged: an
   existing account row becomes an Account by gaining the new columns, so
   sessions, session bindings, native generations, revocations, Machine
   journals, browser profiles and shares, Service config keys
   (`accounts.antigravity_*`), doc translation and superagent references stay
   valid. Retired card-family `default` rows stay history-only under
   `req-a8k2pa`.
3. **Custody is declared per sign-in method and frozen on the Account.**
   A method declares `{kind, credential_schema, custody (portable |
   machine_native), requires_host_placement_pin, service_admission_required,
   network constraints, identity_extractor}`. `machine_native` Accounts never
   enter the Service vault and never project portably, even through another
   Backend that accepts the same schema. Claude Code's Anthropic subscription
   is `machine_native` with `requires_host_placement_pin`; an Anthropic API
   key on the same Backend is `portable`. Because one Backend can mix
   custodies, the Machine no longer infers custody from the provider
   (`native_only`): Account custody travels on `StartSession`,
   `NamedAccountAuthRequest`, worker bindings, `PortableUsageRequest` and the
   signed `SealedProviderAuth` envelope (bound into its proof, so apply, wipe
   and not-yet-installed persistence decide without `native_only`), defaulting
   from legacy `native_only` for older peers. Every Machine custody boundary
   decides by it: native session lookup, scoped auth apply, Service-key
   pinning, portable carry evidence, native retention floor, donor admission,
   vault roll, portable login and secret-input export (by the requested
   method's declared custody), portable usage, and the CAS refresh scan (by
   the sealed replica's custody and method). Scoped auth apply additionally
   refuses a bundle whose method does not declare `portable` custody, and
   refuses a portable apply while a native-profile lineage of a
   `machine_native` method exists for `(account, backend)`; promotable legacy
   native lineages (Antigravity Google sign-in) keep today's promotion and
   refresh. A `machine_native` Account whose native profile is missing fails
   instead of falling back to portable resolution.
4. **Host placement stays host-owned and fails closed.** Concrete Machine ids
   live in the host's `RuntimeRestrictions`, now keyed by
   `(runtime, backend[, credential kind])`; legacy `claude-code=studio` maps to
   `claude-code.anthropic`. Login, refresh, runtime launch, usage collection,
   vendor requests and resets for a method with
   `requires_host_placement_pin` are refused when no pin is configured. Signed
   packages never name Machines.
5. A method is declared once; portable twins are no longer authored. Old
   method ids, `portable_schema` values and `portable_contract` fingerprints
   stay readable (versioned readers, dual acceptance) so existing vault
   bundles, Machine replicas and CAS refresh keep working; a bundle is
   re-sealed under the new method id only after a verified read, keeping one
   refresh lineage. A Runtime without a usable method for an Account kind
   shows an upgrade requirement instead of a broken form.
6. **Credential state is separate from operational controls.** The credential
   lifecycle (`unset`, `ready`, `expiring`, `needs_reauth`, `revoking`,
   `revoked`) is new; the existing `account_controls` states (disabled,
   rate-limited, suspended, blocked, verification required, location
   unsupported, unknown refusal, needs attention), their severity
   monotonicity, revision checks, stop fences and Service admission are kept
   unchanged and orthogonal. Re-authentication changes only the credential
   lifecycle and never clears an owner or control state. The UI shows both.
7. Identity fingerprints become versioned: migrated Accounts keep
   `v1:<legacy provider_id>` fingerprints and upgrade to
   `v2:<credential_schema>` on a verified re-authentication; re-auth keeps the
   Account id and refuses a verified identity change. `owner_declared_v1`
   methods cannot verify subject changes and say so in the UI.
8. Studio native profiles keep working across the manifest change: native
   release compatibility compares an explicit native-layout carry-over digest
   instead of the whole `authentication` object, so restructuring the manifest
   does not invalidate existing native homes.

### Runtimes and backends

9. One signed package per harness; vendor variants are Backends: Claude Code
   {Anthropic, DeepSeek via gateway}, Codex {OpenAI, DeepSeek via gateway},
   Pi {OpenAI, DeepSeek via gateway, Google AI Ultra}. A Backend can be marked
   unavailable without blocking its siblings.
10. **Backend is a namespace everywhere `provider_id` is one today.**
    `backend_id` is added to Controller↔Machine launch, auth envelopes, native
    login, fences, `account_admission` locks, worker journals, vault and
    replica paths, isolated homes (`req-6m3v9f`: per-Backend
    `CLAUDE_CONFIG_DIR`/`CODEX_HOME`) and `session_agents` frame verification
    (`req-sg1a02`). Older Machines get the legacy provider's single Backend.
    A legacy `provider_id` maps to exactly one `(runtime, backend)`.
11. Sessions created on a legacy package stay on it: legacy packages remain
    installed and runnable for pinned sessions until those sessions exit or
    are switched; `session_upgrade_target` never crosses a legacy package into
    a consolidated one implicitly.
12. Model lineage, structured output, executor and read-only profiles are
    manifest declarations. Browser-share families stay a code-owned,
    versioned table (`browser_families.rs`) so a manifest update cannot mix
    cookies across identity providers.

### Agents

13. An Agent binds `{runtime, backend, account, model, effort}` plus policy:
    `allow_session_override` (`none` \| `effort_only` \| `allowlist` \| `any`,
    honoured for human UI only), placement constraints, tools and MCP
    bindings, skills, budgets and concurrency, permitted roles, and
    `unattended_eligible` (derived from Runtime and Backend, as today's
    automation eligibility). Compatibility is validated on save. Every save
    creates a new `agent_revision`.
14. **Precedence:** an explicit request and the Folder defaults
    (`Machine`, `RuntimeMachine`, `McpBindings`) override Agent defaults only
    inside the Agent's constraints; Agent placement constraints, capability
    policy and gates are upper bounds that nothing below the owner widens.
15. The owner can change an Agent's Account, model or other fields directly.
    New interactive sessions use the new revision immediately. Effects on
    other executions follow 16–19.
16. **Interactive sessions.** A running or hibernated session keeps its
    binding snapshot and shows a notice when its Agent changed. Nothing changes
    until the owner chooses:
    - **switch at the next turn** — the `chg-y04py9` in-place switch: once
      dormant, the session activates a session binding for the Agent's current
      revision (reusing a previous session binding when its binding matches,
      `req-sg1a03`), keeping session id, transcript, queue and owned work,
      with the cache-rebuild confirmation; offered only where that switch is
      admitted (owner-interactive, same Machine, capability, preconditions);
    - **continue in a new session with context** — the existing linked-context
      copy, for every case the switch does not admit. Because that copy
      refuses queued or in-flight work, the dialog first asks the owner to
      move parked prompts to the new session or discard them; it is never
      offered for non-interactive kinds.
17. **Automations and cron.** An approved automation revision stays the
    unit of authority (`req-e1000m`). The full resolved binding snapshot
    (Agent id and revision, runtime, backend, account, model, effort, tools,
    MCP bindings, skills) is stored in an additive revision side table, and
    its canonical digest is folded into a versioned `definition_digest`, so
    browser approval challenges bind every execution parameter;
    `canonical_config_json` (`AutomationSpecV1`) is not extended. The legacy
    fields (`provider_account_id`, placement, preset) keep carrying what
    legacy readers understand. The reader-floor release reads and enforces the
    side table and fails closed on a revision whose snapshot it cannot
    enforce, so a rollback never silently drops a constraint. Route targets
    are resolved to a concrete unattended-eligible Agent when a revision is
    staged, never at run time.
    An Agent edit never changes an approved revision. For each automation
    with an active revision bound to that Agent it stages a binding-only
    revision cloned from the active revision; a newer Agent edit supersedes
    only an earlier binding-only revision (no pending-quota growth), and an
    independent pending revision is never overwritten: the conflict is shown
    in that automation's approval view. The automation keeps running on its
    approved revision until the owner approves. The Agent edit dialog, when
    stepped up in the browser, offers to approve those binding-only revisions
    in the same confirmation, re-running full approval validation (unattended
    eligibility, gates, Machine fingerprints, colocation); it excludes
    never-approved and conflicted automations and preserves paused state and
    the circuit-breaker latch (`req-e1000n`). Each Run snapshots its binding
    before account capacity admission; retries and recovery reuse that
    snapshot.
18. **Managed calls, delegation and orchestrated children.** They are never
    switched. `inherit` means the parent's active session binding, not its
    Agent's current revision. A continued call keeps the child's snapshot
    (`chg-tn61bc`). Workflow steps, swarm members and subagents inherit only in
    this change (their engines track one account per workflow for leases,
    stop fences and revocation). When the snapshot's Account is unusable they
    fail with a typed `account_unavailable` result and the parent decides.
19. When an Account becomes unusable, interactive sessions pause with the
    options in 16, automations pause, and children follow 18. Matrix never
    switches accounts on its own.

### Targets, routing and gates

20. Execution entry points take one target: `{agent} | {route, risk?} |
    {inherit}` — sessions.create, calls.start (ask, review, design review,
    analysis, `image.generate`, `image.edit`), sessions.delegate, automations,
    cron, folder defaults and Skill Config slots. Image calls keep the
    `ImageV1` runtime profile and image-specific Tools permissions and accept
    only Agents whose Backend declares the image capability.
21. **Routes are the `chg-tn61bc` resolver with Agents as candidates.** The
    routing table (`models/routing.json`, reviewed in the upgrade flow) stays
    the eligibility authority: per Backend (formerly Provider), role and class
    it lists the permitted (model, effort) rows, delegation complexity
    (`simple`/`standard`/`complex`), `quota_conserve_tiers`, `escalate_to`
    and the `req-cx63rc` path-derived caps. The owner supplies only the
    preference order of Agents (replacing the Skill Config Provider order and
    delegation `executors`). The resolver walks Agents in owner order, keeps
    those whose resolved (backend, model, effort) matches an eligible row for
    the role, class and complexity, and keeps the delegation family fixed
    before admission. Caller exclusion compares resolved model lineage
    (`models/models.json`), never the Runtime id.
22. **Named Agents are not a bypass.** An `{agent}` target from Matrix MCP is
    still subject to `CallsPolicy`, the class ceiling (`req-rk3cqs`
    `preset_outside_class`) and the gates. Saving an Agent never pre-authorizes
    AI callers.
23. **Gates** evaluate the resolved execution through the server-verified
    channels of `chg-tn61bc`: every Astra effort outside `{low, medium, high,
    default, none, minimal}` needs explicit human approval (`req-cx63rb`), and
    Fable needs an explicit owner request (no `ask:true`). A human starting an
    interactive session in the UI is itself that approval. Automations cannot
    target a gated execution. Pending approvals bind the displayed immutable
    resolution (Agent revision, Account, model, effort); material drift needs
    a new approval. Routes never auto-select a gated execution.

### Browsers

Owner request (2026-12-12): browsers become their own entity and Accounts
link to them. `chg-9c8gx3` (standalone remote browser, approved, being
implemented) ships the first Browser kind and is not changed by this section;
this section is the integration it left open. Browser review: Neon
`call-ms4ttesk`.

24. A **Browser** is one owner-visible persistent profile with an immutable
    `origin` and Machine-wire `(key domain, key)`, stored on the record and
    never re-derived. The origin decides its whole lifecycle, and each origin
    keeps today's code path, locks, fences and placement rules:
    - **account** — an Account's own browser: key = account id, placements on
      any number of Machines (unplaced until first open), permanently bound to
      that Account's family, revoked with that Account on every Machine
      (today's revocation plan), never linked to another Account;
    - **shared** — today's browser share: share key, members, family
      bindings (including unreadable ones) copied verbatim, reset and
      navigation fences, deletion reconciler and 32-share limit unchanged;
    - **general** — a `chg-9c8gx3` standalone browser: standalone key, one
      Machine, 8 per owner, `browsers.standalone` gate; it never holds an
      Account link or family binding and cannot be converted to another
      origin.
    Retired card-family placements stay in their read/stop/reset-only path
    and are not migrated.
25. An Account's **linked Browser** (`browser_id`) is its own `account`
    Browser (default) or one `shared` Browser it is a member of — linking is
    today's share join, unlinking is today's leave, under `share_lock(owner)`
    with every existing rule: at most one member per account-usage family,
    family bindings kept until a Machine-confirmed reset, Accounts without a
    family (`browser_share_family_unknown`) keep only their own Browser. The
    family table stays code-owned and versioned (`browser_families.rs`),
    keyed by Account vendor and credential schema instead of Provider id. A
    `general` Browser can never be linked.
26. Gates follow the origin, not the current link count: `account` and
    `shared` Browsers always apply `accounts.machine_browser`, per-account
    availability and browser enablement, the family network rules
    (IPv4-only for retained bindings) and host placement constraints, exactly
    as today, including when opened from the unified Browser list; `general`
    Browsers apply only the `chg-9c8gx3` rules.
27. Revocation and deletion keep today's semantics per origin: revoking an
    Account revokes its `account` Browser placements and leaves `shared`
    Browsers' profiles, dropping its membership; deleting a `shared` Browser
    is today's share deletion; deleting a `general` Browser is the
    `chg-9c8gx3` delete. The unified list adds no cross-origin operation.
28. Linking and unlinking are person-only, as are the `general` Browser rules
    of `chg-9c8gx3` (`req-sbr4a5`). What agents may do with `account` and
    `shared` Browsers today does not change in this change.
    Prerequisite fix: the retired-card key check (`legacy::retained`) matches
    only the derived card keys, not every version 8 UUID, so a `general` key
    can never be treated as a retired card.

### Product surfaces

29. **Agents** is a primary navigation destination: one card per Agent (name,
    Runtime · model · Account chips, health, usage roll-up, placement) with
    New session, Edit, Duplicate, Archive. "New agent": Runtime → compatible
    Account (or inline sign-in) → model/effort → name.
30. **Settings → Accounts**: vendor groups; separate cards per Account kind.
    Subscription cards show plan and identity, custody, quota windows and
    reset, Agents using it, Re-authenticate. API-key cards show masked suffix,
    compatible Runtimes, month-to-date spend against an owner-set allowance,
    Agents using it, Rotate key. Credential state and controls are shown
    separately. Every Account card shows its linked Browser (Open, Change).
31. **Settings → Routes & gates** and **Settings → Runtimes** (advanced).
    Browsers keep the `chg-9c8gx3` Sessions-tree rows and Stage tab, now
    showing linked Account chips; account browsers and shares appear there
    as Browsers instead of inside account cards.
32. **New session**: folder (fills its default Agent) → Agent → optional
    override chip within the Agent's policy → Start.

### Matrix MCP

33. **Authority split.** Matrix MCP requests are agent-authenticated
    (`RequestCaller::Agent`) even though they act under the owner's
    principal. They may read Accounts (redacted), Agents, Runtimes, Routes and
    gates, and execute against them. They are refused, with the person-only
    refusal of `req-a8k4mc`, for: creating, updating or archiving Agents;
    setting Routes or gates; widening Account writes (create, enable, browser
    enable, default, browser shares, `accounts.control` admit/unblock/clear,
    `accounts.login_start`, `accounts.promote_native_login`,
    `accounts.transition_plan`, and `configuration.service_set` writes to
    widening `accounts.*` Service keys such as `antigravity_admitted`,
    `antigravity_orchestrator_grants`, `machine_browser` and
    `native_claude_*`, and `browsers.standalone`); Browser link and unlink;
    and destructive
    Account writes (`accounts.revoke`,
    `accounts.control` logout, `accounts.browser_reset`), which need a person
    caller or a browser confirmation, not just `expected_revision`. The
    refusal is enforced in both the MCP adapter and the underlying HTTP
    handlers. Narrowing writes
    (disable, block) stay agent-callable. The refusal ships in the reader-floor
    release, not at the switch.
34. Per-call overrides from MCP only narrow: equal or lower effort, subset of
    tools, MCP bindings and skills, lower budgets; never a different Account,
    Runtime, Backend or model, whatever `allow_session_override` says.
35. Reads: `agents.list/get`, `accounts.list/usage`, `runtimes.list`,
    `routes.list`, `browsers.list` (labels, Machine, links, state; never
    keys); `models.resolve` returns the chosen Agent and its binding.
    Execution: `sessions.create({agent|route, overrides?})`,
    `calls.start({purpose, agent|route, risk?})`,
    `sessions.delegate({agent|route})`, `automations.*({target})` (still
    subject to browser approval). Legacy `provider`/`provider_account_id`/
    `preset` inputs are translated at run time by a read-only lookup over
    existing Agents that never mints one: zero matches give
    `agent_not_found`, more than one give `ambiguous_legacy_target`, and an
    omitted `provider_account_id` is refused once step 6 drops provider-keyed
    defaults. Each translated call carries a deprecation notice.

### Boundaries

36. The Controller resolves Agents and Routes and sends Machines concrete
    `(runtime, backend)`, credential projection and placement. Machines learn
    `backend_id` (10) but nothing about Agents or Routes.

## Migration / Compatibility

1. **Reader floor (first release, everywhere).** Controller, Web, Machine host
   and worker read, without emitting: Backend manifests, unified methods with
   per-method custody, `backend_id` on the wire and in paths (defaulting to the
   legacy single Backend), versioned method/fingerprint/identity readers, and
   the new stored records. Persisted formats with
   `#[serde(deny_unknown_fields)]` (`provider_accounts` `Account`/`Registry`,
   `StoredProviderAuthentication`, `AutomationSpecV1`, managed-call records,
   Skill Config, Tools policy) only gain additive tables or columns; the
   reader floor also reads Account custody on `StartSession`,
   `NamedAccountAuthRequest`, `SealedProviderAuth`, `PortableUsageRequest` and
   persisted worker bindings (or a rollback-safe sidecar) and enforces the
   automation binding side table (17); new tables
   are registered in `store/copy.rs` for PG/SQLite parity; `provider-sdk`
   contract versions advance per `req-6m3v9e`.
2. **Additive data.** Add Account columns, Agent (with revisions), Route,
   gate and binding-snapshot records beside the legacy registry. Mint named
   Accounts only for live non-card `default` lineages (Pi family), with the
   Machine root-vault wipe acknowledgement of `retirement.rs`; card-family
   defaults stay history-only. Translate legacy inputs deterministically:
   `(provider, account resolved by today's rule including shared-scope
   defaults, preset, config option map)` → one generated Agent; names are
   unique (`codex`, then `codex-sol-medium`, then a numeric suffix). This
   one-time backfill is the only place Agents are generated.
   Folder defaults (with inheritance), automations (side table), cron, Skill
   Config, Tools target restrictions and routing preferences become Agent or
   Route targets. Any reference that does not map to exactly one Agent blocks
   the switch and is shown to the owner.
3. **Shadow.** Resolve every live decision both ways (account, model,
   placement, tools, gates, class) and record mismatches; switch gate is zero
   unexpected mismatches for 3 days plus a deterministic conformance matrix
   covering low-frequency paths (automations, image calls, continuations,
   escalation, quota-conserve).
4. **Switch.** UI and MCP move to Agents; legacy inputs translate with
   deprecation notices. During the rollback window the Controller keeps
   writing the legacy session and call fields (`provider_id`,
   `provider_account_id`, preset) as a synchronized projection of every new
   binding snapshot (automations need none, see 17), so a rollback to the reader-floor release keeps running sessions,
   automations and pending operations; a test suite covers rollback after
   post-switch Agent edits and with pending approvals and runs.
5. **Harness consolidation** (per harness, after 4). Publish the consolidated
   package with `backend_id`; new sessions use it; legacy packages stay for
   pinned sessions (11). Host `RuntimeRestrictions` are rewritten to Backend
   keys in the same deploy, fail-closed (4).
6. **Browser unification** (after `chg-9c8gx3` ships and after step 2).
   Add the unified Browser records and Account `browser_id` additively,
   storing origin and key: one `account` Browser per named Account (its
   existing placements on every Machine attached; unplaced is allowed), one
   `shared` Browser per share (members and bindings verbatim; unplaced is
   allowed), one `general` Browser per standalone row. The `chg-9c8gx3`
   limit of 8 counts only `general` Browsers. Existing account, share and
   standalone routes stay authoritative for their origin. No profile is
   moved, copied or reset, and the Machine protocol is unchanged.
7. **Cleanup and downgrade barrier.** After the rollback window, a release
   marks the downgrade barrier (no rollback below it), then drops
   provider-keyed defaults, legacy cards, legacy projections, authored twins
   and hard-coded provider lists. Versioned readers for old vault bundles and
   fingerprints stay.

Supersedes the deferred, unmerged Matrix draft `chg-rcnnd4` (provider-neutral
calls) and Columbus `chg-ty9hns` G.24-G.25 (account card and spend card).
Builds on `chg-9c8gx3` (Browser entity, step 6), `chg-y04py9` (the in-place switch needs its S1-S3 phases; until S2
ships only "continue in a new session" is offered) and `chg-tn61bc` (Routes are
its resolver with Agents as candidates). Each migration step is its own change
specification with its own design review.

## Delta

No Living Spec text changes until the switch release; the implementation
changes that follow this architecture will carry requirement deltas for
`specs/domains/accounts/provider-accounts-and-isolation.md`,
`specs/domains/accounts/preferences-and-controls.md`,
`specs/domains/execution/managed-calls-and-delegation.md`,
`specs/domains/execution/automations.md`,
`specs/domains/provider-contracts.md`, `specs/architecture/session-agents.md`,
`docs/machine-browser.md` (shared browser profiles), the standalone browser
Living Spec that `chg-9c8gx3` creates
and the model-routing Living Spec that `chg-tn61bc` creates.

## Verification

- Verified-by: manual:design reviews by Gemini 4 Neon and GPT Astra 6.3 High recorded with this change, and owner approval of the digest

# P0 Architecture Charter

## Context

An executable can speak to several upstream authorities. Moving an existing integration
behind a new executable ID can therefore change placement without changing the
credential. P0 records what this checkout protects, defines the target vocabulary
and orders the work. It authorizes no production change, host probe or approval.

## Options & Trade-offs

Continuing to add package IDs is cheap but misses new Backends. Replacing the
list immediately would remove the only common guard on downgrade. Keep independent
checks through P11, accepting false refusals and an explicit retirement barrier.
Mutable account bindings reduce setup time but make durable references misleading.
Choose stable bindings and a guided migration with explicit owner choices.
Project existing resources on demand to keep the resident MCP prefix stable.

## Decision & Invariants

### Compatibility with in-flight decisions

This proposal leaves all five packages and their approval records intact.

- Preserve chg-dn35k8 Decision 0 and schema-specific compatibility. Its Account
  row maps to Credential. **Proposed revision to Decision #15** at P5 freezes
  (Runtime, Credential). Direct Account edits remain governed by #15 until a
  separately approved amendment or superseding change reconciles that contract.
- Keep chg-9vwvqw's immutable revisions, deterministic legacy translation and
  snapshot reads. P5 adds aliases without rerunning its migration or shadow routing.
- Keep chg-2jrrag's person-only switch and agent_initiated_use_denied semantics,
  including child sessions, inherited selections and paid API credentials.
- Extend chg-b11y68's retained family pins, destination guard and viewer rechecks.
  Identity links never move cookies or permit a second Machine.
- Keep chg-tn61bc's resolver, class escalation, continuation locks and evidence.
  Call its routing evidence a Role Card in new copy. Preserve legacy identifiers.

### Source audit at 710dc3faf5444ecbc30b21cf922aa3ade5bca444

Paths below use R = `components/server-runtime/src/server/`,
A = `components/server-accounts/src/server/provider_accounts/`,
M = `components/machine/src/`. This is static evidence and predicate testing.
It establishes neither current host pins nor actual Studio routes or socket confinement.

| Entry | Admission or effect and residual boundary |
|---|---|
| Session launch, Colocated and Split | `R/session_api/creation_defaults.rs:118`, `R/session_api.rs:949`, `R/execution/sessions.rs:339,423`, `src/supervisor.rs:320` check candidate and runtime. Workspace location cannot stand in for runtime. |
| Resume, delivery, switch, fork, duplicate | `R/execution/recovery.rs:942,965`, `src/supervisor/runtime_policy.rs:22-37`, `R/session_context.rs:576`, `R/agents/resolve.rs:228,321`, `R/session_context/fork.rs:435,1122`, `src/core/hub_provider_pins.rs:661` check persisted or newly resolved placement. |
| Managed calls and reviews | `R/managed_calls/coordinator/review_routing.rs:703` supplies runtime context. `R/managed_calls/coordinator/readiness.rs:198,498,782` checks candidates and existing children. |
| Delegation and subagents | `components/server-agent-api/src/server/agent_api/control/delegate.rs:621-631` intersects caller and runtime checks. `R/subagents.rs:717,884` prepares through Supervisor. Native descendants depend on parent confinement. |
| Automation and cron | `R/automations/api/approval.rs:430`, `R/automations/engine/launch.rs:389,573,688` check approved revision and run placement again. |
| Sign-in, native process, refresh | `A/login/options.rs:88`, `A/login.rs:435`, `M/machine_cli/native_login.rs:145-151`, `M/machine_cli/network_policy.rs:76`, `A/portable/refresh.rs:164,202`. Login checks runtime, wrapper consumes optional policy. Native in-process refresh inherits containment. |
| Portable delivery and projection | `A/portable.rs:285`, `components/server-accounts/src/server/helpers.rs:608,638`, `src/supervisor/runtime_policy.rs:58-72`, `M/machine_plugins/custody.rs:153-160,217-230`. Literal delivery list and protocol gate precede local custody. |
| Usage, resets, local fallback | `src/usage/execution.rs:14`, `src/usage.rs:1085`, `A/usage.rs:305,1057`, `A/usage/portable.rs:268`, `A/usage/reset.rs:101,538`, `plugins/claude-code/collector/resets.js:5,97`. Claude collection, reset and live identity checks at `M/machine_plugins/native_usage.rs:321,509,876` are separate from the Antigravity-only check at lines 210–222. |
| Browser launch, attach, reuse, shared and retained identities | `A/browser/families.rs:15,27,40`, `A/browser/network.rs:285,382,409,481`, `A/browser.rs:843,899`, `A/browser/viewer.rs:193,333,710` gate pins and connection. `A/browser/destination.rs:17` and `components/server-accounts/src/server/standalone_browsers/lifecycle.rs:251` cover destination policy. |
| Revocation, logout and cleanup | `A/revocation.rs:499`, `M/machine_cli/native_logout.rs:98-104` separate pending logout from local removal. `A/portable/revocation.rs:125,246`, `M/machine_plugins/custody.rs:227` permit wipe without positive custody. No network logout exemption. |
| Evals | `R/evals/mod.rs:3-13`, `R/evals/projectors/historical.rs:146`, `A/usage/eval_snapshots.rs:14` project historical and usage data. No independent Anthropic client found there. Any active trial follows the selected session or managed-call boundary. |
| Backend and legacy aliases | `src/project_placement.rs:42-46,57-62,102-109` normalizes Claude subscription aliases. `components/provider-runtime/packages/matrix-pi/launch.mjs:11919,26102-26103` contains the Messages call and subscription refusal. Preserve API-only Pi. |

**G1** — `plugins/claude-code/provider.json:155,394-400` omits runtime.network.
Compare `plugins/matrix-pi-anthropic/provider.json:277` and
`plugins/antigravity/provider.json:376`. `M/machine_broker/worker_launch.rs:1415-1429`
consumes optional policy. Omission alone does not prove IPv6 traffic.

**G2** — `components/wire/src/provider_account.rs:409` lists only matrix-pi-anthropic.
`M/machine_plugins/custody.rs:209-222` reads live Device state
(`src/config/schema.rs:907-916`, `docs/configuration.md:18-20`). A local
writer can change it. The Service MCP patch explicitly rejects this field
(`components/server-agent-api/src/server/agent_api/control/config_routes.rs:24`).

**G3** — `src/project_placement.rs:22,68-74,102-109` requires pins by
ID, with Claude aliases. Unlisted fixture.anthropic passes without a pin.
`src/supervisor/runtime_policy.rs:58-60` tests literal IDs even for aliases.
This characterizes the predicate, without claiming an alias reaches delivery.

## Migration / Compatibility

Before each activation compare a continuity inventory before and after by Session,
worker and keeper identity, native conversation, session_agents snapshot, credential
generation, MCP plan, queue and operation receipts. No reset, rewrite, forced
migration or replay of uncertain effects. Defer incompatible changes until idle.
Controller reconnects may be brief. Batch compatible releases, preserve detached
workers, verify health and version, and stop on inventory drift. Use bounded Vasco
changes, check-compact, test-postgres and isolated copy rehearsals for migrations.
Class A allows old readers. Class B requires equivalent enforcement or refusal.

| Wave | Dependency and deliverable | Boundary and rollback |
|---|---|---|
| P0 | Charter, glossary target, static audit and regression matrix | Docs/tests A |
| P1 | P0 → additive Identity, Entitlement and Quota Pool reads | Controller A |
| P2 | P1 → trusted enrollment tags and dual admission | Columbus + Controller B |
| P3 | P2 → local vendor denial, process confinement and hello evidence | Only Machine window, retained workers, Workshop/Attic then Studio, B |
| P4 | P1 → Cards for Agent, Account, Machine and Session first | Controller A |
| P5 | P1 and reconciled #15 → names, aliases, Replace Agent and Routes | Controller/Web A for compatible alias reads, block downgrade allowing rebind |
| P6 | P4–5 → person-only same-Vendor link/unlink, passive API usage, deduplicated quotas and session-first status | Controller/Web A |
| P7 | P5 → standalone registries, migrate inline tools to profiles and freeze authority digest | Controller/Web B |
| P8 | P3, P6–7 → Agent + Workspace picker and Card-backed Settings | Web A |
| P9 | P3 and P7 → dual-read cron as Triggers, then consolidate Pi with old packages retained | Controller/Plugin/Web B |
| P10 | P7 → grants, ceilings, spend reservations and owner metrics | Controller B |
| P11 | P3, P9–10 → retire legacy projections only after zero unexplained divergence since P2, permanent legacy_list ⊆ vendor_derived_set test and explicit approval | Controller downgrade barrier |

The roadmap's P11 retirement governs over earlier P10 shorthand. Keep both
guards until then. Ship additive PostgreSQL and SQLite readers with copy parity
before writers. Never advance a worker pin to implement a Controller feature.

## Delta

### ADDED req-v2c001: Core domain vocabulary and relationships

Target `specs/architecture/glossary.md` at close. Use these meanings in new
product text. Keep wire, DB and historical IDs unchanged. Warn on new product
uses of provider (choose Vendor or Runtime), harness (Runtime), plugin for an
executable, and remote mode (Split placement).

| Term | Meaning |
|---|---|
| Vendor | Upstream authority owning network restrictions |
| Identity | User-owned upstream account or organization under one Vendor, carrying its animal handle and audit history |
| Entitlement | Access or billing right under one Identity with Quota Pools for shared windows or spend |
| Credential | Immutable legacy account ID with concrete schema and portable or machine_native custody, authorizing an Entitlement |
| Account | UI grouping of Identity, Entitlements and Credentials |
| Account Grant | Revocable owner delegation to another User scoped to Credential, Entitlement, Runtimes, initiation and caps |
| Runtime | Executable agent program |
| Backend | Internal Runtime × Vendor integration selected by signed schema compatibility |
| Plugin | Signed versioned distribution package |
| Agent | User-owned execution identity with revisions, defaults, policy and placement constraints |
| Route | Ordered Agent candidates with a narrowing role overlay |
| Policy Profile | Reusable tool, approval, sandbox and delegation rules |
| Skill | Reusable instruction package with Runtime requirements, index, summary and full files |
| MCP Server | Tool, prompt and resource service with transport, secret references, allowlist and runtime, workspace or remote location |
| Machine | Enrolled daemon with infrastructure Trusted Tags, verified Capability tags and preference-only Hint labels |
| Workspace | Authorized Machine project and worktree context |
| Placement | Runtime and Workspace Machines, Colocated when equal and Split otherwise |
| Floor | Infrastructure constraint that no principal or preference may relax |
| Resource Card | Typed, caller-filtered read projection of an authoritative resource |
| Browser | Isolated persistent profile explicitly linked to an Identity when used for that Identity |
| Session | Durable conversation with immutable Session Binding per admitted agent |
| Automation | Approved Agent or Route, Workspace, intent and sink |
| Trigger | Durable event or schedule source with one typed target |
| User | Owner or member security principal subject to a ceiling |

Entity graph (arrows indicate references or containment)

```text
User → Identity → Vendor → Floor
Identity → Browser
Identity → Entitlement → Quota Pool ← Usage Event ← Session Binding
Credential → Entitlement ← Account Grant → Credential
User → Agent → Revision → Credential (owned or granted)
Plugin → Runtime → Backend → model catalog
Revision → Backend, Policy Profile, Skills (N:M), MCP Servers (N:M)
Route → ordered Agents
Session → Session Binding → Revision, runtime Machine, Workspace → workspace Machine
Trigger → Session | Automation → Agent or Route
```

- Verified-by: manual:Compare glossary mappings to the five referenced change packages before cutover

### ADDED req-v2c002: Stable Agent selection and monotonic permissions

Generate `<runtime>-<handle>[-qualifier]` from closed Runtime slugs claude,
codex, pi, antigravity, grok and deepseek, lowercase animal handle and optional
api or review. Use api for distinct durable access and review only for a different
profile, Skill or MCP set. Reject collisions per owner and retain legacy aliases.
Store immutable agent_id references. Never encode model or effort. A Preset
is just that pair. Freeze (Runtime, Credential) across revisions. Replace Agent
creates a new ID, previews affected Folders, Routes and Automations, then applies
owner-selected references with revision checks in one transaction. Abort stale
plans, pause changed approvals and retain old revisions for history and sessions.

Resolve each allowed parameter from explicit override, Route tier, Workspace or
Folder, Agent, then Backend default. Apply restricted-model and human-only gates
to resolved values. Compute effective authority by intersection of global gates,
Vendor and Identity Floors, Credential policy, required non-owner grant, Machine
Floor and capabilities, Runtime capabilities, User ceiling, Agent profile and
bindings, Route overlay, Workspace limits, caller or Trigger grant and call limits.
Root has a top ceiling only. Missing required authority denies. Reserve spend
atomically before admission, settle once by receipt, and retain uncertain
reservations. Members use their own Agents and cannot access owner secrets,
residency, browsers, sessions or metrics. Snapshot the digest and recheck current
restrictions on new effects. No later widening expands a snapshot.

- Verified-by: manual:Exercise replacement conflicts and property-test that adding constraints never expands authority before P5 and P7

### ADDED req-v2c003: Independent Vendor protections

For every audited path intersect legacy exact pin, canonical Vendor trusted tags
and verified capability, host-local denial and forced ipv4_only_v1 confinement.
Additionally refuse Pi with any Anthropic OAuth schema. No Matrix-controlled
Anthropic operation may become newly eligible outside the exact enrolled Studio
Machine, unconfined or incompatible. This does not guarantee upstream decisions.

- Verified-by: test:src/anthropic_never_leaves_floor.rs::current_pins_cover_runtime_requests_and_delivery

### ADDED req-v2c004: Uniform Resource Cards v1

Keep matrix_status, matrix_read, matrix_execute and matrix_receipt definitions
byte-identical. No new resident tools or dynamic prefix bytes. Within matrix_read,
help:"cards" (≤1.5 KiB) discovers matrix.cards.kinds, describe(kind, facet?),
list(kind, filter?, cursor?), get(ref or refs, live?), facet(ref, facet, cursor?)
and side-effect-free resolve(agent, route or inherit, workspace?). Extend to
each resource in the glossary with the same UI projection.

- L0 list ≤320 UTF-8 bytes and 70 tokens/item, ≤8 KiB/page. Return kind:id ref,
  kind, name, optional handle, deterministic summary ≤80 characters, state
  (ok/degraded/blocked/archived) and definition rev.
- L1 matrix.card.v1 ≤2 KiB and 350 tokens/card, ≤8 KiB/batch. Add view_rev,
  ≤30 allowlisted typed facts, ≤16 typed links, authorized facet menu with
  token estimates and revisions, action hints and optional live data with
  observation time, staleness and live_rev. Human-only operations expose at
  most ask_owner. Reauthorize through matrix_execute and verify matrix_receipt.
- L2 typed facet pages ≤8 KiB include ref, facet, rev, view_rev, data and
  optional opaque next cursor. Bound responses before serialization completes,
  paginate on item boundaries and refuse an oversized indivisible item.
- Separate SDK api_rev, definition rev and projection revisions (visibility
  view_rev and optional volatile live_rev). Quota ticks touch only live_rev.
  Return unchanged for ifRev only after authorization and all relevant revision
  matches. Bind caches and cursors to principal, scope, query and view revision.
  Sort deterministically and omit relative time from stable fields.
- Require authenticated Agent API authority from L0. Filter before search,
  counts, pagination, links, errors and actions. Hidden and missing both return
  not_found. Classify fields public, owner or secret. Exclude secret fields by
  construction, including tokens, keys, cookies, vault paths, profile identifiers
  and auth headers. Test byte and token budgets, prefix equality, secret fuzzing,
  invisible neighbors and revoked cursors in CI before enabling each kind.

- Verified-by: manual:Require P4 golden prefix and projection isolation evidence before exposing cards

### ADDED req-v2c005: Durable Trigger targets

Deduplicate cron, webhook, CI and Hermes events by Trigger and source event ID
with a durable delivery receipt. Never replay uncertain dispatch. A session
target binds session_id, Credential and effective_policy_digest, preserves
conversation and worktree, and queues by default or explicitly coalesces or
skips busy events. Pause on close, Credential change, widening or incomparable
authority until reapproved. Proven narrowing continues. An automation target
uses new_session or spawn_or_resume(dedupe_key) scoped to owner and approved
revision. All unattended admissions enforce agent_initiated_use including API
default deny. Payloads cannot supply authority.

- Verified-by: manual:Replay duplicate events across restart and exercise credential change and widening before P9

## Verification

Run the focused anthropic_never_leaves_floor module and check-compact. Preserve
G1–G3 observations until their corresponding stronger checks ship. Stage the
glossary as the above delta only until close. Future acceptance requires an
authorized host inventory and confinement evidence. No live audit in P0.

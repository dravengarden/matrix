# P10 Unified Invocation Admission and Placement Policy

## Context

**Official Claude must run only on the exact approved Studio enrollment.** A compromised Controller
must still be unable to make Workshop or Attic launch that Runtime, accept its credentials or contact
Anthropic through a Matrix effect. Trust the local root, verified binaries and enforcement kernel.
This guarantee covers Matrix-controlled effects. Upstream account decisions remain outside Matrix.

Use **one admission model** from visible Offering to actual effect. Extending Pi supply, adding a
sandbox driver and changing a review limit are independent operations. This high-risk architecture
proposal covers account access, placement and spend. It authorizes no implementation or activation.

## Options & Trade-offs

A Provider object containing scheduling and grant logic couples each new environment to every
integration. Separate picker and dispatch rules drift. Arbitrary CRDs, policy scripts and admission
webhooks obscure who can widen access. Choose a closed typed evaluator with revisioned data and
independent local enforcement. Accept conservative refusals and code review for new trust capabilities.

## Decision & Invariants

**Taints protect Hosts. Affinity constrains Placement. Floors establish Authority. Evidence proves Enforcement.**

Retain P9's Provider → Account → Offering → Agent/Route selection path (req-v2p901), including
independent Model lineage, and P7's EffectivePolicy (chg-dnck8k). Keep Floor, Compatibility,
Authority and Tuning distinct. Only Tuning ranks eligible candidates. Neither mutable Node labels
nor additive network allows confer authority. Reject stateless Pod replacement and
`IgnoredDuringExecution` for safety, credentials and network.

At close collect all additions in `specs/architecture/invocation-admission.md` and register it for
platform, providers, accounts, execution, model-routing, agent-api, state, observability and web.
Retain both guards. For P10-B, req-v2a102 supersedes the blanket socket requirement in
chg-qrmhf1 and chg-67vhzn req-v2p903 only for the specified Google workers. Reconcile those
requirements at close. Until both enforcers support the typed rules retain the stricter floor.

## Migration / Compatibility

Require P9-A/B and verified P2–P3 enforcement first. Reconcile chg-qrmhf1 with the Antigravity
Option 1 record at `4a0ae4ef8` cited by P9 before multi-host use. A single-host reader or
conflicting pin continues to restrict placement. Keep Ultra disabled on incompatible readers.

1. **P10-A — types and readers.** Inventory every chg-x6anpd entry point, including legacy aliases,
   native children and direct Machine paths. Introduce the shared floor and evaluator behind existing
   mandatory guards. Add versioned readers and PostgreSQL/SQLite copy parity before writers. Translate
   legacy limits, P7 profiles and P9 tool holds by exact revision and operation. Compare decisions
   without dispatch or double reservation. Quarantine ambiguous mappings. Require zero unexplained
   divergence and negative fixtures before cutover.
2. **P10-B — enforcement.** Under a restart-safe admission freeze drain affected queued deliveries,
   jobs, launches, tools, probes and credential activity without losing queued intent. Verify independent
   local denials and lifetime controls first. Inventory every protected worker, helper and browser by
   unit, boot, generation and actual network guarantee. Quarantine unverifiable units, cycle incompatible
   workers at safe idle boundaries and verify replacements before enabling binding, reservation and
   Effect gates together. Test legacy resume before reopening.
   Require separately authorized infrastructure and Machine windows for any host change. Preserve
   MachineHello, retained workers, deletion capability and generation pins. Defer incompatible work
   until idle and separately approved maintenance. Reopen by capability only after fresh evidence.
3. **P10-C — management.** Enable scoped grants, Portolan writes, Cards, owner metrics and MCP after
   parity, isolation and rollback tests. Preserve P8 Settings and Agent + Workspace selection. Ship
   extension contracts only. No remote driver, DO deployment or new provider authorization follows.

**Class B rollback at every wave.** Persist the freeze before downgrade, fence old writers and drain
effects. Preserve additive rows, P7 snapshots, holds, receipts, root arguments, both guards and
local denial. Require equivalent enforcement and readers or independently disable affected paths
including legacy entry points across restart. Otherwise refuse downgrade. Reconcile before reopening.
Compare Session, incarnation, keeper, worker digest, conversation, Credential generation, MCP plan,
queue and receipt inventory before and after every transition. Stop on drift. Never rewrite active
bindings, recycle active workers for migration, replay unknown effects or retire pins before P11.

## Delta

### ADDED req-v2a101: Admit one typed invocation at three boundaries

Normalize direct and managed calls, reviews, delegation, spawn, Session creation and delivery,
auto-routing, subagents, Automations, tools, account operations and recovery into `InvocationIntent`.
Resolve authenticated owner and principal, initiation class, operation ID and kind, parent and root
turn, declared risk, exact Agent/Route and supply revisions, task, model effort, grants, workspace,
placement scope and resource bounds from authoritative state. Use operation-specific variants for
credential-free work. No caller-supplied identity, risk downgrade or missing required context.

One deterministic `AdmissionEvaluator` consumes the intent and versioned facts. Compose the compiled
Floor, P9 compatibility and req-v2p702 `EffectivePolicy::resolve` once per candidate. Return deny with
bounded reasons or an eligible plan with constraints, required evidence, revisions and reservation
demand. A preview has no side effects. Writers revalidate dependencies at commit.

| Admission | Required decision |
| --- | --- |
| Definition | On save/import validate closed types, reference ownership, compiled tuple, compatibility, grants and static feasibility. Reject forbidden combinations before custody. A valid definition confers no live access. |
| Placement | At submission resolve current authority and evidence, filter and rank complete runtime/execution pairs, then atomically reserve and pin before dispatch. Recompute on conflicting revisions. |
| Effect | Before each effect recheck frozen maximum ∩ current restrictions, live evidence, exact binding and reservation at Controller dispatch and enforce independent local predicates at the executing boundary. Reject expired, replayed or mismatched authority before release. |

Apply the same gates on retries, fallback, fork, switch, duplicate, continuation, resume, native
descendants and relay. Deny opaque native fan-out unless every child is mediated or provably confined
within the same binding, permissions and reserved aggregate bounds.

Keep pre-P10 Session bindings immutable on their original P2/P3 and P7 recovery paths. From the
P10-B cutover, every new effect including queued delivery and relaunch also requires a separate
P10 admission record and reservation referencing the exact legacy binding, incarnation and effect.
Under req-v2p703 use the authoritative Session creation row to determine the cohort.
`sessions.required_policy_schema IS NULL` identifies pre-P7 and `sessions.required_policy_schema = 1`
identifies P7-required. Never infer the cohort from a null `policy_digest` or `policy_snapshot`
or a missing `session_agents` row.

- Proven pre-P7 rows need no `policy_digest` or `policy_snapshot`. Their absence is expected.
  Derive the maximum from recorded legacy placement, Account, tools and limits intersected with
  current policy. Store this result only in the linked P10 admission record.
- For P7-required rows verify the digest and snapshot under req-v2p703 and intersect the frozen
  maximum with current policy. Pending, missing, corrupt or mismatched snapshots deny recovery.

Never infer placement, backfill bindings or downgrade ambiguous rows to pre-P7. Deny missing
required legacy evidence or protected work without verified local confinement.

- Verified-by: manual:Replay P0 paths across preview and dispatch. Revoke dependencies between stages. Resume old Sessions and compare binding bytes, reservations and refusal receipts.

### ADDED req-v2a102: Compile protected supply into an unforgeable floor

In Rust crate `matrix-policy-floor`, keep `SafetyFloor` fields and constructors private. Provide no
`Deserialize`, public literal, Default, unchecked conversion or override from JSON, DB, MCP, wire or
descriptors. Only compiled Rust matching a verified
`(Provider, Runtime, CredentialSchema, CredentialRealm, ContactRealms, Operation)` constructs it.
Pass raw evidence into the crate independently on Controller and Machine. Inside the crate verify
registration, signed installed generation, custody record, credential audience and actual destination
including auxiliary and transit traffic against locally trusted roots. Verify originating principal
at Controller and owner-scoped Account binding at Machine as specified below. Require
a closed operation mapping or retained browser proof for credential-free operations. Seal verified
inputs inside the crate with no public constructors or caller-implemented verification traits.
Digests alone never authorize. Deny unknown or conflicting classification.

Only `matrix-policy-floor` may issue a linear `EffectPermit<Op>` after local checks. Bind effect ID,
operation ID and kind, role, destination, generation, lease epoch and the locally verified identity
(Controller principal or Machine owner and Account). Make it non-Clone, non-Copy, non-Serialize
and non-Deserialize. Each protected launch, credential apply or projection, browser
operation and Provider connector must consume the matching permit by value, rechecking scope,
freshness and revocation at use. Fence duplicate issuance per local effect ID. Never transport permits
between processes. Each enforcer verifies anew. Keep raw spawn, projection, browser and connector
APIs private behind these wrappers.

Compile `PrincipalRequirement::AccountOwnerOnly` into SafetyFloor for every version and alias of claude-code-auth,
antigravity-auth and pi-google-ai-ultra. Only explicitly shareable schemas permit non-owner grants.

- Controller enforces originating-principal equality with the Account owner at Definition,
  Placement and Effect. Reject non-owner grants and trace delegation to its authenticated root.
  For unattended Automations require the owner's current approval of the exact revision and
  validate its initiating authority. For relaunch recheck the durable original principal and
  applicable delegation or Automation approval. Missing or revoked authority denies. Never
  substitute the scheduler, worker or service identity for the initiator.
- Machine independently enforces host and custody under `machine-floor.toml`. Match the bound
  owner, Account, supply and generation to local custody and the exact per-owner Account home
  before access. Reject substitutions even on Controller allow. The Machine trusts Controller
  for originating-principal, delegation and Automation checks. It needs no live user assertion.

Intersect req-pa7k01, req-v2f001, req-v2p903 and req-v2p904 with the following minima. Never infer
trust from model maker, protocol, display name, descriptor or scheduling metadata.

| Supply | Compiled requirement |
| --- | --- |
| Official Anthropic, including claude-code aliases and matrix-pi-anthropic | `HostRequirement::Exact(approved_studio_enrollment)` from the unique infrastructure pin, `NetworkGuarantee::NoInet6Sockets` and `StaticIpv4` matching the pinned address. Claude Code requires machine_native with endpoint overrides cleared. Pi accepts only the exact approved API-key schema and audience. |
| Pi × Anthropic OAuth | `HostRequirement::Forbidden` for the whole typed family including subscription aliases and future versions, even on Studio. |
| claude-deepseek | Require signed isolation, separate home, zero Anthropic credentials and verified denial of all Anthropic egress including telemetry. Deny everywhere without proof. Outside Studio keep disabled until the optional egress capability in req-v2a105 is implemented and attested. |
| Antigravity and Pi × Google AI Ultra | Require explicit per-rule enrollment within Studio/Workshop/Attic, trusted antigravity-runtime tag, applicable pins and exact local digest. Require NoInet6Sockets on Studio. Allow NoPublicIpv6 on Workshop/Attic only as specified below. Ultra requires independent enrollment, schema, credential home, storage and renewal. Preserve P9 browser, consent and rate constraints. |

Derive `NetworkGuarantee` evidence from the applied property on the exact unit and descendants.
`NoInet6Sockets` requires a verified kernel prohibition on AF_INET6 sockets, including the P3
`RestrictAddressFamilies=AF_INET AF_UNIX AF_NETLINK` control. `NoPublicIpv6` blocks public IPv6
egress only. It never satisfies `NoInet6Sockets`. Neither proves `StaticIpv4`. A legacy
`ipv4_only_v1` label alone proves neither property.

Only for the interactive Google workers eligible under the Option 2A eligibility rules in req-v2a105, accept
`NoPublicIpv6` under the verified root-managed cgroup v2 IPv6 firewall covering the worker and
descendants, preserving setuid sudo. Verify membership, effective filtering and live negative probe.
Otherwise require `NoInet6Sockets`, including on protected browsers. Keep stricter requirements
and P9's ordinary own-credit path and Anthropic BYOK ban.

- Verified-by: manual:Require trybuild compile failures for forged inputs, floor deserialization, permit cloning, reuse and permitless or wrong-operation sinks. Gate raw API visibility and call sites structurally in just check. Run P9 tuple and principal fixtures.

### ADDED req-v2a103: Enforce independently at Controller and Machine for the effect lifetime

Controller requires legacy Guard A AND canonical Guard B. Validate root-owned
`/etc/matrix/placement.toml` per chg-qrmhf1, including uniqueness across offline entries. Match fresh
authenticated `HostConditions` from resident post-hello egress_facts to enrollment, connection
challenge, boot, exact expected `floor_file_digest`, applicable address and typed enforcement probe.
Distinguish host capability at Placement from actual unit evidence at Effect. Refresh every
30 seconds, expire at 90 seconds on Controller monotonic time. Reject replay. Invalidate immediately
on disconnect, route, boot, enrollment, generation or policy change. Evidence can only narrow.

Every Machine independently reads root-owned `/etc/matrix/machine-floor.toml`, validates ownership,
version, local enrollment and digest, recomputes the Floor and enforces local deny before worker or
helper launch, credential apply/projection, browser access or reuse, Provider HTTP and tool execution.
Workshop and Attic must deny Anthropic locally even on a forged positive Controller decision. Require
local custody checks too. Neither file is writable via DB, Portolan, MCP or Device preferences.
Deny missing policy, disagreement and unsupported enforcers. Bind local permission to the exact
verified executable and process tree. Require `Verified` for every mandatory condition. `Failed`
and `Unknown` deny. Verify the role's actual controls before connectivity or secrets and throughout
use. An inherited socket, proxy or helper cannot bypass a protected sink.

Distinguish two failure modes.

- Controller evidence loss, including disconnect or Controller-only release, immediately blocks new
  admissions, launches, credential releases and deliveries until fresh authenticated evidence returns.
  Already-admitted work keeps its existing stream and bounded operations under local confinement.
  Use a 90-second Machine lease keyed by boot ID and epoch on monotonic CLOCK_BOOTTIME. Revalidate locally
  every 30 seconds and renew only the same admitted scope while local proof, hard limits and grant
  validity hold. Cap renewal at any earlier authority expiry. Continuing this lease needs no Controller
  connection and cannot mint new work. A local watchdog fences I/O at expiry even if the resident dies.
- A failed confinement probe, pinned address or route drift, local floor change or explicit revocation
  immediately fences the affected lease and isolates I/O. Stop the process if isolation cannot be
  maintained. Never wait for Controller expiry or retry unwrapped. Preserve local stop, hibernate,
  wipe and tombstone cleanup. Remote logout requires fresh admission.

- Verified-by: manual:Bypass Controller guards and require independent Machine refusal. Contrast Controller restart with local drift and watchdog expiry during active turns.

### ADDED req-v2a104: Schedule against separate specification, status and binding

Keep three independent axes per site. `AgentRuntime` selects agent behavior, `EnvironmentClass`
describes isolation (HostProcess | HostConfined | GuestVM | Isolate), and `Driver` implements the
environment (systemd | Firecracker | E2B | CfSandbox). Key compatibility by `(EnvironmentClass, Driver, Role)`.
Each entry declares required evidence and supported capabilities. Missing entries deny. A new
driver registers an implementation and entries without changing evaluator logic, Pi or Provider
manifests. Class names imply no ordering or trust.

| Record | Authority and contents |
| --- | --- |
| Spec | Host-owned HostFacts identify enrollment, trusted capabilities, classes, drivers, taints and resource ceilings. PlacementRequirements specify scoped required predicates, preferences, class, driver constraints and resource requests. SafetyFloor is derived independently. |
| Status | HostStatus reports authenticated HostConditions, supported versions, health, free resources and observation epochs. Never promote observed labels into HostFacts. |
| Binding | Immutable ExecutionBinding pins only per-role enrollment, class, driver kind, exact supply including Runtime generation, policy maximum under req-v2p703 and workspace scope. |
| Lease | A renewable fenced epoch binds instance ID, boot ID, compatible driver release, current floor digest, evidence, deadline and admission references. Advance the epoch on lifetime change and reject stale messages and permits. Keep approvals and reservations on effect records. |

For each host and resource dimension (CPU, memory, slots), Capacity is verified total. Allocatable
is Capacity less host/system carve-outs, capped by host policy. Reserved sums outstanding workload
claims including uncertain leases. Available is max(0, Allocatable − Reserved), bounded further by
verified current headroom. Reject unknown required dimensions. Sum colocated demands. Serialize claims
for both sites with budget admission and recheck local capacity before launch. Fence and release
partial preparations only after proving non-dispatch or termination.

Filter each site by its own role's floor and evidence under req-v2a105, compatibility, capacity,
taints and all Required predicates before Preferred scoring. V1 admits only typed equality,
set membership and resource minima over
registered facts. Maximize the sum of matched bounded integer weights, breaking ties by ascending
runtime then execution enrollment and environment IDs. Preserve Route order. Reject arbitrary tolerations including
`toleration: "*"`. Derive tolerations solely from trusted workload classification. Require every
`HostTaint` to pass.

| Taint | V1 rule |
| --- | --- |
| RuntimeOnly | Admit approved runtime and custody operations only. No direct native workspace or execution role. |
| Reserved | Require the exact host-assigned workload class. |
| Draining | No new bindings or increased claims. Allow fenced completion and local cleanup under current safety checks. |

Under req-4p2k7h retry readiness automatically. A fresh authenticated changed boot ID on the same
enrollment proves prior HostProcess termination. Release its concurrency and capacity claims while
retaining uncertain spend. Missing boot evidence proves nothing. Require exact termination evidence
for independent remote lifetimes. Mark lost turns interrupted and never replay uncertain effects.

After proven loss, automatically relaunch with fresh admission, reservations and epoch under
`pinned maximum ∩ current floor ∩ current policy`. Ignore later widening and retain every tighter
restriction. For binding compatibility refuse only if the intersection cannot satisfy the binding's
required guarantees or exact enrollment, supply or workspace no longer matches. Retry transient
readiness without human action. Resume pending explicit sends once. Never evict or substitute a
site on lease expiry, release change or host loss. Replacement requires separate admission.

- Verified-by: manual:Permute ties, race split claims and overload colocated capacity. Simulate reboot with changed and missing boot IDs. Verify same-binding recovery, old-epoch refusal and retained spend.

### ADDED req-v2a105: Apply scoped placement and network constraints across topologies

`PlacementScope { runtime, execution, descendants { runtime, execution } }` separates the Provider
site from workspace tools. Accumulate `InheritedRestrictions[role]` only from matching descendants
predicates, data and tool limits and denials. Runtime predicates govern supply roles including
Custody and Browser. Execution predicates govern workspace tools only, even when colocated.
`WorkspaceRestrictions[Execution]` carries workspace egress allowlists. For Runtime, Custody and
Browser the workspace may impose only explicit data or supply denials. Never copy a parent's
ProviderFloor, required network guarantees, destination permissions or
selected site. A Claude parent's Codex child can resolve to Workshop. Preserve authority ceilings,
workspace scope and shared budgets through req-v2p702 and req-v2a107 even on fork. Require distinct
Machines under req-pa7k03.

| Topology | Permitted flow |
| --- | --- |
| Colocated Native | Workshop or Attic runs both roles only when each independently passes. Keep workspace tools within their own rights. |
| Split Execution | A Workshop Codex or eligible Antigravity parent requesting Claude review resolves the child's Runtime to exact Studio and execution to a read-only scoped Workshop workspace. Attic may similarly host an authorized workspace. Relay only permitted inputs and results over an authenticated binding. Never project Provider credentials or clients to the workspace. A descendants.runtime rule excluding Studio blocks the review. A descendants.execution rule pinning Workshop permits that split. |
| Cloudflare Durable Object orchestrator + remote environment | DO may coordinate opaque intent and status under the Controller. Require Controller admission, authenticated remote enforcement and fenced receipts. No grant issuance, credential custody, direct Provider effect or implicit trust in the orchestrator. |

Compute `EffectiveNetwork[role]` independently, including helpers. Select `EnvironmentProfile[role]`
from the `runtime` entry for Runtime, Custody and Browser and the `execution` entry for Execution.
An execution-only profile adds no restriction to Runtime, Custody or Browser.

| Role | Intersection and mandatory evidence |
| --- | --- |
| Runtime, Custody, Browser | HostNetworkCeiling ∩ own ProviderFloor ∩ EnvironmentProfile[role] ∩ AccountRestrictions ∩ WorkspaceRestrictions[role] ∩ InheritedRestrictions[role]. Require authenticated enrollment, local floor, verified supply and role-specific kernel and network proof. Vendor-hosted sandboxes are permanently forbidden for restricted supply. |
| Execution | HostNetworkCeiling ∩ EnvironmentProfile[role] ∩ WorkspaceRestrictions[Execution] ∩ InheritedRestrictions[Execution]. Deny separate Provider credential or client projection and Matrix-issued Provider effects. A Workshop tool site never needs the Claude Runtime's Studio pin or static IPv4. Re-admit Provider-backed tools separately under their own supply role. |

Require host ceiling, role compatibility evidence, applicable Account and Workspace authority,
verified ancestry for children and every referenced profile. Missing required evidence denies.
An absent optional overlay (including an unselected EnvironmentProfile), inapplicable Account or
Workspace, or root's absent inheritance adds no restriction. Intersect allows, union denials and
required guarantees. Empty sets allow nothing. Reject unmet guarantees before launch and on reuse.

**Colocated Direct-Native Google Worker (Option 2A).** For an opted-in, single-user interactive
Google worker with validated direct-native colocation on Workshop/Attic and verified `NoPublicIpv6`
under req-v2a102, apply this exception to the isolation and destination rules below. Enforce
destinations on Matrix-issued Provider operations and launch arguments. Descendant workspace shells
share the unit's IPv6 firewall and retain workspace networking and setuid sudo. Matrix projects,
mounts and releases credentials only for the bound Account. The Machine refuses any substitution
of owner, Account or custody home.

Option 2A accepts the residual risk of trusting descendants running under the Machine's UID or
with sudo as local root on this single-user development host. They can reach other Account homes,
custody state and the host firewall. Matrix's projection checks provide no filesystem or firewall
isolation against that authority. All other roles retain strict isolation, including Studio split
execution, browsers, managed children, Automations, forks, swarm and workflow agents,
`managed-read-only` and read-only subagents. Never transfer this exception to a child Session.

Ordinary HostProcess shells on Workshop/Attic retain workspace networking for cargo, nix and git.
The destination denial here covers Matrix-issued Provider traffic. No claim covers arbitrary shell
packets. Enforce workspace restrictions or refuse the placement. Keep Provider material, clients
and privileged relay capabilities out of shell environments and mounts. For protected runtimes,
browsers and claude-deepseek enforce destinations across all traffic including DNS, redirects,
proxies and existing sockets under req-v2p904. Require verified mediation or equivalent isolation.
For claude-deepseek require an attested egress connector or per-unit network namespace enforcing
the block. This capability is optional in EnvironmentProfile generally and mandatory for that variant.

Default-deny unregistered drivers. A Firecracker guest requires independent image, boot, instance,
isolation and network proof. It inherits no physical Studio trust. For credential-free E2B or CfSandbox
Execution, pin the enrolled Matrix driver Machine as second enforcer. It alone holds the sandbox
API key, verifies local policy, creates and destroys instances, issues short-lived binding- and
epoch-scoped relay tokens, mediates relay and egress, and records authenticated provider API receipts
binding instance identity to the epoch. Require scoped mounts, verified isolation, revocation and
destruction receipts. Reconcile uncertain instances before replacement. Require driver evidence
instead of guest enrollment for this role. Reject unmediated paths and missing proof.

- Verified-by: manual:Exercise split review in both parent directions, absent optional and missing required profiles, shell builds and forbidden Provider calls. Admit fake remote execution with receipts and reject credential injection, stale tokens, unverified egress and guest trust inheritance.

### ADDED req-v2a106: Project call policy and Offering visibility from live admission

Use a revisioned Call Policy as typed P7 constraints. Restrict invocation classes, targets, tiers,
risk, effort, lineage and Offering sets, delegation depth, review rounds, quota windows and conserve
thresholds. Check resolved values including aliases under req-e1000d, req-cx63ra through req-cx63rc
and req-v2p905. Preserve explicit human gates and same-family exclusions. Missing required lineage
or approval denies. Apply observed quota gates under req-v2a107. Never silently substitute a choice.

For explicitly shareable schemas such as approved ordinary API keys, require a person-issued,
revocable Account Grant for non-owner use bound to principal, Account,
Credential, Entitlement, allowed tasks, Agents, Offerings, scope, limits and expiry. Intersect with
User ceiling and current owner controls. A member uses their own Agents and receives no access to
owner secrets, browsers, residency, Sessions or metrics. Preserve agent_initiated_use and the narrow
req-v2p906 exception. A grant cannot enable a forbidden tuple.

Count design and implementation reviews separately against both task/child and root owner_turn
budgets. Derive lineage and counters server-side. Retries with the same operation consume once.
Continuations retain release, tier, ceilings and counters. Forks and delegation cannot reset limits.
For each allowed fallback rebuild the entire intent and re-admit before effects, including paid
transition approval. Require proof of prior non-dispatch. Uncertain work blocks fallback.

Provider Cards, pickers and routing use the same evaluator, principal, context, revisions and live
facts. Filter unauthorized supply before listing, counting, searching or caching. Only fully eligible
Offerings are selectable. Show authorized blocked entries disabled with bounded reasons and incomplete
context as unresolved. Never promote unresolved supply into defaults. Preserve P9 manual-only and
tool-only visibility rules. Recheck on submit and reject stale selections without substitution.

- Verified-by: manual:Compare Card, picker, automatic and submitted results for equal intents. Change lineage, effort, quota, authority and owner turn between reads. Race the final review round across children.

### ADDED req-v2a107: Reserve shared budgets before effect and settle once

Extend P9 tool reservations and req-v2p907's ledger. A shared `BudgetReservation` records operation,
effect, dimension, window, bound, pricing revision, lease epoch, state and receipt reference.
Bind durable owner-scoped operation IDs to canonical intent digests. Allocate distinct child effect
IDs for distinct charges and attempts. Replay identical input from receipts and reject changed input.
In one serializable transaction recheck authority, observations and limits, reserve hard demand and
commit binding or effect reference and durable dispatch intent. Fence dispatch once per effect.
Apply owner, User, grant, Account, Entitlement, QuotaPool and ancestor constraints together on both
stores. Deduplicate identical pool/window dimensions. Preserve cumulative caps across policy edits.

- **Hard-reservable.** Reserve full enforceable worst case for USD, token caps, review rounds,
  concurrency slots and tool rate counts. Use checked integer USD micros rounded up at pinned prices
  including tools and maximum outputs. Reject unknown bounds, overflow and insufficient remaining
  limit after settled charges and open holds. Use authoritative window IDs and fenced concurrency
  leases. Expiry alone cannot free a still-running slot.
- **Observed-window.** For subscription QuotaPool percentages require a fresh matching observation
  when a conserve rule is configured, plus an atomic concurrency slot. Block if any active window
  meets or exceeds `defer_above_used_percent` or reaches its remaining-quota floor. A known blocker
  persists until reset. Block missing, invalid or stale samples, including those marked stale or
  older than 15 minutes (or a stricter limit). On block defer scheduled work or deny immediate use.
  Honor stricter failure policy. A legacy stale allow
  cannot override a required gate. Without a threshold no observation is required for this dimension.
  Record passive usage only. Unknown percentage consumption creates no cost hold or unknown-bound
  refusal. Independently applicable hard limits still apply.

On proven non-dispatch cancel the hold. On confirmed dispatch consume applicable rate slots and
settle each contribution once by matching receipt. Release unused spend only against authoritative
final accounting. On timeout, invalid usage, crash or ambiguous send retain the full unresolved
exposure, including across restart and rollover wherever it can still count. Reconcile by durable
receipt lookup without reissuing work. Where final usage remains unknowable, keep the hold or debit
the full bound once, marking usage Unknown. Never refund on timeout. Freeze further affected work
on contradictory receipts or overrun pending reconciliation. Expose settled, reserved, unknown and
remaining totals to the authorized owner without double counting.

- Verified-by: manual:Race shared pool slots and the final USD micro. Test threshold equality, stale and absent samples and passive subscription usage without spend holds. Crash before and after send, duplicate receipts, expire a live lease and roll the window with unknown usage. Compare both stores after copy.

### ADDED req-v2a108: Manage bounded profiles through Portolan and Matrix MCP

Register closed versioned JSON in req-v2c010 through req-v2c012. Bind immutable revisions explicitly
through P7 profiles and existing owner writers. Use stable owner-scoped IDs and expected heads.
No new policy interpreter or writable host config. Preserve req-cf3w93 at both Service gates.

| Blueprint | Bounded B fields |
| --- | --- |
| `placement-profiles/<slug>/placement-profile.json` | PlacementScope, Required, Preferred, resource requests within authorized limits |
| `call-policies/<slug>/call-policy.json` | Allowed subsets and lower limits from req-v2a106, including conserve and review bounds |
| `environment-profiles/<slug>/environment-profile.json` | Independent optional `runtime` and `execution` entries, each with acceptable classes and drivers, isolation requirements, mount and network restrictions and required egress capability. No fallback between entries. |

C (Sovereign, Card-only) holds grants, positive ceilings and approvals. H (Host) owns enrollments,
trust, taints, enforcement and floor files. S (Secret) holds credentials and custody material.
X (Evidence) keeps raw observations, attestations, reservations and accounting records outside
Blueprints. Expose only authorized derived summaries. Never import authority through defaults,
deletion, references or restore.

Discover `matrix.query({ ref, facet: "placement" | "eligibility" | "budget" })` within matrix_read
as a scoped Card facet projection under req-v2q004. Placement explains required filters, preferences,
site roles and evidence freshness. Eligibility explains Offering decisions and unmet gates. Budget
reports applicable limits, holds and remaining headroom. Preserve paging, visibility, revision and
byte bounds. No raw addresses, proof bytes, secrets, hidden candidates or new resident tools.

Use matrix_execute for scoped plan/apply via the same Portolan compiler, audit and outbox. Bind
operation ID, actor, owner, base, expected revisions and plan digest. Reauthorize and compare
resolved effects including dependencies at apply. Agents may only narrow. Require a Human with
fresh plan-bound Cardea step-up for bounded widening or incomparable changes. Reject unknown impacts
and out-of-bounds edits. Person-only actions expose at most ask_owner. Return conflict without writes
on drift and resolve uncertain outcomes via matrix_receipt. No request or receipt bypasses admission.

- Verified-by: manual:Round-trip each schema. Reject mixed-bucket patches, indirect widening, stale bases and cross-owner facets. Verify exact replay and redacted parity between UI and MCP.

## Verification

For the draft run Vasco check and check-diff against origin/main. Before enabling each wave require
the anchors above, check-compact, test-postgres, copy and rollback rehearsals and independently
authorized host receipts. Extend anthropic_never_leaves_floor across the full P0 audit using isolated
fixtures without upstream traffic. Instrument launch, secret release, dial, tool, dispatch and ledger
boundaries. Every refusal must show zero prohibited effects.

| Fault injection | Required observation |
| --- | --- |
| Wildcard toleration, copied Studio labels, duplicate enrollment, high preference on ineligible site | Reject invalid input or exclude site before scoring. |
| Missing or changed floor digest, replay, 89s then 90s, lost connection, boot, route or policy change | Valid unchanged evidence may pass at 89s. Expiry or invalidation fences new admissions immediately. |
| Flip each Guard A/B and Machine result independently, forge Controller allow, omit manifest network, reuse old browser | Only unanimous verified admission passes. Local denial survives bypass. |
| Controller-restart-during-active-turn on Claude and Antigravity for longer than 90s | Existing confined turns survive local renewal. No new launches, deliveries or secret releases until fresh proof. Inject local probe failure, route drift, policy change or revocation and require immediate isolation. |
| Relax policy, reboot with fresh authenticated boot ID | Relaunch automatically on the original binding under its pinned maximum. Verify newly allowed tools remain unavailable and uncertain effects stay fenced. |
| Colocated interactive Antigravity on Workshop/Attic | Admit both roles. Run git, nix and sudo under NoPublicIpv6. Verify the bound home is reachable. Reject Matrix-issued cross-account projection and swapped owner, Account or home. Verify read-only children receive no exception. |
| Workshop with descendants.execution = {Workshop} and Git/package-only egress via WorkspaceRestrictions, execution-only EnvironmentProfile or both | Enforce the allowlist on read-only Workshop execution while Claude review succeeds on Studio. Deny when descendants.runtime excludes Studio or the workspace explicitly prohibits that supply. |
| P10-B resume-pre-P10-session, required_policy_schema IS NULL | Resume without snapshot from recorded limits. Verify one linked admission and reservation per effect, unchanged legacy bytes and placement. Reject ambiguous provenance. |
| P10-B resume-pre-P10-session, required_policy_schema = 1 | Resume with a valid snapshot and linked admission only. Refuse a missing session_agents row, null digest or missing or corrupt snapshot. Reject unconfined protected work in either cohort. |
| Non-owner grant, delegated child or Automation on each owner-only schema | Controller rejects non-owner use at each gate. Machine independently rejects swapped owner, Account or custody home. Confirm unattended approved owner runs and reboot recovery, plus a shareable API control. |
| Firewall-only unit or legacy label offered as NoInet6Sockets | Deny Anthropic and protected browser use. Verify eligible Google worker sudo and public IPv6 denial on Workshop/Attic. Require idle cycling receipts for incompatible workers. |
| Pi OAuth alias, mixed Google homes, IPv6 socket escape, unverified variant, sandbox substitution | Refuse before custody or traffic. Verify confined official Studio and permitted ordinary controls. |
| Paid fallback, fork or continuation widens scope, approval, lineage or tools | Reject escalation. Preserve original binding, root counters and holds. |
| Unknown cost at cap, concurrent final slot, duplicate receipt, crash during split preparation | No oversubscription, double settlement, automatic refund or uncertain retry. |
| Downgrade loses a guard, reader or lease across reboot | Freeze survives. Reject unsafe downgrade. Restore exact bindings and reconcile before reopening. |

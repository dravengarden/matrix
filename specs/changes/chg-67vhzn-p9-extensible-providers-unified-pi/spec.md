# P9 Unified Pi Runtime & Extensible Model Providers

## Context

Pi can reach official Anthropic and multiple sellers of one DeepSeek model. Package and model labels
cannot determine custody, placement or billing. This high-risk draft authorizes no release.

## Options & Trade-offs

Per-seller packages duplicate Pi. Arbitrary proxies obscure credential custody. Choose signed data and
closed adapters, accepting code changes for novel transports and manual curation of shortlists.

## Decision & Invariants

This architecture draft owns no production paths. At close modify the host contract in
`specs/domains/provider-contracts.md` and collect all ADDED requirements in
`specs/architecture/model-supply.md`. Register the latter for providers, accounts, state, execution,
model-routing, agent-api, observability and web when implementing the corresponding waves.

Adopt four layers in req-v2p901. Supersede the product naming and Backend definition proposed in
chg-x6anpd req-v2c001. Read its Vendor and the same term in P1–P8 as Provider, including same-Provider
grouping in req-v2p601. Reconcile the staged glossary and copy lint at close. Keep infrastructure keys,
historical IDs, signed package identities and approval records intact.

Apply the four planes of the Unified Runtime Policy Model independently. Floor limits custody, hosts and
egress by Credential realm (issuer) and all Contact realms (actual destinations including auxiliary
traffic). Model maker identifies authorship only. Compatibility checks Runtime, schema, Protocol and
capabilities. Authority intersects req-v2p702, lineage Model Gate, grants and Entitlement spend and
quota. Tuning selects preferences within those bounds. No plane can waive another. Preserve chg-qrmhf1
coverage even without credentials.

## Migration / Compatibility

1. Require verified P2/P3 dual enforcement, P4–P8 bindings and the P0 cron/Trigger dual reader before Pi
   consolidation. Trigger delivery remains separate work. Inventory pins, Sessions, native conversations,
   keepers, workers, queues, binding snapshots, MCP plans and credential generations.
2. **P9-A** ships additive readers and copy parity before writers, Cards, tuple rules, destination and
   BYOK guards, then unified Pi and Cloudflare Workers AI with DeepSeek. Prove all Protocols and
   restricted refusals before activation. Keep every legacy `matrix-pi-*` package and its installed
   generation. Map signed legacy tuples uniquely for display. Leave ambiguous bindings on their original
   path and refuse new conversions. Opt in future work by explicit revision or req-v2p502 replacement
   when the frozen pair changes. Never retarget aliases, active or queued work, snapshots or recovery.
   Require owner-approved chg-qrmhf1 Option 1 (commit `4a0ae4ef8`) for Antigravity. Preserve independent
   legacy pins. Stage Ultra’s separate multi-host rule under a durable admission freeze before enabling
   it on either side. Older policies unable to express it must deny Ultra.
3. **P9-B** adds OpenRouter with large catalogs, lineage gates, auto fence and Serving Host controls,
   then Relace Fast Apply and Embed with capped grants, then Custom Endpoint only after descriptor and
   destination tests pass. Complete Settings and Usage. Compare continuity inventory across each
   activation and restart. Stop on drift. Defer incompatible changes to idle. No worker recycling, wire
   break, implicit worker pin advance or replay.
4. **Class B** for both waves. Before downgrade persist a restart-safe freeze on affected launches,
   queued delivery, jobs, tools, probes, refresh and usage. Drain effects and retain uncertain
   reservations. Keep additive data, exact pins, host arguments and both guards through P10 and the
   approved P11 retirement barrier. Require equivalent enforcement and snapshot reads or independently
   disable affected work across every old path. Otherwise refuse downgrade. Reopen only after fresh host
   evidence, refusal tests, inventory and receipt reconciliation. Never convert a new binding to legacy.

## Delta

### MODIFIED req-6m3v9a @ sha256:554d31e0cc61: Provider-agnostic host (CR-1, CR-2)

Core owns shell, scheduling, lifecycle, persistence and typed extension interfaces. Ordinary UI names
Model, Provider and Runtime. Keep adapter, protocol and package details in setup or diagnostics. Retire
Vendor from product copy. Confine legacy `provider_id` (Plugin package name) to internal wire and DB
compatibility. Use `provider_key` for the supply authority.

Codex, Claude Code, Antigravity, Grok, Codex DeepSeek and Claude DeepSeek are independently versioned
Agent Provider Plugins. Their manifests select runtime and presentation. Code intelligence is a separate
Plugin kind.

Source: `plugins/*/plugin.json`, `components/provider-sdk/src/lib.rs`,
`components/provider-ui/src/index.ts`.

- Verified-by: `test:web/src/providerSdk.test.ts::Machine Plugin inventory projects only Agent capability entries`
- Verified-by: `test:web/src/providerSdk.test.ts::Machine Provider UI resolves the exact installed package`
- Verified-by: manual:Compare Pi and native product labels with package identities across Settings and Session history.

### ADDED req-v2p901: Bind supply independently of execution

Use four layers. Runtime Protocol is native, openai_chat, openai_responses or anthropic_messages. Tool
transport embeddings_v1 is never an Agent Backend.

1. Provider owns Endpoints, closed Protocol/Auth/Discovery/Usage profiles, links and optional
   infrastructure Floor. Distinguish Anthropic, OpenAI, Google, DeepSeek, Cloudflare Workers AI,
   OpenRouter, Relace and each owner-scoped Custom Endpoint by stable key.
2. Account groups one user-owned Identity, Credential and Entitlement with Quota Pool under one Provider.
   Keep multiple access rows distinct within a group. Separate organizations, upstream accounts and
   regions get separate Accounts. Grouping never changes custody or the selected billing row.
3. Model owns canonical ID, maker and lineage. Offering binds Provider × Model to remote ID, Endpoint,
   Protocol, pricing revision, context window, data policy, capabilities and one task from agentic,
   apply, embed, rerank, search, compact or image. Record each capability's provenance as Declared,
   Discovered, Verified, Unsupported or Unknown. Distinguish supply variants by Offering ID. Preserve
   unclassified models with Unknown lineage.
4. Backend is Runtime × Protocol. Reserve native for signed integrations. Lock official Claude Code to
   Anthropic, Antigravity to Google and Codex to OpenAI. Isolate separately signed variants under
   req-6m3v9f. One Pi serves OpenAI API, Anthropic API, DeepSeek, Cloudflare Workers AI, OpenRouter,
   Relace and Custom Endpoints via openai_chat, openai_responses or anthropic_messages. Intersect signed
   adapter support, task, Account schema and Offering capabilities. Require Verified evidence for
   automated use and safety-critical features. For manual use accept Declared or Discovered functional
   support after warning. Negative or conflicting evidence denies. Agent fixes one (Runtime, Account)
   including immutable Credential and Entitlement. Each revision selects one default within a finite
   allowed Offering shortlist for that Account. Route orders Agent candidates.

Persist immutable Provider, Model and Offering revisions and Agent shortlist edges with exact references
in PostgreSQL, SQLite and the store copier. Use model::short_id for new entity IDs, owner-checked
references, expected-head writes and retained history. Pin descriptor digest, Endpoint, Protocol, supply,
policy and billing revisions in req-v2p703. Never auto-adopt catalog changes. Expose provider, model and
offering Cards with paged facets and Account, Runtime and Agent links under req-v2q004 and req-v2p802.
Classify under req-v2c010. Keep trust H, secrets S, account authority C, raw usage X and bounded
shortlist choices B. Use scoped MCP discovery, existing writers and receipts. Expose only ask_owner for
person-only actions.

- Verified-by: manual:Copy both stores, rotate a catalog, resume pinned Pi, reject cross-owner edges and compare paged UI/MCP Cards for leaks.

### ADDED req-v2p909: Qualify custody by supply and classify each Account

Extend req-rf4wr3 with `supply_v1(Runtime, provider_key, CredentialSchema)` alongside Backend, owner,
Account, custody and generation. Bind and verify it in every sealed apply/wipe proof, signed launch
frame, projection, auth home, retention, renewal, usage and recovery lookup. Partition homes and keys by
this identity. Reject unsupported readers, missing fields or mismatches before access. Only pre-P9
records retain original Backend semantics, signatures, paths and recovery. Never infer supply from shared
Runtime × Protocol.

Before every admission including fallback resolve agent_initiated_use from the signed Account method and
exact Credential schema. Missing metadata or conflicting evidence means deny even with an explicit allow.
Never use the package-wide all-methods-are-API-keys fallback in agent_use.rs. Only after proof apply
owner policy and chg-2jrrag req-ap7s01 defaults (API deny, subscription allow).

- Verified-by: manual:Swap proofs, homes, projections and recovery keys between two pi/openai_chat Providers and require denial without wipe. Resume a legacy worker. On mixed Pi compare missing and contradictory metadata with a proven subscription and API key.

### ADDED req-v2p902: Extend Pi with signed data

Tier 1 reserves code for native, OAuth, subscription and proprietary integrations. Tier 2 installs
signed, versioned data descriptors through the trusted release verifier independently of Pi. Require
trusted signer, unique namespace, schema, digest and monotonic revision. Reject collisions with
built-ins, rollback, unknown fields, scripts, arbitrary headers, executable templates and any Floor
declaration or override.

Use the three Pi inference protocols or tool-only embeddings_v1, auth bearer or api_key, discovery static
or openai_models, usage reported_tokens or none. Select fixed host implementations only. Permit bounded
labels, HTTPS links, Endpoint origins and fixed paths with validated Account ID segments, field schema,
catalog and pricing data. Treat discovery as untrusted suggestions. It cannot change origin, credentials,
lineage authority, grants or shortlist. Ship Cloudflare Workers AI, OpenRouter and Relace this way. Tier
3 takes owner-only Base URL, Pi Protocol, vault Key and explicit model list under the same validation
with static discovery. Changing origin requires fresh credential binding and owner confirmation.

- Verified-by: manual:Install a fifth standard API Provider with one signed descriptor alone. Test connection, selection and launch with unchanged Runtime packages, Settings IA and New Session. Reject unsigned, stale and Floor-bearing variants.

### ADDED req-v2p903: Enforce compiled Floor and compatibility rules per tuple

Extend req-pa7k01 and chg-qrmhf1 req-v2f001. Effective Floor = Provider Floor ∩ (Provider, Runtime,
CredentialSchema) Rule ∩ every Transit Credential Floor. Controller and Machine independently require
compiled compatibility and host-owned authorization before save, placement, custody, launch, reuse and
each effect at their respective boundaries. Host policy may only narrow. Neither signed descriptors nor
Custom Endpoints may declare or relax rules. Resolve from trusted registration, signed generation,
Account and exact schema or a closed operation mapping. Never infer from model, Protocol or caller. Deny
missing or conflicting evidence and every unlisted anthropic or google tuple. Family notation denotes
typed schemas, never configurable wildcards.

| (Provider, Runtime, CredentialSchema) | Mandatory decision |
| --- | --- |
| `(anthropic, pi, anthropic.*oauth*)` | Hard deny via compiled FORBIDDEN_SCHEMA_RUNTIME in Controller and Machine, including all Claude subscription aliases and future OAuth versions. Pi accepts only explicitly listed Anthropic API keys. |
| `(anthropic, pi, anthropic-api-key-v1)` | Exact enrolled Studio pin, static IPv4 and lifetime ipv4_only_v1 kernel confinement. Default agent_initiated = false. |
| `(anthropic, claude-code, claude-code-auth-v1)` | Same Studio, static IPv4 and ipv4_only_v1 kernel requirements. machine_native only, no portable replication. Require UnsetEnvironment=ANTHROPIC_BASE_URL and clear inherited endpoint and credential overrides. |
| `(non-anthropic-provider, claude-code, api-key)` | Only individually verified signed variants such as claude-deepseek. Require isolated runtime home, zero Anthropic credentials projected and enforced denial of all Anthropic egress including telemetry and auxiliary clients. Block unverified variants even on Studio. |
| `(google, antigravity, antigravity-auth-v1)` | Apply owner-approved chg-qrmhf1 Option 1 and the Google host checks below. Personal consumer subscription only, no Vertex or API keys, sharing, switching or synthetic keepalive. Require a single-member-per-family IPv4-only sealed browser under req-zvd62w and req-9d9b13. |
| `(google, pi, pi-google-ai-ultra-v1)` | Require the Google host checks below under a separate compiled Ultra rule. Isolate schema, home, storage and renewal from Antigravity. Never reuse credentials across runtimes. Pre-warm defaults off. Require explicit owner opt-in and an independent per-Account rate limit. Never synthesize history. Auto-stop on 429 or exhaustion. |
| `(google, pi, gemini-api-key-*)` | Deny until each version has a distinct compiled API-key schema and explicit host Floor. Never accept Ultra or Antigravity credentials. |
| `(openai, pi, openai-api-key-v1)` and `(deepseek, pi, deepseek-api-key-v1)` | Compiled direct API bindings only to their respective built-in origins. Floor::None, paid API default deny. |
| `(ordinary-descriptor, pi, ordinary-api-key-v1)` | Apply the compiled ordinary rule below. Scope the typed key to the registered Provider. |

For both Google subscription rows require explicit enrollment within studio/workshop/attic, the host-owned
antigravity-runtime tag, exact floor_file_digest over local policy bytes for that enrollment and lifetime
ipv4_only_v1 kernel confinement. A tag alone never grants Ultra or Antigravity access.

Grant Floor::None to a trusted signed and registered ordinary Provider descriptor or separately
owner-registered Custom Endpoint on Pi only with a typed ordinary API key, no protected Credential or
Contact realms and successful req-v2p904 checks. This includes OpenRouter, Cloudflare Workers AI and
Relace using own credits or keys on Pi, even Claude via OpenRouter or third-party anthropic_messages. No
Anthropic or Antigravity Studio or IPv4 limits apply on Workshop, Attic or Studio. Keep paid API default deny.
Reject every unclassified tuple.

Keep both guards, fresh egress_facts and verified process enforcement for confined tuples. Bind secrets
to issuer and audience. Hard-forbid Anthropic BYOK forwarding through any intermediary including
OpenRouter and Cloudflare AI Gateway without override. Reject foreign references, restricted tokens in
third-party fields, forwarding options and unverifiable transit before save or use. Never grant
Floor::None from an unknown tuple.

- Verified-by: manual:Run every row and P0 path on all three hosts. Deny both Google rows on an unauthorized host, wrong digest, stale facts or IPv6 escape. Swap Google schemas, inject OAuth aliases and BYOK, test variant isolation, second browser member and 429 stop. Require zero denied effects and successful own-credit controls.

### ADDED req-v2p904: Reserve restricted destinations and prevent SSRF

Maintain a host-controlled registry of restricted API, login, OAuth, refresh and usage destinations
including api.anthropic.com, official auth hosts and aliases. Only the matching built-in integration
under its Floor may use them. Deny incomplete registry evidence. Validate all descriptor and Custom
destinations at import/save and again at the actual connector for test, discovery, usage, tools and
inference. Canonicalize HTTPS host, IDNA, trailing dot, port and path. Reject ambiguous encodings,
userinfo, IP literals, arbitrary proxies and reserved names or subdomains. Check CNAME chains and every
A/AAAA result. Deny mixed or non-public answers including mapped addresses, metadata and local networks.
Pin the checked address to the socket with original TLS name verification. Recheck on reconnect and
reuse. Disable automatic redirects, validate each Location and refuse redirects before forwarding
credentials or content. Never grant trust from a shared CDN address. Apply this guard before secret
release and on every outbound path, including discovery-supplied URLs. Reject any destination outside the
bound origin for third-party requests.

- Verified-by: manual:Use isolated DNS and HTTP fixtures for reserved aliases, rebinding, mixed answers, redirect chains and shared CDN controls. Assert no denied dial or credential disclosure.

### ADDED req-v2p905: Reauthorize each Route candidate

Use `(offering_id, offering_revision)` throughout Agent shortlists and defaults, overrides, aliases,
Route resolution, creation previews, submission and persisted bindings. Translate a legacy model-only
request or override only on a unique authorized shortlist match. For new work recheck the exact pair
against the current authorized revision before effects. Reject stale, absent or ambiguous matches without
substitution. Keep pinned recovery on its original revision.

Extend req-v2p503 and req-6m3v9g. Use a trusted revisioned mapping from Offering to Model.lineage. Exact
identifies a model revision. Family identifies only the family and applies its strictest possible gates.
Unknown grants no equivalence. Never match by string similarity. Only Exact may substitute for the same
model. Preserve explicit choice and same-family review exclusion across Providers. Enforce human
approval, Fable request, Astra effort and risk ceilings on resolved lineage and effort. Deny unresolved
mandatory gates. Unmapped, openrouter/auto and untested Offerings require explicit owner manual selection
per use, never default, Route, Review, delegation or Automation. Manual use cannot waive a gate. Treat
dynamic targets as Unknown.

Before each fallback repeat permission, lineage, capability, initiation, placement, Floor, destination,
data policy, quota and spend checks from scratch. Require prior explicit owner authorization for a
Subscription to Paid API transition scoped to Route revision, target and cap. Otherwise stop. Advance
only before effects or on proven non-dispatch. Never retry uncertain work. Record candidate refusals and
selected revisions. Keep continuations pinned. Call the downstream inference node Serving Host. Enforce
optional host and data-policy pins before sending. Refuse unenforceable pins or relaxation.

- Verified-by: manual:Preview two same-model variants differing in endpoint, price and ZDR. Reject ambiguous legacy and stale submissions. Replay a relabeled same-family reviewer, gated Fable and Astra aliases, auto, revoked second candidate, unpinnable host and unapproved paid fallback. Check refusals before dispatch.

### ADDED req-v2p906: Grant one specialized operation

Bind non-agentic Offerings under Skills & MCP to a revisioned tool under req-v2p701. Reuse the service
Account, Entitlement and usage ledger. Bind Relace fast_apply via openai_chat and Embed separately. Keep
paid API `agent_initiated = false` by default under chg-2jrrag (denied agent_initiated_use). Permit a
separate person-only revocable grant for this invocation class only. Bind owner, Agent revision, tool
revision, task, Offering ID and revision, Credential, Entitlement, expiry and finite cumulative USD cap
with explicit confirmation. Never change the Account switch or authorize spawn, general model use or
sibling tools. Explicit blocks and narrower limits win. Recheck at dispatch. Reserve worst-case cost
atomically against all caps by operation ID before use. Deny unknown bounds, retain uncertain holds and
settle once by receipt. Require this enforcement before enablement even if P10 general grants are
pending.

For Relace Embed require Verified task=embed and tool-only embeddings_v1. POST JSON to the bound
embeddings path with model=remote ID, input=nonempty array of nonempty UTF-8 strings and
encoding_format=float. Require HTTP 200 JSON with matching model, data entries {index, embedding}
covering each zero-based input index exactly once with finite numeric vectors of the verified dimension,
and nonnegative integer usage.prompt_tokens. Allow only optional object=list at root, object=embedding
per entry and usage.total_tokens equal to prompt_tokens. Reject unknown fields. Bound batch and bytes by
verified profile. Bill input tokens at pinned price per million. Hold uncertain costs on invalid replies.
No chat fallback.

- Verified-by: manual:Run an authorized Embed fixture, reconcile token cost, reject duplicate indices and wrong dimensions, and deny fast_apply under the Embed grant.
- Verified-by: manual:Race Relace Apply against its last budget, revoke before dispatch, retry after crash and prove Embed, Compact and child sessions remain denied.

### ADDED req-v2p907: Attribute passive spend to the billing Account

Extend req-v2p602 with a passive local ledger keyed by owner, effect receipt and contribution. Record
billing Account, entitlement, offering, model, runtime, agent, pricing_revision, optional downstream_host
when reported and cost_provenance Reported, Estimated or Unknown. Prefer reported cost, else price
measured quantities at the pinned revision, else show Unknown, never $0. Preserve missing historical
dimensions. Deduplicate retries and reconcile tool charges separately from turn counts. Keep Subscription
windows separate from API USD. Default Usage to billing Account with Accounts / Providers / Models /
Agents switches.

- Verified-by: manual:Reconcile shared pools, missing prices, host-present and host-absent receipts, duplicated tools and regrouped history across all four views.

### ADDED req-v2p908: Set up supply once and launch by Agent

Keep the six req-v2p801 destinations Agents, Accounts, Skills & MCP, Machines & Placement, Usage and
Automations. Accounts → + Add account searches Official, Provider Presets and Custom Endpoint together.
DeepSeek returns direct, Cloudflare Workers AI and OpenRouter. Render schema fields including Cloudflare
Account ID and API Token. Run an explicit guarded connection test and discovery, page results and require
individual shortlist choices. Never offer Enable all. Offer quick Create Agent only with an eligible
default. Never generate Agents per model. Only agentic Offerings appear in primary and New Session
choices.

Use “Model · via <Provider> · on <Runtime>” everywhere. Omit via for equal maker and Provider keys, as in
“Claude Opus · on Claude Code”. Otherwise show e.g. “DeepSeek · via Cloudflare · on Pi”. Preserve
req-v2p803 Agent + Workspace with optional shortlist override and server-side revision recheck. Never
expose separate Provider or Model tabs or silently replace a lost choice.

- Verified-by: manual:On desktop and mobile search DeepSeek, test Cloudflare, shortlist two of 200 OpenRouter models, create one Agent, reject a stale override and verify Apply appears only under tools.

## Verification

Run Vasco check and check-diff against origin/main. Before cutover require the fixtures above,
anthropic_never_leaves_floor, check-compact, test-postgres, copy and rollback rehearsals, Card budget and
isolation checks, and separately authorized host and continuity receipts.

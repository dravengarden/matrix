# P4 Unified query engine and Resource Cards v1

## Context

P0 (chg-x6anpd, req-v2c004) fixes projection and resident tool budgets.
P1 (chg-79p4s4) supplies identity readers. C0 (chg-grxpr4) supplies field
ownership. Extend req-g10002 and req-g10004 within matrix_read. At 7f2e42509
`src/agent_mcp/discovery.rs` defines the tool, and
`components/server-agent-api/src/server/agent_api/sandbox.rs` selects Blitz.
`components/codeact-runtime/src/blitz.rs` and
`components/codeact-runtime/src/lib.rs` supply runtime and broker limits.
The query API, checker and tighter read budgets below are proposed.

## Options & Trade-offs

One closed data structure gives the broker a canonical cache key and cost
bound. A fluent builder adds intermediate states. GraphQL and string
micro-DSLs require another parser. Exclude all three. Test two thin spellings
because model accuracy and checker latency can outweigh shorter prompts.

## Decision & Invariants

Treat projection isolation as high risk. Even a count or spelling correction
can disclose a hidden Account. Filter before planning observable results.
Keep sync state, declared values, accepted definitions and observed effects
separate. The broker owns authorization even when the checker succeeds.

### Empirical release decision

(A) uses `matrix.query({from:"agent",where:{state:"ok"},take:4})` with four
shallow overloads. (D) binds one singular kind as in
`matrix.agent.find({where:{state:"ok"},take:4})`. Its get and diff supply
typed refs or a kind and its describe supplies the kind. Use the same domains
discovery for both. Lower one-to-one to A before validation. No chaining.

Freeze a versioned set of 40 tasks before measurement, eight each for
discovery, indexed filtering, Get/expand, source comparison and stream or
post-processing. Include typos, nulls, denied neighbors and over-budget
requests with expected answers or safe refusals. Run every supported model
family on the same fixtures in all eight cells of A/D × tsgo on/off ×
strictNullChecks on/off. With checking off retain the null profile for
offline diagnostics only. Pair seeds and model versions, randomize cell
order and record first-turn correct completions, false blocks, broker calls,
tokens and p50/p95 wall time by family. Require identical authorization and
budget outcomes and zero false blocks on valid programs. Disqualify unsafe
cells. With no passing cell defer rollout. Otherwise maximize worst-family
first-turn success, then overall success, then minimize p95 and tokens.
Break exact ties in favor of A, checker on, strict null checks off. Publish
fixtures, results and winning profile before freezing the sole taught surface
in `help:"query"` (≤1 KiB UTF-8). Keep A as the wire AST in every case.

## Migration / Compatibility

Ship P0's Agent, Account, Machine and Session projections first after P1.
Enable remaining v1 kinds only with registry entries and tested adapters.
Keep matrix_status, matrix_read, matrix_execute and matrix_receipt definitions
byte-identical. Preserve legacy globals and `help:"cards"` ≤1.5 KiB.
Compile `matrix.cards.*` kinds/describe, list, get and facet to Describe,
Find and Get in the same Rust evaluator. Map live flags to authorized live
projections. For side-effect-free resolve use the existing resolver and
project its authorized references through Get with shared accounting.
Retain Role Card meaning and routing locks from chg-tn61bc. Passive usage
from chg-090g6s never authorizes an upstream probe or grant.

Shadow-test equivalent projections on fixtures before opt-in, then enable by
kind. On rollback disable discovery and new calls together, invalidate
incompatible revisions and cursors, retain existing scoped read operations
and receipts. Checker rollback alone cannot change broker decisions.

## Delta

### ADDED req-v2q001: Evaluate one closed pull query

Accept exactly one of these JSON roots. Reject duplicate keys, unknown
options, conflicting selectors, wrong types and unsupported source/facet
pairs before adapter I/O. All roots permit optional `explain:true` for a
dry plan with authorized projection, index and worst-case cost only.

| Root | Allowed options and result |
| --- | --- |
| `from: Kind` | source, where, select, expand, take, cursor. Find returns ordered index items, total, refine and optional next. |
| `ref: Ref` or `ref: Ref[]` | source, select, expand, ifRev. Get returns a Card or 1–8 same-kind Cards in input order with per-slot not_found. Single ref may instead specify facet with select, take, cursor and stream-only since. |
| `diff: [Source, Source]` | Required kind, optional where, select, take, cursor. Compare left to right by stable ref. Return added, removed and changed projected fields with both revisions. No expand. |
| `describe: "domains"` or `describe: Kind` | Kind accepts optional facet and pointer. Return bounded text for the visible registry. |

Ref is `kind:id` with legacy IDs preserved. Source is a flat string, default
`live` (effective observation), `accepted` (committed desired state),
`main` (local exported tip), `proposal/<name>` (authorized isolated snapshot)
or `commit:<oid>` (full repository object ID of a reachable permitted commit).
Permit only C0 slug names, no revision expressions. Pin snapshots for each
request. Never expose Git objects or paths. Main returns
`{acceptedRev,mainRev,pushRev,sync}` with last confirmed push or null and
sync equal to current, export_pending, push_pending or quarantined in order
of precedence quarantined, export_pending, push_pending, current.
No remote configured means no push pending. Never substitute live for an
unavailable historical source. For accepted versus live classify each
difference by evidenced cause in priority order external_unavailability
(missing dependency), policy_narrowing (enforced ceiling), runtime_override
(explicit override), pending_activation (awaiting declared activation),
definition_drift (remaining mismatch). Require visibility on both views
before revealing changes, including authorized tombstone evidence for absence.

`select` is a nonempty flat array of distinct registered dotted leaf paths
relative to the projection. Forbid dots and slashes in field names. Map
segments to RFC 6901 tokens escaping tilde as ~0. Reject wildcards including
* and **, array indices and implicit heavy objects. Default to bounded L0,
L1 or named facet page respectively, with L0 changed fields for Diff.
Retain ref and revision metadata. Find stays L0. `expand` is a separate map
from indexed relation to `{select,take}` on target leaves with positive
integer take within registered cardinality. No recursive expansion.

AND all `where` entries on indexed paths. Accept a typed scalar for equality,
a nonempty array of ≤16 scalars for IN, an inclusive range with gte and/or
lte, a nonempty literal prefix or not of a scalar. Reject mixed operators.
Reserve `link:{rel,where}` for one existential indexed hop with scalar-path
predicates on the visible target and no nested link. No OR, regex, SQL or
scan fallback even at take 1. Require an index for the complete plan.
Use stable ref order as tie-breaker for each declared index. Pages carry
opaque next only when more results remain. Append-only stream facets accept
an exclusive since position and take in increasing durable sequence order.
Start at earliest available when omitted, report expired positions and
bind continuations to the initial high watermark. Query never subscribes.

- Verified-by: manual:Golden-test all four roots, alias equivalence, malformed paths, pinned historical visibility, five drift causes and gap-free stream pagination

### ADDED req-v2q002: Generate compact discovery and optional semantic checks

Generate discovery, checker declarations and Rust validation from the same
versioned registry. Return native UTF-8 text for Describe, ≤1.5 KiB per kind
or domains directory, ≤2 KiB per facet and ≤512 B per RFC 6901 pointer into
the selected kind or facet. List visible kinds in domains. Emit compact TS
`type` stubs for `<Kind>Index`, `<Kind>Card`, `<Kind>Where` (indexed only),
`<Kind>Select` (visible non-secret paths) and `<Kind>Expand` (one-hop caps)
with facets, sources and limits lines. Detail only the requested subtree on
drill-down. Reject overlarge generated definitions in CI. Never inject full
.d.ts into prompts or add resident bytes. Reserve JSON Schema 2020-12 for
portolan disk and IDE validation.

Run matrix_read size and syntax gates, optional warm tsgo pre-check, then
existing Blitz esbuild and workerd V8 isolation, mandatory Rust Broker
validation, RBAC and budget reservation before resource adapters. Keep
sandbox startup failure closed. No Bun fallback, deno_core or rusty_v8.
First prototype typescript-go LSP/IPC on Hawk and publish warm p50/p95,
cold start and crash/restart stability under concurrent workloads. Use a
persistent isolated checker with 150 ms deadline (permitted 75–300 ms).
Timeout, crash, unavailable service or uncertain diagnostics fall through
to normal sandbox execution. No checker decision grants access.

Use a closed virtual filesystem, immutable ambient .d.ts and noLib micro-core
including Array, Promise, Map, Set, JSON, Math and String. Disable imports,
plugins, host files and network. Partition warm state by visibility profile,
reset program state between requests and cache completed diagnostics by
(code_hash, dts_rev) including profile, compiler and options in dts_rev.
Set noImplicitAny, noUncheckedIndexedAccess and noUnused* false. Use the
benchmarked strictNullChecks choice. Block only confirmed user-code 1xxx,
2304, 2339/2551, 2353/2561 and, inside matrix.* call arguments only,
2345/2322/2554. Preserve typed result inference to catch
`items.map(x => x.facts.rntime)` before I/O. Suppress ambient gaps and
cascades. Return at most three one-line errors or structured Diag entries
with code, source span, message and optional unambiguous replacement.
Never apply a patch automatically or reveal hidden names.

- Verified-by: manual:Gate rollout on the 40-task factorial benchmark, valid-program corpus, forced checker failures and identical broker refusal fixtures

### ADDED req-v2q003: Reserve read cost atomically and support one-turn decisions

Rust must atomically reserve worst-case cost across all three layers before
dispatch. Batch concurrently submitted Promise.all siblings at the broker
barrier and admit the entire batch or dispatch none. Independently enforce
the same counters for dynamic or staggered calls. Count failed attempts,
duplicates, cached and discarded reads. Never refund executed reads based on
returned output. Count every materialized resource, related node and facet
item before projection. Charge both Diff sides. Reject `budget:"extended"`.

| Layer | Hard limits |
| --- | --- |
| Query | Index default 8, max 32. Card/bulk max 8. Expansion depth 1, ≤2 relations and ≤32 nodes total. ≤32 selected leaves including expansions. Indexed access only. Static worst-case ≤8 KiB including envelope, metadata, cursors and expansions. Heavy blobs, prose, history and analytics require explicit Get facets. |
| Program | ≤10 queries within 16 broker operations, ≤6 distinct kinds including targets, ≤2 heavy facet pages, 64 index rows, 16 Cards, 48 expanded nodes, 48 KiB and 300 nodes total server reads. Final model output ≤16 KiB across blocks. |
| Session | Rolling 60 queries/minute and 2,000 nodes/5 minutes shared with analytical admission across programs. On exhaustion return 429 and Retry-After seconds until both fit. |

Use positive integer take, default 8 also for Diff and facet pages. Enforce
the smaller byte and count bound. Paginate lists at whole item boundaries
with explicit effective take and continuation. Refuse an indivisible object,
config or bulk request that cannot fit. Never silently truncate. Compute
`query_hash` over canonical normalized query without cursor or presentation
encoding. Authenticate opaque continuation with
`MAC(principal, query_hash, source_rev, last_key)` including scope/view_rev
and pinned source tuple. Reauthorize on use. Reject tampering, changed
visibility and stale snapshots. Per program and query_hash permit at most
two cursor continuations (initial fetch is page zero). Return E-PAGE-LOOP
on continuation page three with where/refine guidance.

Return exact authorized total and indexed refine histograms on Find (≤3
registered fields × top 5 values by descending count then stable value).
Require bounded indexed counts. On query_too_expensive or unknown_field
supply a validated, authorized `suggested` query narrowing take, projection
or expansion while retaining predicates. If a predicate is invalid or no
safe subset fits, narrow to Describe of the visible kind or domains.
Never automatically execute a suggestion.

- Verified-by: manual:Race parallel and nested calls at every boundary, replay cursors after revocation, test discarded reads and verify exact UTF-8 accounting and executable suggestions

### ADDED req-v2q004: Project uniform Resource Cards without workflow coupling

Enforce P0 req-v2c004 at L0 onward. Authenticate and filter before search,
counts, errors, links, caches and action hints. Hidden and missing both yield
not_found. Never serialize secret fields, credential material, authentication
headers, profile identifiers or vault paths. Use the same scoped projection
for UI and MCP.

- L0 ≤320 bytes and 70 tokens per item includes ref, kind, name, optional
  handle, deterministic decision summary ≤80 characters, state
  (ok/degraded/blocked/archived) and definition rev.
- L1 matrix.card.v1 ≤2 KiB and 350 tokens includes L0, view_rev, ≤30 typed
  facts, ≤16 typed links, authorized facet menu with revisions and token
  costs, action hints and optional live_rev, observation time and staleness.
  Human actions expose at most ask_owner. Reauthorize effects separately
  through matrix_execute and verify matrix_receipt.
- L2 ≤8 KiB carries ref, facet, rev, view_rev, data and optional next.
  Separate api_rev, definition rev, visibility view_rev and volatile live_rev.
  Quota ticks affect only live_rev. Return unchanged for ifRev only after
  authorization and matching every relevant revision.

| Initial live kinds | Decision facts and facets subject to ownership |
| --- | --- |
| agent, route | Active revision, availability, authorized binding links and routing constraints |
| account, identity, entitlement | Credential readiness, verified associations and effective eligibility without inferring grants from identity |
| machine, service | Machine readiness, Device typed sections (44 keys) including declared_budgets distinct from observations, Service typed section facets covering all 76 keys with persisted/effective values and activation |
| session, call | Lifecycle, pinned selection, parent or target link and progress |
| runtime, model | Availability, compatibility and evidence revision |
| workspace | Machine association and G6 read-only placement and project facets with independent CAS revisions |

Reserve channel, board, watch, artifact, task, operation and approval for
generic coordination. Expose only implemented adapters. Use the same stream
facet everywhere and watch notices for subscriptions. Forbid workflow-specific
keywords such as reviewMode and swarmStrategy.

- Verified-by: manual:Require golden resident prefix and byte/token fixtures per kind, secret fuzzing, invisible neighbors and UI parity before exposure

### ADDED req-v2q005: Encode MCP results once at the output boundary

Apply Columbus conventions/mcp-responses.md compact JSON semantics across
MCP results. Order keys by schema meaning (identity, state, facts, links,
continuation), reserving RFC 8785 JCS alphabetical ordering for hashes and
digests. Preserve false, zero and distinct null. Mark redacted visible values
explicitly as `"[redacted]"`. Never reveal hidden field names. Emit long
Markdown and code once as separate MCP text content blocks referenced in
order from the compact envelope. Avoid structuredContent and text duplication.
Only explicit `encoding:"rows"` at final output converts homogeneous object
lists to ordered columns and aligned rows. Require identical field sets so
absence cannot collapse into null. Reject incompatible shapes. Never switch
by row count, change program-visible objects or use TOON/TRON in v1.

- Verified-by: manual:Snapshot compact and rows responses including falsy values, redaction, mixed text, Unicode and oversized single objects

## Verification

Run pinned check-compact and test-postgres before implementation release.
Require deterministic adapter and broker tests on both stores, cold and warm
checker evidence, replay-safe rollback, a golden tool prefix and one-turn
tasks answered inside all budgets. Compare visible bytes for hidden versus
absent resources including failures. Block any kind failing isolation.

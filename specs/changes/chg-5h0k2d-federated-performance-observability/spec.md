# Unified local-first Trace and Performance evidence

## Context

**Outcome.** An operator or authorized agent can diagnose latency, jank,
resource growth and runtime failures across Workshop, Studio, Attic and laptop,
and Desktop, iOS and PWA, from one Matrix Observability workspace. Start at a
session, anomaly, SLO bucket or build comparison; move to a correlated
waterfall and resource timeline without SSH, manually joining clocks, or
learning a different query language for each host. Make the measured
find–reproduce–fix–regression-test–observe loop permanent. Collect the greatest
useful **content-free** evidence that fits the interaction, storage and
resource budgets; neither collecting nor inspecting it may interrupt use.

**Superseding owner decision (2026-12-11).** CPU, memory and I/O analytical
resource evidence must be OPTIONAL signed Matrix Plugins, not Core
collectors. This supersedes the unapproved `doc-gf1he84a` snapshot at
`sha256:ab22e7a15d5c27868e65a13d1211e93d5d36426c10b84bf6a112988509beabc6`;
do not approve that digest. Core owns what it needs to operate and self-heal,
the signed extension/admission boundary, shared query and presentation.
All optional resource Providers absent/disabled means zero added resource
sampling work and the same operational product behavior. The separate
enhanced Core trace/clock diagnostics below are independently opted in,
default off and never enabled by installing/disabling a resource Provider.
Resource tracks explicitly say not installed or disabled; operational
evidence remains useful. Client/server provider
producers revise their own separately approved contracts. Clio's generic
query contract is unchanged.

This is a Tier 3 architecture change, not permission to implement new
collectors, install/enable Plugins, deploy Machines, change worker pins,
or enable a wider pilot.

### Inventory and gaps (2026-12-11)

Source baselines: Matrix
`0c2675a034bad5477784e33400ae4e0507932b21` (fetched origin/main),
Clio `649832791f728d4c819b2c808b491498c0165597` (upstream main),
Columbus `a10e1ccf09b7644b38d605d254cfeae09aa137ea` (tracked host
configuration). These are source observations, not proof that each release
is installed everywhere.

| Layer | Verified existing evidence / contract | Gap and decision |
| --- | --- | --- |
| Browser/native surface | `web/src/otel.ts`, `otelOperations.ts`, `store/connection.ts`; [client OTLP guide](../../../docs/client-opentelemetry.md#owned-runtime-trace-boundaries): sampled (10% roots) connect/reconnect, command ACK and first output; W3C context on submit. `src/otlp.rs`, `src/observability.rs`, `observability_api.rs` sanitize authenticated client OTLP and dedupe before admission. `req-v10005`, `req-fs5spn`. | Reuse the encoder, bounded short retry, principal-bound admission and signal spool. Add only missing owned timing/correlation boundaries; distinguish shell kind, engine and capability. Native process resources and ceilings belong to the client telemetry owner, not this change. |
| Controller → Machine → worker | `components/wire/src/runtime_trace.rs`, `src/runtime_telemetry.rs`, `src/runtime_trace.rs`, `src/worker_telemetry.rs` already encode seven linked stages: dispatch, Controller queue/delivery, Machine dispatch, worker queue, actual ACP prompt and first output. Nonce binds authorized submit to session, Machine and owner; replay/epoch fences; bounded timers. | Do not replace the trace model. Fill missing reliable origin/build/session/connection/turn attribution and return-path stages. ACP timing includes provider wait; provider internals are opaque unless a Matrix-owned adapter explicitly supports instrumentation. Existing spans returned to Controller are not proof of Machine-local origin; annotate storage versus origin. No per-token spans. |
| Matrix local evidence | `src/logs/{data,storage,source,capture}.rs` stores actual OTLP protobuf in private rotating SQLite segments per observing host; `cowboy.logs.page/v1` keyset uses observed time and record ID; `logs rpc` is a bounded, host-account CLI/SSH reader. Machine/worker captures can retain runtime spans locally (`forward_runtime: false` default). `src/ui_logs.rs` is a separate Clio LogFs record-v1 writer/reader. `req-v10001`–`req-v10004`, `req-v10012`. | Not every store is standalone Clio's filesystem. Preserve the existing formats/writers and budgets; implement source adapters over existing bounded readers. Do not remotely mount files, copy DBs, invoke arbitrary commands, require a new collector or double-write. Introduce generic Clio adapter when its versioned interface is available. |
| Generic Clio | Clio `specs/domains/query.md` req-8d7k3m/req-y9r2f6; traces req-b20010–req-b20014; metrics req-b20008/09; `rust/crates/clio-cli/src/trace.rs`, `skills/clio/references/output.md`: offline `query/trace/agg/metrics --json`, source fallback/fan-out, coverage/reasons, interval coverage, local parent/peer/link hints; newest suffix, unversioned JSON, no stable caller cursor. Server GET endpoints are `/healthz`, `/stats` in `clio-server/src/server.rs`; standard OTLP POST. | Generic versioned caller interface, bounded trace/time-window selection, stable source/record ordering and safe paging, mergeable interval statistics/metadata and source coverage. Clio never knows a Matrix Machine, product principal or clock synchronization scheme. No new forwarding; Clio remote sinks allow selected metrics/error logs, not traces (req-b20015/16). Request isolated in Clio session below. |
| Local analytical engine | `src/observability_overview.rs`, `src/analytical_query.rs`, `src/ui_logs/anomaly.rs`: rolling/exact 5m..30d windows (absolute 1m..30d), local observation clock, closed-hour cache, rate-limited reads, bounded scan/point populations, no passing incomplete cohorts. `diagnostics.observability_overview`, `diagnostics.ui_anomalies`, `diagnostics.signal_digest`, `diagnostics.incidents/logs/metrics` in Matrix control catalog. | Existing projections are excellent local adapters. No one typed trace/series/compare federation. Old reads remain compatible; new views share one projection service with these readers, not another analytics implementation. |
| SQLite / queue evidence | `components/sqlite-observe`, `src/logs/sqlite_metrics.rs`, overview SQLite section; `req-y10001/02`: holder/waiter, origin/fingerprint, SQL/idle/action, reserved-pool attribution, peak markers, missing intervals; `src/remote_runtime/pump_observation.rs` and Machine broker liveness counters/typed signals. | Read these same evidence contracts, including sampled vs observed ticks, never infer causality from coincident pressure or count a missing interval as zero. New server resource signal definitions and database scheduling are owned by neighboring sessions. |
| Clocks and transport | `components/wire/src/machine_protocol/frame.rs` heartbeat has only `sent_at_ms`; `machine_connection/frames.rs` observes arrival on Controller. Existing authenticated, connection-fenced Machine command/reply routing (`src/machine_control`); `machine_connection.rs` and Machine CLI use bounded writers. | A one-way timestamp is **not** a clock estimate. Add optional bounded four-stamp heartbeat echo using negotiated capability, no overlapping probe or new heartbeat duty. Separate low-priority read lane, never await store/diagnostic work in business readers or writers. |
| Observability UI | `web/src/observability/{ObservabilityDashboard,PerformanceSloPanel,BugsAnomaliesPanel,ClioStorageHealthPanel,useObservabilityDashboard}.tsx/ts` (hook is .ts), `web/src/api/observabilityApi.ts` and browser conformance fixture: operator-only dashboard, no ambient polling, cohort/gap-aware p95 and anomaly handoff. | One existing dashboard grows a Trace/Perf detail mode and shared scope/time state, not another console; link rows and session actions to the same workspace. Shared typed service with AI. |
| Existing skills | Built-in `src/cowboy_skills_catalog/perf/SKILL.md` already supplies `/matrix:perf`; repo `.agents/skills/frontend-performance/SKILL.md` owns Lab and frontend budgets. Clio's `skills/clio/SKILL.md` is offline/host-level diagnosis; Columbus `machines/workshop/nixos/services/victoria/skills/victoria-{logs,metrics}/SKILL.md` are host-level fallback. | Improve the existing built-in, make it the only top-level Matrix perf playbook. Reference established fixtures/contracts and lower-level skills instead of copying them. Ordinary agents use scoped Matrix reads, not raw files or host fallback to bypass authorization. |
| Existing operational capacity | `components/wire/src/machine_protocol/host_resources.rs`, `components/machine/src/machine_cli.rs` 15s HostResources heartbeat, `server/memory_reclaim.rs`, `session_maintenance.rs`, `background_jobs.rs` use headroom/disk watermark for reclaim, admission and retention. | Core keeps these existing necessary operational readings and policies unchanged; no promotion into a new general resource time series or second sampler. |
| Legacy diagnostic resource snapshots | `src/observability_overview.rs::runtime_memory`, `src/memory_observability.rs`, `components/server-runtime/src/server/observability_api.rs::{api_metrics,Prometheus projection}`, `components/server-auth/src/server/{admin_api,types}.rs` read daemon RSS/cgroup on demand; legacy Info/admin DTOs require numeric RSS, modern storage runtime fields already nullable. `req-v10011`. | Migrate diagnostic-only native reads to optional provider-backed cached evidence, with compatible consumer transition and explicit unavailable instead of fake zero. Preserve existing operational counters/health paths. |
| Signed Plugin architecture | `specs/domains/plugin-releases.md` req-5r8c2a–g; `components/plugin-sdk/src/{lib,compatibility,host,telemetry}.rs`: SDK 1.26, closed kinds, release schemas 1–8, exact signed runtime artifacts, host invocation; TelemetryBackend is data-only egress. Current host platform enum Linux/macOS only. | Add distinct Resource Evidence Provider payload/kind and decoder floor. Reuse Catalog and Machine lifecycle; no new Agent Provider, sink, install authority or unrestricted dynamic client runtime. |
| Host infrastructure | Workshop service listing: `matrix.service`, `victoriametrics.service`, `victorialogs.service`, `victoriatraces.service` active; `clio --version` 0.3.0; frontend daily/observe timers scheduled. Columbus `machines/workshop/nixos/docs/services/victoria.md` explicitly says Matrix no longer binds Workshop Victoria; host journal/scrapes still run. | Treat Victoria as supplementary host evidence, not a product trace warehouse or required dependency. An enabled optional resource Provider may consume separately labelled, already authorized Matrix-related host aggregate signals; Core does not poll or scan host resources for dashboards. No arbitrary LogsQL/PromQL, cross-service log bodies, remote export expansion or host changes here. Host collection belongs to Columbus. |

Live Matrix MCP at inventory time: `machines.list` showed all four Machines
connected; discovery exposed the local analytical operations, not a federated
trace service. A one-hour `diagnostics.observability_overview` returned
`cowboy.observability.overview/v1`, pilot enabled/scope all,
`local_query_complete: true` but `coverage_status: incomplete`;
SQLite and UI coverage are separate. This is an example of why a successful
scan cannot be called a healthy population. It does not certify collectors
or retention on any remote Machine or physical client.

### Work ownership

Queue submissions with notify were accepted for:

| Owner/session | Boundary |
| --- | --- |
| `sess-q25qeb5x` / chg-kaszke | Optional client Resource Evidence Provider: Desktop/iOS/PWA/native driver, independent admission and capture/transport/report/query budgets, ownership/resource ceilings and gates (req-cm6m02/04/06/07/08/09). Re-review `call-h1bned03` completed; shared corrections aligned at `8f3ed6711f47f21571157ac4392074f52e724bf0` (working draft, unapproved). Consume only accepted semantic contract. |
| `sess-9w3615m6` / chg-tcfw39 | Optional server Resource Evidence Provider: process/runtime/channel/DB and owned-unit instruments, resource budget/verdict/cohort/alert rules, Columbus host requirements (not implementation). Re-review `call-f2y5fwjz` completed; shared corrections aligned at `1507ffca2df7db44aa6a3c450491f7347a9a3489` (req-sre001–009, working draft, unapproved). This change alone owns generic Clio **query/trace** requests. No Clio host collector or mandatory profile signal. The server owner's separate `sess-g3cmw59r` / chg-rms3km is only deferred generic OTLP Profiles assessment, not an implementation dependency. |
| `sess-8xtekz5t` / chg-mtg03g, chg-q9hvcn/chg-s8y7kc | SQLite scheduling and field-evidence reliability. Completed coordination confirms exact current coverage and histogram contracts below; additional prospective fields remain unsupported until accepted/shipped. |
| `sess-ch2s8zn5` (created in Clio workspace; initial prompt `initial:sess-ch2s8zn5`, notify accepted) | Generic, versioned offline caller query/trace/metric-interval/aggregate interface: exact IDs and bounded windows, stable keys/continuations, per-source coverage and clock metadata, mergeable results; distinct output vs work caps, tests across rotation and stopped collector. Clio owner must approve its own new contracts. No consumer topology, auth, client ingest, skew algorithm, resource collection/profiling, forwarding or deployment. |

Clio dependency response: `sess-ch2s8zn5` completed its request turn,
proposing `chg-pvqg8d`, revised draft digest
`sha256:d6e744762d59ba742d2ef202825c6c63ca2424550aff0c33b3ba83f25e219ff8`
(req-rd1009 and V9 exact histogram buckets/extrema, provenance and nullable
measurement/reset; req-rd1003/05/07 interval, cursor, coverage).
The proposed generic `clio read-rpc` is versioned typed stdin/stdout JSON,
local aliases only, absolute nanosecond windows, frozen bounded read snapshots
and replayable cursors (explicit expiry), stable source/record keys,
per-source coverage, raw emitter times, mergeable aggregate/metric interval
contributions and limits. The Clio owner reports baseline checks passing
(168 existing tests and doctests), **new fixture implementation and exact
owner approval pending**, plus contribution-guide issue registration blocked
by unavailable GitHub CLI auth. This is a proposal/receipt, not a shipped
wire contract or a Matrix prerequisite for A/B. Consume only a released,
verified interface. If a generic reader's snapshot lives only for a
bounded reader process/lease, allow at most one live generic reader lease
per target, with released Clio memory/work caps and <=5m absolute lifetime;
reap it on expiry/cancel or return typed cursor expiry. Never silently rerun
a newer snapshot on continuation.

The revised shared extension proposal and exact-target admission clarification
were queued with notify to both owners; server also received the Core legacy
read migration boundary. Verified tracked companion designs agree on signed
kind, installation not activation, exact build/capability/cost-scoped
admission, zero work off, no duplicate counters and producer ownership.
The completed Core re-review narrows the shared implementation seams (see
disposition below); sent precise new alignment requirements to both owners
with notify before re-presenting this candidate. Prior companion agreements
do not silently accept these revised details. These are drafts, not
approved contracts. Do not modify
their in-flight packages or sampler code. Only the accepted
installed host or Service-selected signed generation and admitted driver may emit its accepted
catalog. Unsupported/not-installed/disabled evidence is explicit.
The Plugin owns aggregate and verdict/alert policy,
not this query plane. No invented resource thresholds or duplicate alerts. Existing frontend aggregate pilot,
retention, cohort and no-raw-page rules (`req-qqtn73`, `req-9f6aka`),
client failure spool and SQLite measurement semantics remain unchanged. This
proposal adds separate bounded timing projections, not raw frontend
PerformanceMonitor events or a widened pilot. Any further expansion outside
this digest requires another owner-approved delta.

## Options & Trade-offs

| Option | Decision |
| --- | --- |
| Central raw OTLP/trace warehouse on Workshop (VictoriaTraces, etc.) | Reject. New always-on network/storage cost, privacy/cardinality, SPOF; changes Clio's local-first and forwarding contract. |
| Query remote stores via SSH, vendor dashboards, or per-agent Clio scripting | Retain for authorized host incident recovery, not the product. No consistent principal scope, time axis, pagination or Machine-offline coverage; shell access is not an application read capability. |
| Generic Clio implements global discovery/federation/client ingest | Reject. Clio's generic standard OTLP/local bounded store/offline query charter knows nothing of Machine identity or product auth. |
| Always-on Core resource samplers, with reporting toggle | Reject. Disabling emission is not disabling measurement; adds idle/hot-path overhead, bundles policy in Core, duplicates independently owned collectors and cannot honestly represent missing plugins. |
| Reuse TelemetryBackend sink or Agent Provider for sampling | Reject. Existing data-only backend owns optional egress, Agent Provider owns agent execution/accounts. Resource evidence has distinct capability/permission/cost semantics; reuse only generic signed lifecycle. |
| **Matrix federation and optional signed resource Providers** | Choose. Core reads necessary operational evidence and catalogued retained sources on demand over authenticated Machine connection. Plug-in producers own optional resource measurements; one shared projection/UI/MCP contract with explicit absence and uncertainty. |

## Decision & Invariants

### Core / optional Resource Evidence Provider boundary

Core's always-on observing authority is finite: existing connection/reconnect
causes, delivery outcomes and sampled operational trace boundaries, typed
failure signals/durable incidents, SQLite admission/pool/holder health,
Machine tunnel liveness/backpressure, existing frontend responsiveness SLOs
and operational capacity/headroom/disk-watermark/reclaim decisions. Preserve
their existing clocks, sampling, frequency, gates and recovery behavior.
Neither startup, scheduling, worker admission, persistence, sync, reconnect,
failure recording nor self-healing depends on resource Plugin installation,
health, data or budgets. Core owns the bounded read/UI shell and minimal
typed capability, identity/lease, relay, validation and accounting boundary,
not a new resource policy, timer, probe loop or collector. Necessary existing
HostResources capacity reads remain internal operational evidence; do not
duplicate them into a new analytics stream when optional Providers are off.
No new process/cgroup/host/CPU/memory/I/O probes, Tokio/DB/channel resource
counters, Web/native observers, sample queues or periodic clock calibration
in Core default steady state. Enabled Providers may consume existing passive
operational snapshots without re-observing them. New optional counters/
measurements live with the relevant Provider implementation, enabled only
when its registered capability/scope is live; if an internal measurement
cannot be provided without always-on Core cost, mark it unsupported.
Existing operational traces and the query shell must work with no resource
Provider. Additional Core return-path timing and clock-alignment evidence
are bounded diagnostics on existing sampled operations/heartbeats, not
CPU/memory/I/O acquisition or another resource capability. They have their
own default-off Service switches and independent exact-build overhead
acceptance; enabling either is an explicit diagnostic choice with its own
measured cost. No new root sampling, timer loop or Provider prerequisite.

Inventory the legacy diagnostic-only RSS/cgroup reads separately from
operational capacity. Convert `runtime_memory()`, JSON service/admin Info
and Prometheus optional memory fields to **admitted cached Provider
evidence**; reads never start a sample. Keep daemon RSS, service charge,
true peak and fallback distinct (req-v10011). Add `memory_schema=2` opt-in
on `/api/metrics`, `/api/admin/overview` and `/api/observability/overview`
(the latter's `storage.runtime` projection), with explicit `memory_schema: 2`
in the v2 response/projection. A new consumer talking to a rolled-back
Controller accepts old numeric v1 with its legacy provenance/gap rather
than mistaking ignored opt-in for v2 support. Retain all mandatory operational
fields and their meanings. Only the optional memory numbers are nullable;
the v2 memory projection includes acquisition/measurement availability,
exact Provider identity when available, observation time/age and
`cgroup_peak_source=measured|fallback_current|unavailable`. A current-charge
fallback is labelled as such, never a measured lifetime peak. Missing,
stale or disabled evidence is unavailable as a current value; an authorized
retained historical value has its original timestamp and state, not a live
pass. Prometheus keeps operational series; omit unavailable optional memory
series, never emit fabricated zero. Modern v2 reads use cached evidence only.
Controller first supplies both projections; old unnegotiated v1 numeric
consumers temporarily retain their inherited explicit read-time snapshot
while Web/native/host scrape consumers migrate, including supported cached
Web builds. Label that inherited cost, not a zero-probe acceptance. The
strict v1 validators cannot consume null or absent numeric fields; do not
change their shape during migration. Only after verification of the
supported-consumer migration and explicit acceptance of the retirement
floor, make v2 the unnegotiated default, retire the v1-only projection
(explicit v1 requests return typed unsupported schema) and remove the
diagnostic-only OS reads from all paths. All supported operational fields
remain available without resource evidence. If strict v1 consumers cannot
yet be retired, keep that retirement blocked; do not report final zero-probe
parity. No host scrape configuration change here.
Do not remove existing required internal capacity checks or change durable
health/Store semantics. Info remains compact, links to the unified view.

### Signed Provider extension contract (Core-owned, implementation in plugins)

**Identity and compatibility.** A new generic Plugin kind
`resource_evidence_provider` (`ResourceEvidenceProvider` in SDK), typed
payload schema 1 / `matrix.resource_evidence_provider.v1`, is independent
from Agent Provider/accounts, TelemetryBackend (data-only egress), and
Clio. Proposed next allocated release floor 9 / Plugin SDK 1.27.0 at
current main (1–8 and 1.26.0); manifest/package schemas remain 1 and
existing host-bundle/spec 1 stay compatible. Modify req-5r8c2a/2c/2d/2e/2g below;
if another accepted release consumes these numbers first, return a
normative version delta for approval, not silently reuse a floor.
Use existing `plugins/*` signed manifest/payload, exact component closure,
Catalog, Machine exact generation membership/stage/readiness for host
collectors, Service exact signed selection for data-only client adapters,
lease, upgrade/rollback/uninstall and release receipts. Initial providers are
trusted first-party signed releases; no additional untrusted executable
capability or new general Plugin sandbox. New kind is skipped by old
Catalog readers at outer schema before decoding; generic SDK and negotiated
resource capability gates both checked before transfer/invocation.
The pre-negotiation `Challenge` currently has no Controller decoder floor.
Always omit the new kind from `MachineHello.plugins` and legacy
`MachineEvent::PluginInventory` (and legacy provider/desired projections),
even between new peers. Only after authenticated `Welcome.protocol`
negotiates the new resource protocol floor (proposed
`RESOURCE_EVIDENCE_PROTOCOL_VERSION=75`, current maximum 74 at reviewed
baseline) may the Machine send the separate closed `ResourcePluginInventoryV1`
(`resource_plugin_inventory_v1`) event with its resource-kind
inventory, generation/lease state and capability revision. A compatible
complete event governs that subset; a missing event is unavailable, not an
empty inventory. Keep existing kinds' inventory semantics unchanged. New
resource transfer, desired membership, read/lifecycle/effect messages and
receipts require that negotiated capability, never a new kind in a legacy
frame. Old Catalog readers skip release schema 9 before decoding.
For HTTP consumers use exact `plugin_schema=2` opt-in on Plugin/Machine
inventory, `/api/upgrades/overview`, `/api/plugins`, `/api/machines`,
Machine Plugin/Provider detail, operations, uninstall plans and lifecycle/
installation history routes, echo `X-Matrix-Plugin-Schema: 2` only for
that modern projection. A new consumer without confirmation (e.g. old
Controller ignored query) decodes legacy only and treats resource capability
unsupported; no new-kind effect. Centralize the versioned projection so all
nested kind/requirement/receipt/status rows sent without opt-in filter the
new kind and related unknown fields. Legacy WebSocket/bootstrap/live rows
and old MCP/CLI projections likewise never contain those values; modern UI
reads typed opt-in status via the same read service. New-kind specific
operations via legacy requests refuse with typed unsupported before effect.
Only explicitly compatible decoders receive modern shapes. Unknown schema
is a typed refusal, not modern by default. Never reuse a legacy filtered
projection as authoritative absence. If Controller rolls back, revoke
resource grants; an installed new-kind generation remains parked/retained,
including unlisted-plugin convergence and retirement, not a removal
candidate inferred from the filtered projection. No new-kind lifecycle
effect to an old decoder. No rewriting
retained signed packages/fingerprints or auto-activating published,
staged, installed or rolled-back release.

The installed host or exactly Service-selected data-only signed generation
is the source of identity, not a caller name:
`plugin_id, version, publisher, generation_digest, contract_fingerprint,
component_release`, exact driver/build binding and descriptor revision.
One placement/driver class per payload, no mixing host executable and
Service data-only adapter releases. Per payload at most 32 closed capability descriptors and 256 metric IDs
(or stricter producer caps), typed validated platform/scope selection.
Each descriptor declares:

| Field group | Required content |
| --- | --- |
| capability/target | stable capability ID, lane (client_resource or server_resource), allowed observing roles/scopes and source/metric families, supported host PlatformTarget and/or explicit client OS/engine/form-factor/container/native capability; runtime versus execution placement distinguished |
| driver binding | `isolated_host` exact private signed native component and closed runner operation, OR client data-only `embedded_client` finite registered driver ID/ABI and exact module/component digest; actual full loaded Web/native build needs a separately accepted exact binding. Signed descriptor may restrict full builds to an explicit finite list; no caller-supplied code/command/path |
| evidence | shared dictionary revision/digest and exact allowed metric/label cells, sample/interval/rollup schema, coverage and producer verdict/rule revisions, source placement/retention policy requirement, optional scoped detail capability; no arbitrary point labels |
| cost contract | admitted producer budget revision; precise declared per-capability/platform cadence, concurrent work, callback/wall/in-flight/points/batch/bytes/queue/retention ceilings and applicable CPU/footprint/I/O/transport/interaction or server-path overhead ceilings; closed units, missing mandatory budget invalid |
| acceptance | immutable independent `ResourceCostReceipt` for exact descriptor/driver artifact, component/build/platform/engine/capability/workload/budget revision, measured values and valid tracks; separate trusted acceptance signature, optional signed package references are evidence hints, not activation or the entire receipt set |

Closed wire/host seam (schema v1, reject unknown fields; types generated
from the SDK rather than separate handwritten producer vocabularies):

| Type | Required typed fields / invariants |
| --- | --- |
| ResourceEvidenceContract | schema_version=1, manifest-matching id/version, display_name, host platforms for isolated_host or closed client targets for embedded_client, dictionary digest/revision, capabilities (<=32); signed release binds exact components/artifacts and optional acceptance references |
| ResourceCapability | capability_id (closed slug), lane, target_kind, source/scope/family IDs, exact metric_ids subset (<=256/payload), driver union isolated_host or embedded_client, platform/build/ABI bindings, sample/envelope/rule/coverage schema revisions, declared_budget, acceptance_refs |
| ResourceCostDeclaration | min_interval_ms, max_sample_wall_ms, max_in_flight=1, max_callbacks/points/bytes/pending/retained amounts, finite per-window transport/write limits, applicable CPU core-point/footprint/IO/latency/count ceilings with units and producer budget revision; not-applicable explicit, stricter aggregate caps apply |
| ResourceCostReceipt | versioned canonical record, exact descriptor fingerprints, artifact/component/ABI/full-build/platform/cohort and cap-set, budget/workload/track revision, independent off/on measured values and validity, immutable digest + independent owner-accepted signature; no self-approval, missing/mismatch refuses grant |
| ResourceGrant | opaque internal lease key, service + current connection/principal/dataset/lifetime, exact authorized generation, target/capability, descriptor/dictionary/policy revision, request nonce and bounded lifetime, matched accepted receipt; not a public identity or permission from a trace/client field |
| ResourceEvidenceBatch | resource_evidence_batch_v1, one exact live grant/generation/capability binding, bounded batch ID/producer interval and dictionary revision, tagged admitted client_resource_v1 delta aggregate or server typed metric points + producer marker, coverage/optional scoped refs; proposed producer payloads, not a new Clio ingest protocol |
| ResourceFactSession | exact Service/Machine/current connection + installed generation, admitted target/capability/lease, verified collector and observing host/process lifetime, private local endpoint/session nonce; finite numeric fact IDs only |
| ResourceRollupPublication | resource_rollup_publish_v1, exact grant/source/catalog/rule/generation, closed source interval/report kind, typed producer-computed mergeable rollup/episode and coverage, source-read receipt, immutable report digest and bounded publication ID |
| ResourceProviderStatus | exact generation identity nullable (Machine installation or Service data-only selection), target/capability, configured/effective acquisition state/reason, exact build/ABI, declared/accepted measured cost/receipt status, last observation/health/loss/age nullable, producer/scan/time coverage refs; no raw diagnostics |

**Host artifact and runner.** Bind `isolated_host` to the new
`PluginComponentKind::ResourceEvidenceCollector` (`resource_evidence_collector`)
role in signed schema-9 `PluginRelease.runtime_artifacts`, exactly one
approved native collector artifact per supported platform for the initial
server package. This is not a generic Controller executable host bundle:
`host_bundle_digest=None`, no `host.json`, existing host spec and host bundle
schema 1 unchanged. Data-only `embedded_client` has no host bundle or Machine
runtime artifact. Use the existing verified lifecycle/staging/containment
and a dedicated Machine-local lease runner with the closed internal
`collect_resource_evidence` operation, not the existing one-shot
`InvokePluginHost`/`PluginHostOperation` or Agent usage collector. No
agent-callable runtime invocation or new general host executor. Resolve
artifact/entrypoint only from the exact signed component slot. An installed
artifact's fixed readiness proof is not a sampler start. The runner owns
one bounded process lifetime, continuous lease renewal, revoke and actual
stop settlement; a typed private local session transfers bounded grants,
numeric fact requests and semantic batch/rollup responses. No process per
event or per sample. Its admitted `resource_fact_snapshot`
port supplies finite approved read facts/tap snapshots. `resource_query_local`
and `publish_resource_rollup` are typed internal active-Provider-only
ports defined below. The Plugin cannot specify a command, path,
arbitrary metric/SQL or scope. No Core invocation for status or query. The collection runtime may own one bounded
lease-scoped sampler and baseline; Core manages the existing generation
lease/containment and revokes input/relay, not the sampling cadence or
policy. The producer-specific measurement and marker types stay in the
approved companion contracts rather than another Core metric schema.

Plugin kinds and adapters are typed; one authoritative active collector per
(target, producer lane, source/scope/family) population. Disjoint providers
can coexist; overlapping active ownership is a typed conflict (no automatic
priority, double sampling or double counting). Shared registry remains
`contracts/resource-telemetry-instruments.json`, one integration writer
after client/server approvals, common name/type/unit rows once, disjoint
producer-specific cells and exact revision. A Provider generation may expose
only its admitted subset of that accepted dictionary; the server integration
owner writes common and disjoint rows once after both approvals. No
plugin-uploaded arbitrary schema extension, resource label, dynamic
dashboard or second query registry. Concurrent Providers share the
applicable **combined** per-target/population caps, not one copied budget
per installed Plugin; decline excess grants before work.

**Placement and implementation ownership.** Initial first-party
server `resource-server` (proposed Linux x86_64/Darwin arm64) owns its
`plugins/resource-server` exact platform collector; families process,
owned_units, runtime, transport_detail, db_io_detail, optional profile.
Invoke only the closed released collection operation from the verified
active generation through the Machine-local runner (req-5r8c2g), independent
low-priority bounded lease. Install-time no-sampling artifact validation
probe may check readiness, never start a collector. Use actual verified
Matrix-owned process/unit scope and read-only capability handles or
passive host snapshots, not unrestricted process enumeration, caller
command/SQL/path, provider account/session credentials, ambient
deployment environment or extra host privilege. Contain observer lifetime/
payload/output and close environment; if actual host separation/capability
cannot enforce the contract, do not enable. **Machine-local signed
collector only**; no second Service-local collector supervisor or staging
path for Controller. A `service` permit selects Controller authority,
not an arbitrary host; `machine:<id>` selects that registered Machine's
own runtime/verified owned units. One colocated Machine-side lifetime may
serve both only through independent admitted service and machine
target/capability/leases and the same combined physical host caps. Machine
membership, UID or colocation never grants Service reads. If Machine or
collector unavailable, Controller optional acquisition pauses; Core
operates unchanged. No executable Plugin callback or dynamically loaded
Plugin code in Controller/Machine/worker Core.
For internal Tokio/DB/channel/optional timing facts use **generic
lease-gated typed snapshot/fact/tap ports** at existing owner boundaries:
finite approved numeric source choices and preallocated bounded
count/bucket/known timestamp updates only while active. No per-event
Plugin IPC, hot-path I/O, allocation, lock wait, serialization, task or
resource-specific permanent Core observer; Provider owns polling,
measurement policy, aggregation and interpretation. If unavailable under
these constraints, source unsupported. No broad runtime management API.

**Generic host-local fact session for Controller scope.** The Controller
owns the Service fact port; host wiring names precisely one enrolled
Machine via `--resource-evidence-service-machine <id>` (no default or
automatic failover, read-only effective status, no remote wiring writer).
This must intersect the existing `--colocated-machine` operator allowlist
and that Machine's live local declaration. The exact signed Machine-local
collector may consume the port only with this matching host placement,
authenticated current Machine connection, compatible resource capability
and independent live `service` grant. Missing/ambiguous/stale wiring or
offline designated Machine leaves Service source unavailable, never
selects a different installed collector. The host-wiring change needs
separate host acceptance. Existing `colocated_execution_permitted` in
`components/server-code/src/server/code_context.rs` is a declaration/
operator allowlist, not physical proof or a resource grant. Establish
the additional host-local session through the negotiated Core control
lease, not a server-specific socket URL: Core creates a bounded Unix
IPC rendezvous in its private owned runtime directory (0700/0600,
validate no symlink/foreign ownership), fixed Core-derived endpoint,
no caller-chosen path, public or TCP listener. Machine proves its
actual signed collector launch generation/lifetime via the current
authenticated control connection; a one-use session nonce is passed
to that owned child through a private inherited/session handle, not
argv/env or account credentials. Controller authenticates the local
peer using kernel PID+UID and a verified process lifetime/start/boot
witness (pin/revalidate kernel process handle where supported) against
the exact Machine launch receipt, Service, generation and target lease.
Do not accept a bare claimed PID, UID, hostname, colocation or nonce
alone. Reject reused/replaced process/endpoint/connection/lease,
unproven local host and foreign scope; if platform or existing
cross-account local endpoint permissions cannot establish this proof,
Service facts are unavailable, no new privileges, chmod/elevation,
arbitrary read paths or Service-local runtime fallback. The local
Controller OS read target likewise needs verified Service process
identity and existing read permission; otherwise use only admissible
closed numeric facts or mark unsupported. Machine own-source fact
session is similarly bound to its exact launched collector/lifetime
and authorized Machine scope, not arbitrary PID. Keep one bounded
low-priority session per active target/collector (no per-event IPC),
fixed typed numeric request/reply/point/byte/deadline caps from the
admitted budget; grant revoke/connection or lifetime loss closes the
fact port first, refuses late acquisition, settles original collector
before replacement. No listener/connection/sample while absent/off.
No separate native client or provider auth path.

Host-wide exporter/PSI/disk acquisition remains Columbus; an enabled
server Provider may consume configured bounded host aggregate source
without adding a host collector. Profile is unsupported/deferred unless
existing exact target/OS scope permission is safe or separately
owner-approved target cooperation/host policy/worker maintenance;
no new privilege, collector or Core sampler by this assumption.

Existing Core reconnect count/cause/duration, WS probe outcomes and
frontend main-thread responsiveness remain Core/recovery evidence, not
duplicate optional instruments or admission keys. Reuse exact existing
read projections (e.g. WS probe succeeded duration log, not a fabricated
new RTT histogram); optional connection exposure, payload/transport
detail and additional resource facts remain Provider-owned.

Client `embedded_client` Resource Evidence Providers use **Service-scoped
exact signed data-only Catalog selection**, analogous to the existing
Authentication Provider exact-release lookup, not a Machine installation.
The owner selects each exact `plugin-id@generation`/cohort/capability via
the existing Service resource-admission selectors; master off leaves a
selected compatible descriptor disabled. Publication/refresh alone never
selects or enables a package, and no latest/source-bundled fallback. Use the
same trusted Catalog, exact immutable package lease and retention pins;
the Controller validates role, binding, signed descriptor and cost receipt
before any live grant. For these data-only releases validate no Machine
runtime artifacts, release `supported_platforms=[]`, no `host_bundle_digest`, and closed client target
descriptors rather than Machine platform discovery/installation. A selected
client release is not a Machine desired-membership/convergence candidate.
No dependency on which Machines are online or installed, no per-browser
installer, separate activation registry or independently mutable client
membership. Agreed proposed data-only binding packages:

| Plugin | Owned sources |
| --- | --- |
| `resource-client-web` | owned app payload/owner counts, recovery candidates, logical WS/HTTP/cache/storage/IDB/OPFS and browser network context beyond Core |
| `resource-client-blink` | Blink heap/agent memory, bounded additional existing LoAF owner detail; no separate observer if owner absent |
| `resource-client-macos` | supported direct-build shell/owned WebContent CPU/footprint/OS I/O and native context, shared helpers explicit |
| `resource-client-ios` | public self/headroom/CPU/I/O, termination diagnostics, MetricKit and native context; no WebContent PID/SPI |

Each source has one owner; coarse closed capability rows may contain a
finite approved source set (not one selector per metric). The client's
reviewed row grouping fits <=33 distinct client selectors across the three
eligible cohorts; per-source health/coverage remains separate within a row.
The global 64-selector/eight-generation caps still apply. Browser/native shared context not duplicated,
marginal distributions never treated as joint. These are separate signed
capability selections over one page/host resource admission and
transport lane, not four independent timers/collectors: combine cost/
callback/point/byte ceilings and one in-flight opportunity/native read,
existing Core idle/flush owner quotas. Linux/macOS Machine runtime
platforms are distinct from client descriptor platform/surface/engine/
container. For Web/PWA use
a release-bound provider-owned lazy module built/split with the exact
Web artifact, loaded only on live authenticated admitted descriptor.
For Desktop/iOS native capabilities use provider-owned modules linked in
the exact signed app build and an inert, finite native bridge seam; no
dynamic native executable download, arbitrary JS, evaluation or remote
URL module via Catalog. Descriptor selects only the exact built-in driver
ID/ABI and module or native component digest, with a verified independently
accepted binding for the actual complete loaded Web/native build(s).
Missing old cached Web/native bridge/build or receipt is unsupported/
awaiting acceptance (not fallback to another provider).
Code ownership stays under Plugin/its shared components, not Core samplers;
native static presence is not activation. Client build/capability claim
is bounded reported provenance, not authorization or attestation; the
Controller derives the selected release and principal-bound grant itself.
The thin native shell has no independent Controller credential, response
interceptor or pinned Service signing key. Use the existing req-n9s002
trusted configured HTTPS product main-frame boundary, not a fictitious
independent cryptographic verification by the native host. Only when an
eligible selected adapter is about to use an already-occurring real
authenticated Core request during a safe idle opportunity, its host-owned
closed bridge may prepare one bounded one-use nonce and local monotonic
request-start witness. Trusted product main-frame Core code carries that
nonce in the request and relays the matching live `ResourceGrant` response.
The native host checks actual origin/frame/view, compiled driver/ABI/build,
matched pending nonce, closed selected capability, local foreground/idle
eligibility and the <=5min deadline anchored at that native request start.
It enforces its own hard scope/cadence/bytes/in-flight bounds regardless
of page claims; no caller-selected PID, path, flags, URL or broad query.
A boolean, release string or opaque reference alone does not open the
bridge. This trusts the configured product origin as the native IPC
boundary, not arbitrary frame/script or attestation of response bytes by
the shell. Controller independently validates the actual authenticated
principal/dataset/lease/generation on intake. No credentials, cookie/key
copy, native HTTP channel or new renewal poll. If actual trusted carrier,
view/lifetime/adapter proof or hard scope cannot be enforced, native
resource source is unsupported, no fallback. Only actual supported
capability measurements admitted; iOS public API/
macOS direct-build/private-SPI distinctions and device acceptance owned
by chg-kaszke. No new bridge call, idle owner, callback, collector or flush
while absent/disabled; even enabled cannot create a third client owner,
surpass existing latency/owner quotas or bypass producer capture policy.
OS-delivered app-scope reports (e.g. MetricKit) are not sampling-lease
extensions or page intervals. Consume a newly delivered OS report only
while live visible and independently admitted, with actual trustworthy
owner/dataset/enrollment/build/policy continuity over its full reported
interval. An existing stable authorized local lifetime witness may prove
this; no new persistent profiling identity or assumed attribution. If
continuity cannot be proven, coverage is unknown/unavailable. Lease
expiry/revoke drops unsent local resource summaries; already admitted
historical evidence keeps original identity, no cross-lifetime replay.

**Admission, cost and revocation.** Separate installation from activation.
Two new live typed Service TOML settings:
- `telemetry.resource_evidence_enabled`: boolean fleet kill switch,
  default false.
- `telemetry.resource_evidence_admitted`: max 64 distinct explicit
  `<plugin-id>@sha256:<64-lowercase-hex-generation>/<target-key>/<capability-id>`
  selectors, at most eight distinct generations, empty default, no
  patterns or implicit all. Target key is `service` (Controller),
  `machine:<registered-machine-id>` or `client:<closed admitted cohort>`
  (desktop-blink, desktop-webkit, mobile-webkit including tablet for initial
  client capabilities). Capability ID must be a declared closed row, no private page/session/
  account identifiers. Exact target/capability and supported build/receipt
  checked at every effective grant; no permission to newly installed
  generations. Implement bounded exact selector in existing typed config
  schema (not parallel state). For `embedded_client` these exact owner
  entries also select the verified data-only Catalog generation; they are
  not Machine installation commands. Owner-scoped revision-checked
  `configuration.service/service_set` and `configuration.read("service")`
  exposed via MCP; existing `plugins.disabled` / signed membership policy,
  producer Service scope and any owner-local Device policy additionally
  intersect. New exact generation requires new permit; no automatic
  rollback/upgrade enable or local fallback. Device schema and effective
  status readable; actual Device TOML validation/edits host-local as above,
  no new remote Device write authority.

Effective admission requires live master/permit, exact signed generation
(verified installed server or Service-selected client) from trusted
Catalog and service/target binding, compatible
driver/platform/build and producer schema/manifest, source and sink
readiness, nonconflicting ownership, scope and independently validated
measured acceptance. Signature, self-reported cost, completed install,
matched model/version or a probe alone do not prove cost acceptance.
Acceptance is a separately verified closed `ResourceCostReceipt` record,
not a Plugin publisher assertion. Add an append-only typed acceptance
namespace `resource-acceptance-v1/<sha256-hex>.json` (digest of canonical
closed receipt payload, signature over that payload using the existing
namespaced verification mechanism, not a self-referential signature digest) inside
the existing trusted Plugin Catalog. Host wiring explicitly supplies the
Service owner's independent acceptance verification key via
`--resource-cost-acceptance-key <public-key-file>`; it must be distinct
from all accepted Plugin publisher keys. No key/path from a package,
agent/client or network response; no native-client key. No independent
trust root means awaiting_acceptance. Receipt signer represents exact
independent measurement and owner acceptance, separate from publication;
the owner must also keep the exact selector and master enabled. Catalog
verifies digest, canonical closed schema, signer and valid measurement
before adding an immutable receipt to its bounded accepted snapshot/index
(<=16KiB/receipt, <=512 records and <=8MiB total); reject malformed/ambiguous
records or budget overrun without exposing new unverified grants. No
in-request file scan or arbitrary lookup URL; only exact typed lookup and
current accepted snapshot observation, rechecked at grant/renewal. Removal,
trust change or incompatible receipt closes affected grants. Existing
Catalog retention keeps referenced accepted receipt and package identities
while selected/active/draining; history uses original immutable evidence
without retaining a runnable generation forever. This is Catalog receipt
metadata, not another Plugin registry/installer or general measurement store.
Use the same owner-verified acceptance metadata for a distinct closed
`core_perf_cost_v1` receipt (not a ResourceCapability or Plugin lease):
which enhanced trace/clock switches, exact participating Core builds and
negotiated boundary/protocol, applicable explicit cost caps, valid paired
off/on measurements and operational latency/pressure/continuity gates.
Require a matching independently accepted receipt before that switch has
effect on each boundary; absent/invalid evidence leaves it off. It cannot
enable any resource Provider or override its combined budgets.

Receipts bind actual before/after values and valid workload/tracks to
the canonical measurement-contract digest(s) (all behavior-affecting
descriptor fields, excluding only advisory acceptance references), exact
driver/component artifact digest(s), ABI, platform/cohort, actual complete
loaded/signed Web/native build(s) where applicable, capability set, schema/
dictionary and budget revision. The separate measured-contract identity
avoids a receipt digest/generation hash cycle; a new generation still
needs its own explicit selector and matched independent acceptance.
Optional immutable receipt references in a signed descriptor are not
the entire acceptance index. A simultaneous Provider/capability set on a
target/cohort requires an exact independently accepted combined-workload
receipt for the sorted complete driver/contract/build/capability set.
Independent set receipts may be appended after independently versioned
packages without re-signing an unchanged package or widening its scope.
Actual full-client-build acceptance is deliberate: same module/ABI alone
cannot enable a different build automatically. A new build must have its
own explicit owner-accepted receipt and match the signed descriptor's
module/ABI/platform and any finite build restrictions. A descriptor can
predeclare several exact builds; a later individually tested full build
may bind via a new receipt without editing an otherwise compatible
descriptor, or needs a new signed data-only release if its restrictions
change. Unaccepted app updates leave optional sources dormant, not a
reason to delay Core operation or silently inherit a receipt.
The combined set includes both independent Service/Machine grants sharing a
physical host and the relevant accepted capture configuration/workload;
independent per-Plugin receipts alone do not establish combined overhead.
Neither separately accepted Core diagnostic capture nor resource receipts
justify unmeasured coactive overhead; accept their intended combined
configuration or leave excess optional acquisition/capture off.
No expensive acceptance
profiling on a live enable. Compare declared and independently measured
costs, never admit if missing,
mismatched, invalid/noisy, unsupported platform or over budget. Enforce
the stricter of signed declaration, accepted producer and Core shared
**combined** target/population caps at scheduling, queue, bytes,
transport/admission and read/sink boundaries. One active local sampler/
in-flight observation per producer host/Service scope, one client
opportunity across all eligible packages; no bonus quota from installing
more. Only generic admitted numeric fact-port state allocated on active
scope. Only enabled measurement records actual bounded observer cost/
opportunities/drops/overhead; unverified cost is not zero. Use approved
producer backoff/skip/pause rules; a cost violation closes optional lane,
reports measured/degraded/paused_cost and resumes only on valid new
admission, never throttles product or uses failure/responsiveness reserve.

Controller is authority; exact scope/lease/generation binding in new
negotiated resource capability and live producer descriptor. Distribute
only while enabled on existing authenticated Machine connection/
heartbeat and authenticated client capability/status paths, no extra
off-state timer/poll. A Machine receives at most 60s local-monotonic
lease, renewed only while enabled; disconnect/service epoch or generation
change expires/revokes. Continuous renewal of the same verified live
generation/target/capability/process scope does not reset producer counters
or spawn a second collector; actual lifetime break/revoke/expiry fences
its baseline and queued evidence. Client descriptor/principal/page scope
at most 5min local-monotonic, live authenticated capability, foreground/
idle producer fences. Bind lease to current connection/service/admission
epoch and unique live request or heartbeat token; local expiry is
conservatively anchored at that request's local monotonic start, not
delayed response receipt, and Controller uses its own expiry/authority.
Client renewal requires a real already-occurring authenticated client
request/response (including an actually due resource flush); the existing
one-way WebSocket Ping or unsolicited status/revoke cannot extend a lease.
Piggyback status/revocation only on compatible existing authenticated
control paths. Late/stale/cached replies cannot extend or resurrect the
lease. No dedicated renewal poll, empty flush or background wake; if no
request is due, expire with a coverage gap. Never capture from stale cache/
hidden/offline/sign-out. No cross-expiry/revocation unsent replay. Disable
at Controller configuration
application closes relay/admission immediately; notify current active
Machine/client via existing negotiated path, stop future work locally on
receipt or lease expiry, cancel/settle one bounded in-flight task and
resource-only buffer (no replay under another generation/principal).
Do not pretend an offline target received revoke; configured off but
unsettled lease is draining/unavailable until observed expiry or receipt.
No new grant/probe when off. Release generation lease after actual
settlement; uncertain stop fences late data and keeps replacement closed
until original lifetime actually settles or is proven gone. Never stop a
product process/app to stop the optional observer. Register an authoritative
Machine-local generation pin under the existing lifecycle owner lock before
runner launch; active/draining/uncertain occupancy retains it through actual
stop proof. Union these pins atomically into generation retirement/GC,
including protection through Machine restart and reconciliation of the
original process lifetime; lack of stop proof is a fenced retained pin,
not permission to delete/relaunch. Resource lease status is separate from
`active_session_leases`, carried only in the negotiated inventory. The
shared convergence planner skips unresolved resource leases; Machine-side
upgrade/uninstall independently closes admission and runs bounded revoke/
settle under the same lifecycle authority before changing active/rollback
links or tombstoning a generation. Unknown stop blocks completion and
replacement, reconciles the same lifecycle/launch receipt, never inferred
from session count. Service data-only Catalog selections likewise pin exact
package/receipt identities while selected or active/draining, revoke and
settle on unselect or generation switch before releasing the lease. Late,
already-admitted verified
pre-revocation evidence is historical; unknown in-flight tail not replayed. Local
retained evidence continues its original retention/no-store visibility;
no automatic purge or re-label to the newly installed release.

**Provider output / shared relay.** Typed `resource_evidence_batch_v1`
admission envelope carries exact server-issued Provider lease/scope and
generation, descriptor/capability ID, dictionary/producer revisions,
bounded immutable batch identity/lifetime, declared source/interval clock
basis, typed producer marker/coverage and approved metric point(s) or
mergeable aggregate projection, optional scoped detail references.
One envelope carries exactly one generation/capability/lease, never a
multi-Provider mixed batch. It is submitted using the existing bounded
transport owner, not a second flush/collector; never expose lease as a
metric label. Core validates private binding against exact installed or
Service-selected generation/current
principal or verified local service/owned unit and closed schema, units,
kind/temporality/labels/cell cap, bytes and deadlines **before** reservation,
dedup/settlement and queue admission. Strip untrusted identities or
undeclared fields; reject malformed/nonmatching input atomically, count
specific loss; no private IDs in metric resources or point labels,
no prompt/body/SQL/process args. No provider-supplied sink or direct
outbound network path. `client_resource_v1`, its separate bounded local
aggregate store and reader are **proposed chg-kaszke dependencies**, not
currently shipped APIs. A new Core-owned authenticated same-origin Matrix
intake `POST /api/observability/resource-batch` carries the closed
`resource_evidence_batch_v1` as uncompressed `application/json`, not a
raw OTLP endpoint. The bounded body (<=8KiB including envelope, further
producer limits) includes schema tag, opaque grant reference (<=64B,
not in URL/labels), exact generation and capability/descriptor/dictionary/
producer revisions, bounded immutable batch ID, producer interval and
coverage, one `client_resource_v1` payload of admitted Delta monotonic Sum
and Delta Histogram aggregate contributions only. Authority comes from
the actual ProductRequest and current grant, not envelope identity claims.
Reject wrong media type/encoding, unknown fields/versions, malformed or
over-budget values before reservation. Return bounded typed admission
receipt or refusal; a success is admission, not proof of retention;
only exact retained proof claims durability. An identical retry during
the original live grant returns its original receipt; conflicting bytes
or revoked/expired grant refuse, no cross-lifetime retry. Existing
`/api/otlp` remains protobuf-only and its latency/operational semantics
unchanged. New intake uses the *same* existing serial idle/flush HTTP slot
and overall queue/age/30s/four-turn and body quotas: choose latency OR due
resource batch, never mix; latency priority, separate pending families,
<=8KiB whole resource envelope and combined wire <=4KiB/awake minute
averaged over >=5min (stricter producer/combined limits apply). No extra
request merely to renew, no third owner, optional retries cannot block
latency. Controller maps accepted typed aggregates to the approved local
resource lane/reader (standard OTLP where applicable); no proprietary
Clio SDK or browser direct Clio. Server returns approved typed points from closed host operation/embedded
seam to Core's bounded admission and standard OTLP local relay; multi-point
server resource emission requires separately accepted actual local Clio
resource-only placement/policy and exact bounded interval query (no new
generic Matrix resource store/reader). Preserve legacy Matrix OTLP
EvidenceSink/LogSource for existing evidence. Use producer `matrix.resource.interval.v1`
and rollup marker semantics, retained original producer coverage/reset
and actual intervals independent of Clio bucket bounds. Core cannot infer
measurement completeness from accepted sink batch. Explicit nonmergeable
when Clio lacks distributions, missing/unaccepted source remains off.
No duplicate writer, forwarding, new sink credential, policy or retry;
retention, aggregation, alert episodes, sample/transport/observer budgets
and source-specific scope remain producer-owned. All new resource
evidence local-only by default; existing egress permissions unaffected.

**Closed resource report custody (not a raw store).** While its exact
generation/target/capability lease is active, a Provider may use
`resource_query_local` against only its own authorized configured local
resource source: typed exact family/interval read, source/store generation,
bounded work/count/point/byte/page/deadline and coverage; no path, arbitrary
filter/SQL, cross-Provider/private body access or remote fan-out. For server
resources this requires the accepted generic Clio exact-read contract and
actual local resource-only policy; retain source read receipt/window/
coverage, never derive producer-reset/coverage from ingest bucket.
Provider computes its own closed-hour/day compatible aggregates, budgets
and episode state while active, not Core or UI on read. Use
`publish_resource_rollup` with the typed
`resource_rollup_publish_v1` envelope: exact active grant, source/target/
producer generation, catalog/semantic/budget revision, report kind/closed
interval, mergeable summary/episode + coverage and bounded source-read
receipt/evidence refs. No raw points, bodies, raw page/owner/unit keys or
arbitrary artifact path. Validate authority, current grant and source
receipt/coverage, shape/unit/size against accepted producer contract at
admission and before commit. A weak/incomplete source receipt cannot
assert a complete report. Store only these immutable closed summaries in
a separately capped private local resource-report archive, not a generic
Matrix raw store/TSDB, legacy wait_cache_daily or frontend latency store.
Core owns bounded custody, schema/identity/coverage validation/retention
and historical read, not aggregation/verdict/episode computation.
Cap actual physical bytes/age per approved producer population/host and
combined quota, max 1 MiB/report including metadata (server's approved
stricter daily/hourly caps win); no borrowing other lanes or uncapped
index. Stable identity binds source/generation/report kind/window/
semantic/rule revision + content digest; atomic bounded publication and
receipt, equal replay reuses receipt, no unknown effect replay. A candidate
for same window/revision may advance selected immutable report only on
proven compatible nonconflicting stronger coverage, never overwrite
last complete with a partial/conflicting attempt; expose gaps/conflicts.
No permission change from a report. On revoke close publication/fact
admission first; only already committed/confirmed original evidence is
historical, unknown remains unresolved. No new rollup after lease loss.
Generic Core reader serves authorized retained reports after disable/
uninstall without waking Provider or evaluating new metrics/episodes.
Keep original source/generation/coverage and exact retained semantics;
unsupported old schema stays unavailable. Only generic bounded expiry/
cleanup of owned archive files runs independently on existing diagnostic
maintenance, no off-state sampling, report recomputation or automatic
scan. This adds only the closed report custody boundary, not a duplicate
raw resource sink; client/producer-specific report schedules and
budgets remain their own approved contracts.

**Health and disabled behavior.** Catalog exposes Core-owned typed
Provider summary: capability class/target, installed or selected exact identity or
null, selected and effective admission, declared and measured cost/receipt
status, supported vs unsupported platform/build/scope, last observed
sample/health/errors/coverage and age when available, source-policy and
retention/query capabilities. Closed acquisition states:
`not_installed`, `disabled`, `unsupported`, `awaiting_acceptance`,
`ownership_conflict`, `active`, `paused_cost`, `draining`,
`unavailable` (typed cause); Machine connectivity separately offline,
producer observation coverage and query scan coverage separately. Use
closed reason codes (e.g. no_active_generation, not_selected, master_off,
permit_absent, scope_off, plugin_disabled, abi/platform/build_mismatch,
source_policy_absent, receipt_missing/mismatch/invalid, placement_unavailable, overlap,
cost_exceeded, pressure_backoff, revoke_unconfirmed, lease_expired,
source_unavailable, invalid_output); recorded failures follow the
typed signal registry. No raw error/body/path. Compute
absent/disabled/compatibility health from existing signed inventory,
current policy and retained permitted metadata, not a polling probe or
collector launch. A missing optional lane has identity null and explicit
availability, no synthetic metric names, zero or expected "complete"
population. Only authoritative compatible Machine inventory absence or
authoritative absence of a Service data-only selection is `not_installed`
(for the latter, reason `not_selected`); published but unselected is not
active. Missing/stale/unverified selected Catalog release is unavailable,
not proof of absence. Old/offline/unverified Machine inventory reports unavailable/
unsupported and last observed identity/status if permitted, not assumed
absence. If configured disabled with unresolved lifetime, show draining
rather than a confirmed stopped sampler. No-cost sample missing is unknown. Historical permitted
accepted records can be read on demand (original generation/interval/
coverage, labelled historical and current Provider state), not interpreted
as live/healthy or used to re-enable. Readbacks never invoke a Provider or
renew a lease. Core operational traces/logs/latency remain readable and
unchanged with none installed.

Absent/disabled steady-state acceptance: deterministic zero launches,
timers, optional imports/chunk fetches, observer/hook registration,
native lookups, OS reads, optional counter updates, allocation/serializing/
relay/retained writes and resource callbacks after revoke/
settlement; same Core business effects/health and existing observations.
No resource Provider starts or renews independent Core enhanced timing/
clock probes. With those separate default-off diagnostic switches off,
the full baseline also has zero additional timing reads and clock probes;
if explicitly enabled they have their own measured cost and coverage,
not a resource Provider charge or proof of all-off parity.
Resource Providers off by default even after installation. Explicit
on-demand diagnostic **reads of retained evidence** still have bounded
read cost, not collection. Prove existing operational capture unaffected,
including native shells and legacy endpoints described above. Use
producer's exact same-build paired A/B, quiet-host and physical-device
acceptance only for enabled cohorts, independent measured receipts,
runtime cap/pressure/cancel/revocation and old/new exact-generation fixtures.
No new resource acquisition when disabled; inherited legacy diagnostic
read shim must be retired before claiming final all-disabled probe parity.

### Boundaries and data flow

```
Core client / Controller / Machine / worker
  existing sampled operational W3C/typed health/failure evidence
       -> authenticated intake / owned runtime wire -> local Core evidence
  Optional installed/Service-selected + admitted Resource Evidence Provider drivers (OFF default)
       -> bounded generation/scope/manifest admission -> local resource store
       -> client existing relay or standard local OTLP (approved Clio);
          no new output when disabled, no Provider call on read

Observability UI              /matrix:perf (Matrix read program)
          \                         /
           Controller typed query/projection service
            signed Provider inventory / policy / health (no live collection)
              | local read adapters     | authenticated, negotiated READ request
              |                         +---- Machine A -> local adapters
              |                         +---- Machine B -> local adapters
              |                         +---- offline -> explicit coverage
              +---- Workshop-local sources / admitted historical optional aggregates
                 bounded k-way merge, coverage, clock map, no write effects
```

Storage Machine is not necessarily emitting Machine; a browser/native client
is an independent emitter, not a pretend Machine (the Controller stores its
accepted OTLP locally). Retain the observing-host authority and original local
format. Matrix already retains OTLP protobuf (including separate frontend
histograms) and Clio-compatible logs. The same local read interface adapts
these and a configured standalone Clio source via its pinned generic read
contract. For a new standalone Clio sink, Matrix authenticates, rate-limits
and sanitizes first and emits **standard OTLP** to the configured local
endpoint; Clio requires no client-specific ingest feature. Do not move
existing evidence, replace its writer, centralize trace forwarding or depend on
Clio serve for offline reads. One authoritative source per population; any
temporary migration shadow is labelled and excluded from aggregation.
Existing optional external egress policy is unchanged. No Clio-specific client
SDK. Generic Clio's current metric interval contract (req-b20004 at 64983279)
accepts gauges, delta sums and delta explicit/exponential histograms, not
cumulative streams. Keep Matrix's retained OTLP temporality and existing
reader semantics; emit only supported standard OTLP into a generic sink,
never silently feed cumulative counts or reinterpret unsupported points.
This is an adapter compatibility boundary, not a new Clio ingest request.

Define a local read adapter (Matrix-owned typed query, result, source ID,
capabilities). Only configured source aliases; support Matrix OTLP SQLite
logs/traces/metrics, existing frontend aggregates and anomaly/incident/signal
projection, and version-matched generic Clio query when accepted. No new
SQL, shell, remote URI, filesystem locator, regex or unconstrained attribute
query from UI/AI. Only source implementation knows local paths. Supplemental
host aggregate adapters are available only through an accepted optional
Provider capability (historical retained reads permitted); use the same
bounded selection contract, explicit scrape provenance and coverage.
An overlapping mirrored source is not independent evidence. Retain quantities/units/source semantics, not a new
event store. Querying the colocated Controller and Workshop Machine must not count
one physical store twice, including reader admission on the physical store.

**Matrix diagnostic SQLite reader isolation.** The existing
`SqliteStore::query_with_deadline` and `metrics` in
`src/logs/storage.rs` hold `.logs.lock` shared for the whole scan;
`storage/aggregate.rs` hardcodes a five-second deadline and append/maintenance
take the same lock exclusively. Do not place this path behind a frequent
federated read unchanged. Factor a bounded local observational reader over
the existing formats and aggregation semantics: brief nonblocking
metadata/identity snapshot, verified closed/immutable segment reads outside
the directory lock where safe, otherwise cancellable short per-segment
slices. Hold any shared directory lock at most 50ms per slice including
snapshot/open/scan, never across an await or the whole query. Release it
between slices and give writers a scheduling opportunity (at least 50ms
before another shared-lock slice; defer/stop on busy or observed writer
pressure). Do not start uncancellable bulk I/O under a shared lock; if a
backend cannot enforce the slice bound, do not admit that path. Count a
stalled in-flight read until actually settled, and record a bound breach.
The ordinary append and maintenance path keeps priority. One active diagnostic scan per physical store, even with colocated aliases.
Revalidate file identities, store generation and retained/high-water
boundaries; changed or pruned inputs yield explicit partial/expiry, not a
claim of a frozen scan or an indefinite pin of retired files. Use cancellable
SQL step/progress bounds and an absolute shared deadline for both detail and
aggregate work (no five-second inner scan); count visited/decoded input
and histogram work, not just projected rows. If a source cannot provide
these bounds or a sound snapshot, disable that adapter/read or return
partial. Never issue a continuation after scan/deadline exhaustion,
including when an old query path would have emitted a cursor. This is
diagnostic storage reader work, not a change to product Store scheduling,
transaction rules, SQLite observation hooks or writer/retention policy.
Acceptance compares concurrent append/maintenance/drops and real business
work under the same fixture; no new writer starvation or missed evidence
from enabling query traffic.

**Producer / consumer interface.** Map the accepted Resource Evidence
Provider's versioned dictionary/catalog into
the finite query catalog rather than prescribing a second on-disk schema:
stable metric ID and measurement revision, kind/unit/temporality and reset
identity, origin/storage/clock basis, interval endpoints and cadence,
bounded role/Machine/build/client-kind/engine/lane dimensions, mergeable
population statistics, expected/sample/observed/lost/missing interval
coverage, capability and allowed aggregation/comparison, and accepted
budget/verdict/alert rule references. A producer may expose a bounded aggregate
projection instead of raw rows. If a field or merge representation is
unsupported, preserve its limitation; do not invent a value or verdict.
Private owner-authorized span/log evidence references may identify
session/incarnation/execution/connection/turn; those identities do not label
resource metric series or enter shared aggregate cache keys as user dimensions.
Join the resource producer, chg-q9hvcn frontend aggregate evidence and
chg-kaszke client-resource evidence only at the **display/correlation** axis.
Each has its own resolved windows, expected interval/sample denominators,
capabilities, coverage and predicates; query separately where needed, report
the actual resolved interval per track. Do not force a common sampling grid,
recompute producer verdicts against another cohort, or use the RUM evidence
window as a resource ceiling denominator. The find/compare primitives consume
accepted budget/breach/alert evidence; they do not define a new alert policy.

The prior reviewed server producer draft (now being revised as an optional
Plugin) specifies the OTel semconv 1.45 subset
only for quantities with matching semantics; preserve current/sampled-peak/
true-lifetime-peak, charge/RSS/PSS/footprint, actual monotonic same-lifetime
delta/endpoints and supported extrema separately. Distinguish runtime vs
execution placement, enrolled host, role/service, source/scope/capability/
build, and finite operation/route/device/origin/workload buckets. No exact
session/execution/connection/page/PID/trace/principal/account identities
in **metric labels or metric resources**; instance/epoch fencing remains
internal to the producer, exact unit/connection identity only scoped private
log/span detail. Do not extrapolate sampled units to full totals.
Its proposed local projection window is 5m–30d, <=1.5s/source,
4,096 records/family/day, 65,536 points/window, <=20 rows/12 trend points
per page and 12 KiB, independent of RUM/client resource budgets. Honor these
stricter producer ceilings as well as federation ceilings, not widen a
shorter window or finer step silently; catalog reports supported windows/
resolution. Preserve its proposed independent 7d raw, 30d hourly, 90d daily
retention (not a change to existing budgets). Consume its accepted verdict
and episode states, not recreate them: complete retained interval evidence,
same-generation endpoints, >=80% scheduled/source-scope coverage,
>=20 delivered histogram observations for percentiles, overflow unknown;
disabled/unavailable/incomplete/insufficient/observed/pass/warn/breach
remain distinct. Exact thresholds, episode/alert policy, capture and optional
profile limits remain entirely in the producer's own approved package.
The adapter can return nonmergeable summaries when histogram distributions
are unavailable and then withhold a global merge/rank. Use the proposed
single producer-owned `contracts/resource-telemetry-instruments.json`
name/type/unit/label manifest shared with chg-kaszke after both approvals;
this consumer maps its versioned dictionary and tests compatible decoding,
does not create another manifest or assume responsibility for its writer.
Carry exact nullable extrema and gauge last timestamp vs sampled max,
covered monotonic duration and counter-lifetime/reset semantics, complete
histogram edges/counts/sum when available, gap ranges and producer-issued
budget/rule revision, verdict and alert episode.

The prior reviewed client producer draft (now being revised as an optional
Plugin) uses service.name/service.version, os.type,
closed matrix.component, matrix.resource.source/coverage; preserve the
producer coverage enum separately from federation availability, scan and
clock state. Form factor, engine, platform, native/installed/tab container,
loaded Web and native build and admitted workload/visibility/phase/context
buckets remain distinct. Use standard process/system/network instruments
only for actual OS measurements with matching units/types; Apple footprint
is not RSS, one-core percent is not normalized utilization ratio, logical
browser/cache/IDB I/O is not physical IO, and daily MetricKit report scope
is not an interval/page sample. Match only accepted semantic revisions of
matrix.client.* and common standard metrics. No raw resource sample, page
ID, PID, URL, stack, or exact owner/session/connection inference from a
cohort/time overlap. Exact correlation requires separately authorized trusted
lifecycle detail. No third client collector, additional flush or unadmitted
native bridge; use the bounded local aggregate reader of the accepted
chg-kaszke resource lane when implemented, not a currently available reader.

### Origin, correlation and capture

For logs/spans retain standard OTLP `service.name`, `service.instance.id`,
`service.version`,
`host.id`/`host.name` and process role/instance (PID alone is not identity);
reuse existing Matrix `cowboy.machine.id`/`host.id`, `cowboy.session.id` and
generation mapping, normalize to typed projected keys
`origin.machine_id`, `origin.role`, `origin.instance_id`,
`storage_machine_id`, `source_id`, `record_key`.
Stamp actual Controller, Machine, worker and adapter build/release where known
(not whichever release is currently online). A client has closed kind
(desktop_shell, ios_shell, pwa, browser/other), platform, engine, admitted
capability, Web build, shell build where available, and short-lived client
instance. Unsupported measurements/build identity are unknown. Classify
client-reported provenance as such; it cannot establish host/session authority.

Use W3C v00 sampled trace/span/parent (links where true asynchronous relation)
from the existing carrier, plus Controller-established scope and exact owned
session incarnation/agent, execution instance, connection and turn or client command ID where
actually bound. IDs are correlation, **never** authorization. Legacy
`s:<session>` anomaly/incident trace hints remain hints, not W3C IDs. Model
resource tracks by finite dimensions (role, build, machine, client kind,
engine, pool/lane etc.); no per-session/client/trace or exact execution,
connection, page, process/PID, principal or account identity in metric
labels, metric resources or egress. Instance/epoch needed for dedup/reset
is internal; detail identifiers belong only in local, scoped diagnostic
records. Do not return owner hashes, private nonce, paths, raw protobuf,
arbitrary attributes, prompt/response/tools, document/SQL values or process
arguments. Typed diagnostic code and existing admitted sanitized source
site/fingerprint are sufficient for attribution. Preserve the authority
binding before attaching identifiers to local spans.

**Scope evidence precedes federation.** Today's Controller span resource
(`src/otlp.rs::runtime_span`) has an owner stamp but lacks session/Machine
association; `RuntimeTelemetry` is an ephemeral, bounded correlation map.
Machine-local runtime spans in `src/logs/capture.rs` carry a bare session ID,
not an incarnation, agent or trusted correlation binding. In slice A,
before remote reads or wider timing, attach a Controller-written private
scope stamp **only to already sampled, newly retained authorized runtime
spans**; no standalone added sampling event or timer. If no bound span
is retained, discovery is unavailable. It binds W3C trace and private correlation
to authoritative principal, session incarnation/agent, observed runtime/
execution Machine, connection/turn/command identity when known. Derive it
after existing admission/visibility fences; unknown identity remains unknown.
Persist only within existing local diagnostic evidence admission, retention
and caps, not in transcript, durable command/Store state or an authority
ledger; never export the stamp or nonce. Store enough local trace-to-scope
evidence to discover the binding after Controller restart/map eviction.
A local owned but unbound browser span is not proof of a remote session.

Before slice D's negotiated Machine/worker stamps are actually available,
existing Machine detail with bare or missing scope is **admin-operator
(or existing auth-off) only**; Product operators retain safe closed aggregate
reads and a generic scope-unavailable trace lane, even with a session ID.
No heuristic backfill from session names, current placement or trace ID.
With D enabled, remote selection uses bounded exact trusted scope stamps
created by the Controller and retained by the observing resource, then
rechecks current ownership and incarnation/agent visibility at the Controller.
An expired/lost binding, deleted/unresolvable session or scope mismatch does
not authorize remote detail. Trace-ID-only discovery uses owned local
binding evidence, partitions reused IDs by proven correlation, and reveals
neither foreign matches nor counts. Scope evidence is correlation, never a
grant; reauthorize persisted evidence on every read and continuation.

Keep current Core operational trace sampling, budgets and replay/expiry
rules. Improve attribution of already measured boundaries without new
sampling. Optional enhanced Core timing on already sampled roots, admitted
only with `telemetry.perf_trace_timing_enabled` and independent accepted
exact-build diagnostic cost evidence, can measure
missing first live output boundaries: worker emission/tunnel
handoff, Controller receive/admission/fan-out, client receive and committed
render/frame opportunity (label accurately, not proof of paint). Measure
bounded per-turn first/completion or coalesced-stream summaries, not every
token, keystroke, rAF or WS update. Reconnect, UI response and failures use
their existing explicit roots/codes; actual association only, no join by
session/time alone. Measure spans using monotonic durations; if no first
output, nothing to measure. Do not ascribe upstream model time from an ACP
wait. A Matrix-owned Provider adapter may extend the context across its owned
boundary only with negotiated support and its normal release/approval; no
propagation into arbitrary Provider CLI args/env, native ACP payload or
vendor/model request; display otherwise opaque ACP wait. New metadata stays
outside durable business events, queue, transcript or snapshots. Invalid,
untraced, replayed, foreign or expired metadata cannot change delivery; use
existing fences and independent typed failures. Trace sampling and
capture/retention policies are separate from scan completeness: retain
bounded started/finished/dropped/unsupported observation counts where
available, never imply an unsampled span was observed.

**Timestamp admission.** Existing client `src/otlp.rs` validates span
duration before independently clamping both endpoints to the Controller
wall-clock range; that can collapse a valid skewed interval to zero.
`RuntimeTelemetry::accept` also drops forwarded spans on an absolute
Controller wall-time test. In A, retain original validated emitter
start/end and duration in the local OTLP evidence, with Controller
observation time and explicit clock quality, not the two clamped endpoints.
Keep existing raw duration limits (client 1,800s, runtime `MAX_AGE`) and
nonzero valid IDs, validate raw ordering/overflow before timestamp
normalization. Missing/zero time is unknown and malformed duration is
refused with typed cause, not a fabricated zero-duration span. A local
monotonic duration is measured only when the source actually measured it;
other admitted durations are reported/derived, not assumed monotonic.
Skew does not make a validated span empty. If existing external delivery
requires its compatibility-normalized timestamp projection, keep it
separate and strip private scope/clock evidence; never use it to overwrite
the authoritative local record or change export authorization.
Machine-local spans already bypass the Controller's absolute wall filter.
For forwarded runtime records, keep authenticated connection, nonce,
session, ID/replay, monotonic lifetime and duration fences; do not reject a
valid bounded record merely for cross-Machine wall skew. Retain it
unaligned/skewed and report rejected/expired records separately. Retention,
dedup and local query selection still use observation time; no broader
capture or egress scope.

### Clock model and window selection

Controller reference windows are absolute UTC epoch-ms half-open `[from,to)`;
relative windows resolve once. Source adapters declare observed/ingest,
effective/emitter or interval clock and precision. For Matrix retained logs
use observed time for selection (client relay observed at Controller), preserving
original event/span start/end and monotonic duration for display. Resource
points retain measured interval and labels; convert units only losslessly or
declare approximation. The requested reference window is not a replacement
for a producer's interval convention (e.g. resource `(from,to]` or
Clio's inclusive effective-time record filter). Translate with the stated
endpoint/precision semantics, keep original bounds and actual covered
monotonic duration, use only eligible source intervals for aggregation.
An interval crossing an unsound boundary stays labelled partial/unmapped;
never shift a right-inclusive bucket into another population or split it
without source evidence. Clio may lack observation timestamps; distinguish that,
do not re-label emitter time as receive time. Existing overview/anomaly/
incident helpers have inclusive millisecond right edges, while SqliteStore
uses a half-open observed-time filter. Add an explicit endpoint seam to
the shared readers: new perf selection is half-open; old API/legacy CLI
semantics and bucket assignment remain unchanged. Where only an inclusive
integer-time reader is supported, translate `to_exclusive - one source
precision tick` with checked arithmetic and echo both resolved bounds; no
extra endpoint record. Golden tests compare identical populations
(`[from,to)` vs legacy `[from,to-1ms]` for millisecond events), including
adjacent windows and exact ties; legacy final bucket assignment stays
unchanged, new bucket grid/resolution is declared. Native metric interval
conventions remain distinct.

The existing Machine heartbeat is Machine -> Controller every 15s; its
one-way timestamp is not a clock sample. Only with the independent
`telemetry.perf_clock_alignment_enabled` switch, accepted exact-build
diagnostic cost evidence and negotiated clock capability,
the Controller may reply to an incoming heartbeat with a separate bounded
**Controller -> Machine clock probe** (nonce/service/connection epoch,
at most once per 60s, one outstanding, five-second expiry). Take c0 at the
Controller send boundary, m1 at Machine receive, m2 at its echo send, c3
at Controller receipt; each includes local wall/monotonic stamp. The small
Machine -> Controller echo is optional low-priority diagnostic traffic.
Neither receipt nor rejection changes heartbeat/liveness state, and no
new timer, queue wait, retry or probe while business traffic has pressure
or the clock switch is off. This is an independently controlled Core
correlation cost, not resource acquisition or a ResourceCapability;
resource Provider admission neither enables nor is required for it.
Historical anchors/unaligned Core operation spans remain readable in off
state. Never enable extra measurement by query or silently on a resource
grant. With all default-off switches and Providers off, no added capture/
clock-probe work beyond existing operational measurements.
For a sound exchange Controller-minus-emitter offset lies in
`[c0-m1,c3-m2]`; midpoint estimate and uncertainty at least half interval
width plus timer precision and drift. Check local wall vs monotonic interval
and nonnegative round trip minus remote elapsed within precision; reject
nonce/epoch mismatch, inverted/implausible or stepped clocks. Reconnect,
boot or detected wall step starts a new clock mapping epoch.

Persist at most one compact accepted anchor per host per five minutes
(prefer low-delay sample), plus bounded discontinuity evidence, in a
Controller-local optional diagnostic clock lane with max seven days and
4 MiB actual total, no per-heartbeat records or raw forwarding. Reserved
failure/latency/resource budgets may not be consumed; if the local backend
cannot account/evict this lane independently, keep only bounded live
anchors and mark historical mapping unavailable. Anchor retention/eviction
is explicit, including after Controller restart. Stamp new eligible local
diagnostic records with a proven clock domain/epoch (boot, clock-discontinuity
generation; not a metric label). A worker clock is associated with the
Machine sample only with evidence of the same actual host clock domain
and compatible epoch; no inference from current placement or PID.
Legacy unstamped records in a step-overlap or otherwise ambiguous epoch
are unmapped, not assigned to an arbitrary epoch by wall time.

Historical alignment uses a valid same-epoch anchor within 15min of the
record (prefer bracketing/nearest), widening uncertainty by a documented
source drift envelope (at least 500 ppm allowance times elapsed distance)
and precision. Only map when the epoch and bound can be established;
if drift/clock-step evidence is missing or uncertainty exceeds two seconds,
show unaligned, not a fabricated exact offset. This is a display estimate
under stated assumptions, never a cross-host latency measurement. Freeze
anchors/quality for a query and its continuation. Client alignment, only under an admitted optional capability, may use
the equivalent existing live command/ACK four-stamp exchange, with
authenticated page/native epoch and final observation conveyed in an
already admitted telemetry batch; no periodic new client probe or extra
flush. Treat reported client clocks as reported estimates. Idle, hidden,
old or unsupported clients without sound samples remain unaligned.
Original/received time and local duration remain useful. The Controller's
receive time does not prove when a remote operation started.

For mapped source windows, translate and expand by bounded uncertainty; retain
actual queried windows and uncertain boundary items. If source epoch/time
translation cannot be bounded, exact-ID/time search can yield local-clock
hints but mark temporal coverage incomplete; allow an explicit bounded
source-local clock window for one selected source when needed. No
extrapolation using today's offset. Do not invent precise ordering,
redistribute uncertain histogram buckets or subtract wall clocks across processes to compute latency.
Render a shared reference axis with uncertainty bands; an unmapped lane is
explicitly unaligned. Parent/link evidence, not timestamp containment,
establishes causality; asynchronous children may finish after a parent.

### One typed read service (UI and AI)

Reuse existing diagnostics control domain, HTTP ProductOrAdminOperator scope,
no-store response and MCP bounded read framework. Add
`diagnostics.perf` with a tagged `query.kind`; HTTP
`GET /api/observability/perf` accepts the same closed typed parameters
(using the existing query-envelope mapping). One query/projection engine;
no separate AI analytics API. Discover the request/result schema via
`matrix.control.describe("diagnostics.perf")` and a small `catalog` kind
(source/Machine capabilities, Core or optional Provider identity/health/
admission/cost metadata, metric ID, semantic revision, units, kind,
time basis, allowed dimensions, comparison/aggregation rules, explicit
not_installed/disabled states for expected optional lanes). Validate both
ends against the catalog. No custom SQL/PromQL/LogsQL, scripts or free-form
query language. Six analytical primitives:

| Kind | Input besides common scope/window | Result |
| --- | --- | --- |
| find | signal class/code or approved SLO/resource-budget filter | Ranked, paged anomaly, incident, SLO bucket, breach/coverage or candidate regression references. Existing budget definitions only. |
| trace | exact W3C trace ID, optional scoped session/turn or evidence reference | Projected span/log event rows and scoped links/parents, original and mapped times, source/clock quality; missing lane explicit. |
| series | catalogued metric IDs (up to 4), step, allowed group dimensions | Time-bucketed values, sample/population/interval gaps and units per series/source. |
| top | metric ID, allowed grouping (e.g. pool/origin or route), stat | Globally ranked groups only with mergeable evidence; else stated per-source ranks/partial. |
| compare | two absolute ranges or matched build cohorts, metric/group | Side-by-side compatible values, sample/coverage, change and uncertainty; no change for incompatible/unavailable or ratio vs zero baseline. |
| around | time anchor or evidence ref, bounded before/after, scoped session/connection/turn or machine/process | Nearby typed events and aggregate track refs, distinguishing measured relation from temporal coincidence. No unbounded expansion. |

Exact request seam: all `query` values are flat scalar string/number/bool
(as required by `control/validation.rs`); no nested HTTP/MCP query objects.
The closed field groups are:

| Scope | Flat parameters (reject conflicting or unknown combinations) |
| --- | --- |
| Common | `kind`, `population` (one producer lane), `window` OR `from_ms,to_ms` (default 24h, absolute reference window; trace/around narrower), `machines`, `source`, `role`, `client_kind`, `platform`, `surface`, `engine`, `build`, `source_revision`, resource-only `provider_id,provider_generation,capability_id,include_history` (boolean explicit retained history when absent/disabled), optional authorized `session_id,connection_id,turn_id`, `limit` |
| find / catalog | `signal_class,code,budget_status` for find; catalog optional `metric_ids,source,provider_id,coverage_detail` (boolean); catalog needs no time range unless requesting window coverage |
| trace | `trace_id` (exact W3C) or scoped `ref`; optional `clock=source` only with one selected source and explicit local-clock range (default reference) |
| series / top | `metric_ids` CSV (max four; top one), `step_ms` (series), `group_by` CSV of allowed dimensions, `stat` catalog enum |
| compare | target common range/build, `baseline_from_ms,baseline_to_ms` exact pair OR same range with `baseline_build` and target `build`, one ID in `metric_ids`, `group_by,stat`; pin both arms and share the page work deadline |
| around | `ref` OR `anchor_ms`, `before_ms,after_ms` (default 5m each, nonnegative, positive bounded sum; no conflicting common range), allowed scope filters; typed links rather than an unbounded cross-population scan |
| continue | `kind,cursor` only (or exact repeated canonical filters); immutable bound request, never re-resolve a relative window |

CSV/scalar filters together <=16 values, each closed/bounded token. Cap
the **encoded query string at 2,048 bytes** before dispatch (HTTP and MCP).
Continuation is a short opaque handle, not embedded source state or
authorization; cap handle at 64 ASCII bytes and evidence `ref` at 512 bytes. Selection uses one producer
population/lane per page; metric IDs and compare pairs share semantics.
UI/agents compose separate reads and use around/find links to other
populations. New ID values use existing opaque identifier rules, W3C IDs
stay standard. Report resolved ranges, resolution and unsupported
combinations, not silent widening; do not log private query values.
Result `cowboy.observability.perf/v1`: resolved query/window, source snapshot,
coverage, clock quality, typed rows/series, omission/paging evidence and
non-secret evidence references (source/record key, resolved range, kind and
scope; link revalidates authority, never a bearer credential). Keep native
precision for duration; encode timestamps outside exact JSON integer range
losslessly (e.g. nanoseconds as decimal strings). Legacy reads keep their
meaning and response schemas; new local adapters reuse their computations.

**Authority.** Current product operator (including Owner) sees own
session/anomaly/span detail, checked against server-owned principal and session
incarnation or trusted owner stamp on evidence. Product aggregate permissions
stay as today for closed service-wide cohorts without private dimensions;
only explicit admin operator or auth-off as existing policy permits all
owners. Trace IDs, correlation, client fields or peer hints grant no authority.
Before narrowing, counting, grouping, ranking, linking or caching, enforce
scope at source and recheck when projecting at Controller, including
pagination and current owner/session visibility. For trace-only queries
use persisted, proven owned local binding evidence. An authorized session
filter may narrow exact bound Machine detail, but cannot make a bare-session
legacy record trusted. Before D, remote unbound detail remains admin-only;
no remote Product detail via trace guesses or incomplete scope.
If a W3C ID matches multiple independently bound correlations, return
separate scoped candidates; join only proven correlation and
session/incarnation/agent, not ID equality. Unbound rows cannot enter
Product remote detail; give generic scope-unavailable coverage, not foreign
existence/counts.
Do not infer scope from the host of a session or expose raw site paths.
Authenticate remote reads as the existing Controller on its current Machine
connection; use finite source selection, request ID/connection epoch/service
binding and authorization-scoped selector. Reject stale replies. No agent
direct remote read credential, worker wake, state/lease mutation, account
change, provider invocation or privileged command.

**Work and response limits (initial hard ceilings).** One source-target is
Controller-local or one Machine, across all its adapters. Window 1m–30d (or
narrow around-anchor interval within this maximum); absolute range always
bounded. At most 8 targets per page including local; 4 parallel target
queries; larger inventories explicitly select/page target groups (not a
globally ranked complete result). At most 4 in-flight federated pages per
Controller, 2 per caller; per-caller token bucket 2/s, burst 4. One active
diagnostic scan per target and physical store; no unbounded queued scans.
Each target has 1.5s, 8,192 scanned records, 65,536 metric points, 16 MiB
decoded scan bytes, at most 16 configured source streams and 64 visited
segments per page; respect stricter underlying budgets. Compare arms and
epoch slices share, not multiply, these budgets. Total page deadline 3s
including fan-out/merge; no late work keeping permits alive invisibly
(cooperative scan cancellation or killed bounded reader, still-running
tasks continue consuming permits). One Machine reply/frame <=16 KiB
including envelope; intermediate Controller merge <=256 KiB/page, no
unbounded per-source buffers. Final **12 KiB serialized projection** incl
metadata, max 32 detail rows OR 48 total bucket points across all returned
series/sources (not per series), <=4 metric IDs; actual bytes can reduce
either count. Use compact per-series headers and point tuples. Reserve
all selected target statuses (<=8 compact typed summaries, <=512 bytes
each including reasons/omission hints) plus query/cursor metadata first.
Detailed source/gap descriptors can be paged via catalog coverage-detail
reads; if capped, report omitted descriptor count and scoped continuation/
narrow hint, never silently omit a target or compute verdict from visible
rows. If even mandatory metadata will not fit, refuse with a typed
narrow-targets/filter reason, not a success. A single row that cannot fit
is explicit omission/incomplete with no unsound continuation. The cap is measured on encoded JSON, including
escaped text, cursor and all metadata; do not enlarge it for Web relative
to AI. Default series resolution can be coarse and explicit; narrower
steps require paging/narrow scope. Output limits are not population loss
unless evidence itself was omitted/unknown. No large frame or scan on the heartbeat, runtime or
Store writer lane. Low-priority bounded diagnostic queue with business
traffic preferred between small frames, drop diagnostic before pressure
can stall/disconnect normal work. Cancel or abandon on view close, timeout,
connection replacement or authority loss; no retries on the transport loop,
no automatic full traversal. Single-flight compatible scoped reads and
reuse only bounded immutable closed evidence caches (max 64 compact pages,
5m TTL; no cache crossing owner, query, source-generation or clock map).
Historical cached data is labelled with its observed state; cannot answer
for a newly offline source as live. Admission saturation is typed busy
(`429` + retry-after for HTTP), not an ever-growing task list. Keep distinct
frontend latency, client-resource, server-resource, and detail scan/point/
response budgets and cache/admission lanes, including existing local readers'
reserved limits; one population cannot spend another's budget or wait in its
lane. Apply global federation bounds additionally, with nonblocking admission
and explicit busy/deferred status if a shared target is occupied. No extra
worker pool or query pressure on the existing frontend path.

**Coverage and merge.** Snapshot the requested authorized Machine/source
and optional-Provider inventory including not_installed/disabled/unsupported/
unavailable/offline, not just responding or active sources. No selected
resource Provider/acquisition capability -> return explicit availability
and no scan or collection (unless explicitly reading permitted retained
historical evidence). Provider health reflects installed exact release and
effective lease/cost status, not active probe. Distinguish current disabled
state from historical interval observation/scan coverage.
Per target and source report availability (including offline), scan coverage
complete/partial/unverified/unavailable, source reasons, retained and
scanned intervals, selection clock, missing/invalid intervals,
capture/sample/delivery/loss evidence, conflicts, and truncation vs sound
pagination. Unsupported capability, stale data, incomplete scan, retention
gap, missing observed interval and unobserved page tail do not yield a pass.
A complete local scan with no retained matches does not mean no failure;
only claim evidence under that selection and capture policy. Preserve
existing SQLite sampled/observed intervals and RUM population/verdict
requirements; coverage is computed before display cap and across the
requested population, never just rows on screen. In the current SQLite
five-minute marker, five drains, 295–305 sampled seconds, every sampled
second observed, zero unobserved connections and a matching 295–305s
interval span are required (`src/logs/sqlite_metrics.rs` used marker,
`req-y10001/02`). Preserve separate Machine and pool namespace windows;
missing intervals and hook/drop evidence cannot produce complete coverage.
The existing RUM gate remains complete/non-conflicting, >=20 samples
and >=80% observed delivery in the identical closed cohort; do not mix
engine/build/source/phase or claim a missing page tail was observed. Show source separation
when an aggregate is not sound. All sources unavailable differs from some
successful partial; offline is not itself loss of retained evidence.

For detail, use stable source/store generation + record key; for replicated
runtime spans dedupe only with proven matching origin/identity/scope and
equal measurement, prefer local origin, mark differing copies conflicting.
Do not dedupe events by timestamp, message or trace ID alone. Translate
each fixed clock epoch slice, order by selected normalized observation-time
key plus stable source/record key (unmapped records use explicitly separate,
deterministic source-local order); rendering span starts is separate from
page order. K-way merge needs the next head or proven exhaustion of every
included ordered source before consuming it. Use a bounded **ephemeral
Controller cursor registry** instead of serializing per-source state into
GET: at most 32 live cursor states, two active continuation chains per
principal, 64 KiB/state and 2 MiB total, absolute five-minute lifetime from
initial query, not renewed by use. The <=64-byte opaque handle is bound to
caller/scope, schema, resolved filters/original windows, source inventory/
generations, cursor per source and consumed tie keys, frozen clock map and
snapshot/high-water. Keep only compact projected heads/positions sufficient
for ordered continuation; cap source reader leases and pin no retired
file indefinitely. Replay an immutable issued page/token while its state
is retained and reauthorized; never advance twice. Restart/eviction/source
lease expiry returns typed cursor-expired/restart, not a silently newer
snapshot; if state will not fit, narrow/page targets or no cursor.
Never substitute changed window, offset or source. Return no continuation on
incomplete scan, unsupported ordering/unstable snapshot, unaccounted
oversized row or unavailable source that prevents proof of ordered
continuation. Retention/rotation and late arrivals preserve pinned semantics
or expire explicitly. Recheck current authority on every continuation,
including cache/handle replay; no persistent cursor database.

For aggregate, only merge same semantic revision, time basis, unit, phase,
cohort and compatible population, with mergeable statistics across disjoint
sources/intervals: sums/counts/deltas, labelled extrema, appropriate gauge
latest/max (not arbitrary sum), explicit or compatible exponential histogram
buckets with declared approximation/bound. No average of percentiles, no
global top-K from truncated per-source top-K, no conflation of cumulative
epochs, mirrored copies, Blink/WebKit, active/boot or sampled vs full
denominators. If complete candidate group merge is too expensive, return
per-source results or partial/unsupported, not an invented global rank.
For SQLite distributions retain req-y10003 (global/detail pairing,
per-series cumulative differences and resets, exact min/max and unknown
overflow percentiles; pre-window baseline is not a counted sample).
Do not zero-fill absent resource points or re-bin a bucket whose time or
histogram semantics cannot be established. Compare compatible cohorts
only; match workload/capture conditions and use existing SLO gates
(`req-9f6aka`, `req-v10009/10`).

### One workspace and one skill

Extend existing Observability navigation and dashboard within Matrix (not
an external viewer or Plugin-defined dashboard). Core operation lanes are
always present. A compact Providers/capabilities section lists exact
installed or Service-selected generation, supported target, effective state and declared/
measured cost/coverage; absent/disabled tracks have labelled not installed/
disabled states, not empty passing charts. Link to existing Plugin lifecycle
and owner-scoped Service configuration controls for installation/enable/
disable; no automatic install or enable, no extra background health poll.
Historical optional provider evidence explicitly labelled. Info keeps
compact operational status/link rather than another resource dashboard.
Shared scope/time selector, Machine/client/build filters,
coverage legend and selected evidence reference persist across overview,
bugs/anomalies, Trace/Perf and storage/source drill-ins. A session action,
anomaly/incident row, selected SLO bucket or build comparison opens the
same Trace/Perf workspace with resolved filters. Desktop: command/keyboard
reachable filters and next/previous evidence, shared crosshair/zoom/time axis,
span waterfall grouped by emitter Machine/role (client | Controller@Workshop |
Machine@selected host | worker | owned adapter/opaque ACP), resource tracks
aligned below (optional admitted CPU/memory/IO/PSI/runtime resource tracks, existing
Core SQLite wait/hold/pool and operational WS backpressure as supported). Select a span or resource interval to show
typed evidence/nearby events and evidence link; use existing chart/status
tokens, uncertainty/gap bands and text equivalents, no color-only state.
Mobile: read above, thumb-reachable persistent bottom workbench with
window/scope, view, next/previous and zoom controls; lane list/detail sheet
with shared anchor when waterfall cannot fit. Container-aware sizing,
44/48px controls where existing UX contract requires, scaled text, no gesture
conflict or clipped active states. Maintain focus/scroll across incremental
pages; cancel stale filter requests, show previous result as stale until
replacement, distinguish no-match/loading/denied/offline/partial. Load only
when view active and on explicit actions; bounded mount/points/lanes,
no ambient polling/retry, eager raw data, global subscription or DOM scan
on interaction path. Reuse browser conformance fixture in both themes and
narrow/wide layouts, trusted keyboard/touch flows; no signed-in production
browser or Claude chrome-devtools MCP.

Enhance the existing repository-owned `/matrix:perf` built-in at
`src/cowboy_skills_catalog/perf/SKILL.md`, not a parallel skill. Begin with
discovery + coverage, `find -> trace -> around/series/top -> compare ->
hypothesis -> isolated Lab/reproduction -> fail-before/pass-after lock ->
complete gate -> accepted release -> post-deploy observation`. Recipes:
reconnect (client attempt/ready, WS/Machine timing, distinguish pressure and
network), UI jank (operation/engine/active cohort, frame/long-task evidence),
memory growth (process footprint vs heap, repeated-cycle and device-specific
ceiling), SQLite contention (waiter versus holder vs pool or executor gaps),
tunnel stalls (heartbeat, actual measured phases, queue/resource tracks).
Use the existing frontend-performance skill for workload/ci-count/Lab,
Clio/Victoria skills only for separately authorized source/host debugging.
Start with catalog Provider availability and acquisition/coverage/cost
status: not installed/disabled is a missing optional capability, not a
healthy resource sample; never enable or install a Provider to make a read
without separately authorized configuration/lifecycle effect.
Evidence output cites exact resolved bounds, source/clock/coverage,
metric semantics/samples, evidence links, reproduction and file:line,
what remains a hypothesis, test/commit/activation receipts. Do not infer
causation merely from same-time spikes. If not reproducible or insufficient
coverage, report gap/evidence, not another speculative fix. No automated
production profile or telemetry widening; future on-demand profiling is an
explicit effect with a separate approved scope, never a hidden read. It
may retain separately capped Matrix profile artifacts with scoped,
reauthorized links from diagnostic events, not embed large profiles in
query pages or add a Clio profile dependency.

## Migration / Compatibility

Proceed in independently verifiable slices, without waiting for remote
collection or an all-Machine cutover:

| Slice | Scope and admission | Acceptance before advancing |
| --- | --- | --- |
| A: Core local query / trace scope | Controller-only typed reads of existing operational evidence, absent optional resource lanes, safe diagnostic SQLite reader, boundary/cursor, private local existing trace scope and skew correction. Add negotiated nullable optional memory DTO for compatibility; legacy inherited read-only path temporarily separate. No new resource measurement, wire/SDK/Store migration or Machine release. | Golden legacy/local parity, two-owner/restart/trace collision, duration and bounded read isolation/cursor fixtures. Core operations/telemetry unchanged, disabled optional lane zero new sampler. Controller first. |
| B: one workspace / consumers | Shared Web Trace/Perf and compact Info/admin with explicit Provider states and optional nullable metrics. Update compatible Web/native/host consumers before retirement of legacy direct diagnostic probes. | UI/MCP identical refs/status, no automatic provider sample/install, desktop/mobile handoffs, absent/stale/disabled gaps, stale query cancellation, deterministic mount/work, quiet Lab. Controller before Web; no Machine release. |
| C: signed extension and negotiated federation | Separate owner accepted protected SDK/wire/worker-generation maintenance below; Controller and Web decode new Plugin kind/release and status/master/permit before Machine capability; signed stage/probe remains disabled. Batch required C/D optional provider, clock and runtime wire shapes under accepted generation where feasible. Legacy peers no new kinds/fields; remote unbound detail admin-only. Add exact generic Clio adapter after accepted version. | Plugin signing/catalog/transfer/stage/rollback/uninstall, generation/lease/receipt, old decoder, cost/ownership/disabled and mixed Controller/Machine/worker query harness, isolation, protected interface and writer compatibility. No active-session recycle; no resource emission by installation. |
| D: admitted optional Providers / trace detail | Producer owners release signed exact resource Plugins and matched native/Web/host drivers after their own approvals/receipts; local Clio policy prerequisite for new server points. Owner permits each exact tested generation; separate Core clock/return timing switch and accepted diagnostic receipt (no resource Provider required). Controller first; no extra protected change without separate maintenance. | Exact driver/build/manifest, staged disabled and enabled/disable/revoke/reconnect/failure/overhead/caps/zero off, actual runtime/ACP and old vector scope tests; quiet same-build A/B/physical WebKit/device and independent producer/diagnostic acceptance. Unsupported stays absent. |
| E: correlate and ratchet | Consume accepted optional client/server producer catalogs/coverage and approved host sources, legacy diagnostic read migration completes only after consumers accepted. Core query/UI/skill unchanged in absence; detailed tracks/compare links when evidence available. | Prove no diagnostic-only Core probe after retirement, actual component/Plugin/source/build/device receipts and independent off/on workload; complete field coverage or explicit missing status on four Machines and three client kinds. No unapproved collection/ceiling policy. |

New behavior switches use Service TOML (`telemetry.perf_federation_enabled`,
`telemetry.perf_trace_timing_enabled`, `telemetry.perf_clock_alignment_enabled`,
each false by default, independently controlled). Read federation never
enables capture. Enhanced Core timing and clock alignment require their
own accepted compatible `core_perf_cost_v1` evidence, not a resource
Provider. Device TOML declares bounded local reader/timing capability.
Missing accepted evidence means no effect, not a new acceptance probe.
Resource Provider master/exact generation permit and
additional producer scope are defined above; independently disable without
uninstalling. Service live fleet kill switches use
existing `configuration.service` / `configuration.service_set` scoped
revision-checked control and `configuration.read("service")` status.
Concrete req-4p2k7e exception: Device config schema via
`configuration.schema("device")`, effective reader/capture capability
read-only via `machines.read(...,{section:"capabilities"})` and perf
catalog; Device validation/edit via owner-local `matrix config check`
and typed Device CLI only. No new remote Device config-document reader/writer or authority. No behavioral env/separate policy JSON. Existing capture/export
switches unchanged; exact local source aliases and immutable reader
versions are host wiring. Rollback disables/revokes optional grants and
query/timing paths, settles pending readers/collectors and leaves original
evidence and Core APIs valid. Before old binary/config rollback remove
only new unsupported policy keys/empty sections and validate with the
actual rollback binary's config check; no stale lease or unknown kind
inventory to an older decoder.

**Release fence (req-4p2k7g).** C changes the protected
`components/plugin-sdk/src` kind/contract and `components/wire/src`
Machine protocol for Plugin capability/admission, read and optional clock
frames; D may change protected runtime trace wire. The retained-worker check in
`flake.nix` and `nix/retained-worker-interface.nix` hashes the entire wire,
SDK and dependency interface. A new wire/SDK file is drift even if its message is Controller–Machine
only or Plugin-only. A pending-interface exception can permit a
developer gate, never a host-only artifact. **C is not a resident-only
release on the old worker pin.** Before protected-interface integration/
activation, obtain explicit owner maintenance acceptance of exact generation
and worker pin advancement; preferably batch C and D's optional negotiated Plugin and wire shapes
under one accepted generation, with new behavior disabled.
Build the exact verified full Machine/worker/Code/Zed bundle as the candidate
worker input, not as a reader-only replacement for an installed writer.
Advance `cowboy-workers` only to the separately accepted source/generation,
recheck byte identity and clear matching pending drift, run the complete
gate on the integrated pin revision before the appropriate artifact.
Writer-enabled targets require the writer-host artifact with the newly
accepted compatible retained worker input, reader floor and writer startup
admission; never activate an ordinary reader-only full/bootstrap artifact
to silently downgrade an installed writer. Reader-only targets use their
accepted selection; preserve cold-recovery input and saved executor digests.
If acceptance, interface check, writer or executor compatibility is missing,
stop C/D deployment at A/B; never bypass release checks or force a pin.
No change to req-4p2k7g, worker retention rules or existing writer authority.
After the one-time shared interface acceptance, ordinary compatible
resource Plugin releases use independent signed lifecycle, no Core
restart/worker-pin change. The proposed `plugins/resource-server/native`
standalone native Cargo workspace has its own exact lock and signed
collector artifacts; add the explicit root workspace exclusion at that
one-time protected-interface acceptance, not during ordinary collector
updates. Subsequent Plugin source/lock releases do not change the
root protected Cargo/SDK/wire manifests. New host adapter ABI, Web/native module or
protected interface needs compatible exact build/maintenance; a data-only
Plugin upgrade cannot install new executable code into an old app.

Gate all three peer boundaries independently: Client–Controller descriptor/
build/emission, Controller–Machine signed Plugin/admission/read/clock/context,
and Machine–worker IPC capability
(protocol 12 at base). Old peer combinations use exactly legacy frames and
trace carrier/SpanRecord stages; `runtime_trace.rs::deserialize_spans`
discards the entire diagnostics vector if one record is unknown, so new
fields/stages cannot be sent to an old worker or old decoder even inside an
otherwise optional envelope. Use a negotiated compatible extension/variant
or original vector, never rely on old decoders ignoring individual new
records. D only emits/accepts bound detail on the supported exact runtime
and generation, otherwise explicit legacy/unsupported scope. No coupling
to deferred Session mutation authority phase 5a, flow credits/ACK or durable
ordering; read-only query transport. No Machine/worker release or
conversation-store migration is necessary for A/B.

At implementation integrate without squash and run the complete pinned
`nix develop -c just check-compact` on the exact integrated committed source
before every narrow release (rerun after integration advances). No code or
host release before approval. Controller before compatible Web and Machine
emission; separate explicit Machine/worker/adapter maintenance acceptance
as above. Follow AGENTS.md (quiet active turns, exact component and retained
worker/writer/executor receipts, /healthz, /version, SPA version/cache
headers, all Machines present; actual native build/upload and physical
device receipts for native behavior). Observe exact build/source cohorts
after each activation; do not claim proof from compilation, admission,
pending review or partial evidence. Any normative departure returns for
owner approval.

## Delta

Targets: new `specs/domains/observability/federated-performance.md` mapped to affected areas in
`specs/vasco-spec.ts` at close, plus explicit baseline- bound modifications of req-5r8c2a/2c in
Plugin releases and req-v10011 in Telemetry and diagnostic logs. Existing operational
telemetry/retention/ frontend budgets remain intact; optional resource Provider integration is
separately gated. Planned anchors below are obligations, not run tests.

### ADDED req-fp7001: Local-first, source-independent performance evidence

Matrix exposes a single diagnostic model over observing-host local stores. Core retains only
necessary existing operational evidence and shared read/authorization/admission/presentation;
analytical CPU/memory/I/O sampling belongs to optional Resource Evidence Provider Plugins
(req-fp7009–11). Use standard OTLP for emission; preserve existing bounded storage, independent
durable incident/failure and accounting/conversation ownership. Client ingress is
Matrix-authenticated, bounded, sanitized and deduplicated; no client-specific Clio feature. Clio
is a generic bounded offline source. Matrix adapts retained formats without dual counting,
remote database copies, mandatory trace warehouse or changing outbound delivery policy. Identify
origin, storage source, record key, service/process/build/client-kind, capabilities and time
basis where proven; absent provenance is unknown. Only finite metric labels/resources (no exact
session, execution, connection, page, PID, trace, account or principal identity); content-free
scoped detail, no raw page OTLP. Respect adapter temporality (generic Clio currently gauges and
delta sums/histograms only); preserve the existing Matrix reader semantics and use official OTLP
interfaces, not a private SDK.

- Verified-by: manual:Planned source conformance fixture (Matrix SQLite, UI aggregate/anomaly, generic Clio, same-store co-location and mirrored-source dedup); prove existing writers and policies unchanged.

### ADDED req-fp7002: Owned trace correlation and bounded capture

Reuse validated W3C sampled trace context, nonce and session/turn/connection authority through
owned Controller–Machine–worker boundaries and live output timing. Monotonic durations, actual
stage semantics, first/completion or bounded coalesced stream summaries only; opaque
ACP/provider time unless an owned adapter explicitly supports tracing. Correlation is not
authority; legacy hints are not W3C IDs. No tracing payload in durable business state, native
ACP, unowned Provider env/args, or per-token/keystroke instrumentation. Preserve sampling,
failure lane, existing caps/replay fences; metadata loss never changes business results.
Optional enhanced Core timing is only on already sampled roots with `telemetry.perf_trace_timing_enabled`
and matching independent accepted `core_perf_cost_v1` evidence; default off, no resource Provider
dependency or new root/timer. Preserve existing sampled operation traces/attribution while off.
New capture is opt-in, bounded and capability-negotiated at Client–Controller,
Controller–Machine and Machine–worker IPC independently. Old peer receives only legacy trace
records; no unknown stage/field that drops a diagnostics vector. Before federation retain
server-derived trace-to-scope binding in bounded private local diagnostics (owner, session
incarnation/agent, authorized Machine/runtime/turn context where known) across map
eviction/restart; not business state or authority, never egress the stamp/nonce.

- Verified-by: manual:Planned real runtime/ACP trace fixture including first and return path and old/new IPC vectors, scope/foreign output/replay/cancel/history, skewed raw times preserved, malformed metadata and full telemetry queue; no content or business delay.
- Verified-by: check:desktop-performance-ab

### ADDED req-fp7003: Read-only negotiated federation and authority

The Controller reads a finite authorized source snapshot (including offline) on demand via typed
local adapters and existing authenticated Machine wire. Gate protocol, service, connection
incarnation and read capability; no arbitrary executable/path/query or writes and no Worker
wake. Apply exact operator session/owner authority before population operations and on every
reply/link/cursor; product scope cannot widen through trace guess, cache or peer hint;
independently bound correlations sharing an ID are distinct. Existing closed service aggregate
and explicit admin policy remain. Machine-origin legacy/unbound detail is
admin-operator/auth-off only; Product remote trace discovery requires retained owned binding
plus exact trusted scope-stamped records and current visibility, never bare session ID or ID
guess, including after restart, deletion or agent advance. Separate default-off
`telemetry.perf_federation_enabled`, trace timing and clock alignment Service switches use
owner revision-checked MCP controls; read does not activate capture, diagnostic timing receipt
is independent of resource admission. Device schema and effective
advertised capability (not a remote config document) are read-only discovery; Device edit/
validation owner-local under req-4p2k7e exception, no new remote Device write authority or
behavior env. No raw content, owner/nonce, arbitrary attributes or raw files in UI/AI. No-store
and current typed MCP discovery.

- Verified-by: manual:Planned mixed-version/connection-replacement and two-owner fixture covering trace-only after restart/map eviction, same-ID collisions, unbound legacy scope, agent advance/deletion, aggregate, cursor/revocation/shared cache, forbidden selectors and no worker/state changes.

### ADDED req-fp7004: Finite query work and honest continuation

One finite typed diagnostic service shares query and merge semantics between HTTP UI and MCP.
Read queries never invoke resource Providers or renew capture leases; absent optional sources
supply typed availability instead of a scan. Hard ceilings: 1m–30d bounded window (shorter
around-anchor allowed); 8 targets/page including local, 4 parallel, 4 in-flight pages globally,
2/caller and rate 2/s (burst 4). One active scan per target and physical store, 1.5s, 8,192
scanned records, 65,536 metric points, 16 MiB decoded scan, 16 streams, 64 visited segments
across adapters/compare arms. Stricter producer limits apply. Total 3s, 16 KiB Machine
reply/frame, 256 KiB merge working memory/page, 12 KiB encoded final projection incl metadata
and max 32 detail rows OR 48 total bucket points across series/sources, max 4 metric IDs.
Reserve all target statuses (<=512 bytes each), page/narrow omitted source detail explicitly.
Flat typed GET/MCP query parameters, <=2,048 encoded query bytes; no nested query objects. Short
cursor handle <=64 ASCII bytes in bounded ephemeral registry (32 states, 2 chains/caller, 64
KiB/state and 2 MiB total, absolute 5m expiry); immutable replay while retained,
restart/eviction/lease expiry explicit, reauthorize on every use. No whole-window diagnostic
SQLite shared lock; bounded cancellable reader slices <=50ms lock hold, release/yield >=50ms
before another, defer under writer pressure; both detail and aggregate use the same absolute
limits. No five-second inner scan in the federated aggregate path, no cursor on budget
exhaustion; record actual uncancellable stalls without replacing unsettled readers. Bound
intermediate work and encoded output, including coverage and cursor metadata. No oversized row
silently skipped. Keep distinct frontend latency, client-resource, server-resource and detail
query lanes/scan/point/ response/cache budgets in addition to global limits; respect tighter
producer window, resolution, scan, result and retention limits. No population spends another's
budget. Cache only immutable scoped evidence (max 64 pages, 5m TTL), never cross
owner/query/source/clock generation or population. Admit without blocking runtime/heartbeat,
Store or client work; bounded low-priority diagnostic queue, cancel/settle tasks, drop on
pressure with reason, no unbounded backlogs. Page via stable total selection ordering with
source/record tie key, immutable scope/window/source snapshot/cursor and frozen clock mapping;
only issue continuation with proven next heads/exhaustion, expire/restart on invalid snapshot or
incomplete scan. Page size is separate from input coverage and aggregate population.

- Verified-by: manual:Planned bounded multi-source reader fixture with ties, late arrivals, rotation, incomplete scan/no cursor, encoded URI/JSON/metadata and handle/replay/expiry caps, record/byte/deadline limits, cancellation, oversized row, concurrent diagnostic SQLite append/maintenance and saturated business/diagnostic lanes.

### ADDED req-fp7005: Clock alignment shows its uncertainty

Validate raw span time ordering/duration (1,800s client, runtime existing MAX_AGE), retain
original valid emitter endpoints and measured or reported duration before any compatibility
normalization; unknown times remain unknown. Keep observation clock separate. Runtime
correlation/lifetime/ replay fences remain; valid skewed spans are unaligned, not zeroed or
discarded solely by Controller wall skew. Only with independent default-off
`telemetry.perf_clock_alignment_enabled`, matching accepted `core_perf_cost_v1` and negotiated
support (no resource Provider dependency), use optional authenticated Controller probe after
Machine heartbeat <=1/60s, one outstanding/5s expiry, four local wall/monotonic stamps; separate
diagnostic echo never affects heartbeat. Offset C-minus-M for valid exchange is bounded by
[c0-m1,c3-m2], with midpoint estimate and uncertainty including timer precision/drift. Persist
<=1 compact anchor/host/5min (+ bounded discontinuity evidence), optional 7d/4 MiB
Controller-local isolated clock lane, otherwise live only. Record actual clock domain/epoch;
ambiguous legacy step overlaps unaligned. Same-epoch anchor within 15min and documented
drift/precision bound (at least 500 ppm allowance across distance), estimated uncertainty <=2s
or unaligned; freeze map for query/cursor. Client exchange only on existing authenticated live
commands/batches, no new periodic probe. One-way latency is not offset. Do not apply current
offsets to historical records or infer cross-host elapsed duration by wall-clock subtraction.
Show stale/missing/skewed clocks and uncertain intervals; unaligned lane remains useful. Causal
parent/link evidence stays distinct from approximate temporal association.

- Verified-by: manual:Planned deterministic fake clocks with asymmetric delay, heartbeat probe/echo throttling, RTT/elapsed inconsistency, large skew/duration preservation, jumps/overlap/unstamped records, boot/reconnect/restart, sparse anchor retention/expiry/drift, stale/no anchors, interval/boundary mapping; no false latency or reordered continuation.

### ADDED req-fp7006: Coverage-gated analytics across distinct populations

One typed read operation `diagnostics.perf` and `GET /api/observability/perf` share
`cowboy.observability.perf/v1`, a bounded catalog and six primitives: find
(anomaly/incident/approved budget evidence), trace (exact W3C ID plus scoped correlation),
series (time-bucketed typed metrics), top (rank compatible groups), compare (matched absolute
windows/builds), around (bounded correlated context). Each returns resolved ranges, per-target
availability (including offline), source scan complete/partial/unverified/unavailable,
population coverage, optional Provider acquisition/health (not_installed/disabled/unsupported/
awaiting_acceptance/ownership_conflict/active/paused_cost/draining/ unavailable), clock quality,
typed result and non-secret reauthorized evidence reference; existing read schemas remain.
Reference event selection is half-open; explicit source clock/endpoint adapter for legacy
inclusive integer timestamps (matching population at `to-1` tick), preserve producer interval
conventions and legacy APIs. Compare flat baseline window/build fields and around anchor/ref +
bounded before/after are discovery-typed scalars. No boundary duplicate, silent clock
substitution or interval rebin. Preserve each source's retention, query, capture/delivery,
capability and sampling constraints and distinguish output truncation from missing input. No
unknown-as-pass, unknown-as-zero, inferred absence from sampled traces or global rank from
omitted groups. Compute comparisons/aggregates only for compatible cohorts, units, revisions and
disjoint mergeable populations; retain whole bucket counts/metadata, not averaged p95s. Preserve
existing population/SLO gates and SQLite sampled/observed intervals (including req-y10003
aggregate semantics). Map accepted producer metric/revision, units, temporality, intervals,
allowed dimensions, capability, coverage, merge rules and verdict refs into the query catalog.
Resource, RUM and client-resource windows/denominators remain independent, aligned only for
display and correlation, not a shared verdict population. Unsupported or unverified evidence is
explicit; resource budget/cohort/verdict/alert ownership stays with the accepted producer spec.
Producer observation coverage is distinct from scan, availability and clock quality. Preserve
closed measurement semantics and capability cohorts; never use a browser estimate as OS resource
measurement or infer exact page/session/connection from an aggregate overlap. Only trusted
scoped lifecycle evidence authorizes detail correlation; resource series never expose raw
samples or private IDs.

- Verified-by: manual:Planned mixed complete/partial/offline/unverified source fixtures, duplicate/conflicting spans, compatible/incompatible histograms/delta resets, gauge and ranking semantics, engine/build separation, exact inclusive/half-open boundary parity and SQLite observation gaps.

### ADDED req-fp7007: Unified responsive Trace/Perf view

Within the existing dashboard show the shared scope/time axis, Core operational evidence always,
optional Provider status/availability/cost and only its admitted or labelled historical resource
tracks, span lanes, resource tracks, coverage gaps/unmapped clock indicators, typed details and
evidence links; session/anomaly/SLO/build links open that same workspace. Keep existing evidence
readers viable under mixed releases. Align supported CPU, memory, IO, PSI, runtime queue/busy,
SQLite and WS tracks beneath emitter/process lanes; unsupported tracks and opaque ACP remain
explicit. Desktop commands and keyboard navigation; Mobile bottom workbench and container-aware
lane detail; text/accessible statuses and global font scaling. No read work while closed, no
collection/Plugin install or enable from read, bounded mounts and on-demand queries, cancel
stale work, preserve focus and interaction continuity, use existing UI primitives.

- Verified-by: manual:Planned real theme browser conformance flow in both themes at Desktop and narrow Mobile sizes; keyboard, touch targets, shared anchor, source gaps, stale/denied/missing data, handoffs, bounded mounts and no requests after close.

### ADDED req-fp7008: One evidence-driven performance skill and release acceptance

Extend the existing Matrix perf built-in to compose catalogued bounded find, trace, series, top,
compare and around reads with exact evidence links, coverage and scope; include reconnect, UI
jank, memory growth, SQLite contention and tunnel-stall playbooks; refer to existing specialized
Lab/Clio/host skills within authority. Fix measured causes with fail-before/pass-after
regression locks, quiet unprofiled Lab receipts and independent attribution profiles; physical
WebKit acceptance separate. Compare before/after same-build capture off/on before enabling new
paths (zero added long tasks, existing paired latency bounds), bound server reader/sampler
perturbation under representative streaming/heartbeat/Store workload. No unapproved Machine or
Provider release, capture/profiling effect or host collector change. C/D protected wire/Plugin
SDK changes require separately accepted worker-generation maintenance/pin advance under
req-4p2k7g; no host-only artifact with drift or forced pin, preserve writer capability via
accepted compatible writer-host artifact, saved executor digests and startup admission. Gate
old/new Machine–worker IPC separately. Any future separately approved profile uses capped Matrix
artifacts and scoped references, no Clio profiling dependency. Record complete gate on exact
integrated commit, component activation, actual source/build/device coverage and remaining
unmeasured gaps.

- Verified-by: manual:Planned five playbook fixture walks from evidence ref through matching MCP/UI query, cause versus hypothesis and regression proof; approved exact-build and post-activation receipts.
- Verified-by: check:retained-worker-interface-check
- Verified-by: check:check-compact

### ADDED req-fp7009: Resource evidence is an optional signed Provider extension

Use new PluginKind `resource_evidence_provider` payload v1 under the existing signed
Catalog/exact generation/lease/lifecycle (req-5r8c2a/2c/2d/2e/2g), not Agent or TelemetryBackend.
Installation/selection/publication never means enabled. Max 32 closed capability rows and 256
metric IDs/payload, finite source/scope/family/dictionary, exact identity/component/driver/platform/build.
Provider code in plugins; `isolated_host` uses signed native collector role and Machine lease
runner (req-5r8c2g), with lease-gated preallocated typed fact ports, no executable callback/per-event IPC.
Client `embedded_client` is exact Service-selected signed Catalog data (req-5r8c2d), no Machine
runtime/install dependency. Lazy Web module/static signed native adapter with actual accepted
full build/module/ABI, live principal/dataset/page/capability; no downloaded code, separate installer or
extra native/idle/flush owner. Native follows trusted configured HTTPS main-frame req-n9s002:
host-owned one-use nonce and monotonic start on real existing authenticated Core request,
matched grant carrier, actual view/origin/compiled binding and hard local scope/cost caps.
No claim of independent cryptographic response attestation, no cookie/key/native HTTP channel;
Controller validates actual grant at admission. If trusted carrier unavailable, unsupported.
No arbitrary code/command/path/PID/credential access or privilege. OS-report intervals require
proven actual owner/dataset/enrollment/build/policy continuity, not lease or overlap inference.
Simultaneous client packages share one in-flight opportunity/flush owner and combined caps.
Preserve Core reconnect/latency/health evidence without duplicate emission. Server Plugin owns Machine-local scoped collection only; no Service-local supervisor. Columbus owns
host exporters. Host-only `--resource-evidence-service-machine` explicitly names one enrolled
colocated Machine (no default/failover); Service and Machine grants independent even colocated; authenticated host-local
fact session binds exact signed generation, service/target/lease, kernel peer/process lifetime
and verified launch via private Core-derived endpoint, no same-UID/PID-only authority or privilege.
If proof/permission missing, Service resource unsupported; no Core sampler/product effect. One active owner per
target/source population; overlap refused. Protected SDK/wire maintenance and old peer
compatibility remain req-4p2k7g.

- Verified-by: manual:Planned signed resource payload/old schema/host and embedded binding, wrong platform/build/driver/dictionary, scope conflict, stage/install/upgrade/rollback/uninstall, unavailable old Web/native capability fixtures.

### ADDED req-fp7010: Exact cost-gated activation and zero sampling while off

Service TOML live `telemetry.resource_evidence_enabled` false and
`telemetry.resource_evidence_admitted` empty by default (<=64 exact
plugin-id@generation/target/capability selectors, max eight generations; service, registered
Machine or closed client cohort); owner revision-checked MCP controls, intersect trusted
installation or Service exact selection, plugins.disabled, producer scope, target capability and
local source readiness. No automatic enable from publication/install/upgrade/rollback. Signed finite
per-platform cost/capture/queue/transport/retention budgets; independently owner-accepted typed
Catalog receipt (req-5r8c2d) binds actual off/on values and valid workload/track to exact
measurement-contract/driver/ABI/platform/cohort/full-build/cap-set and budget revision. Module/ABI
equality never grants a new build; separately accepted exact build binding required. Combined-set
receipt independent of package references, no re-sign unchanged package; owner permit needed.
Enforce stricter combined
per-target/population bounds (not per-Plugin budget multiplication), skip/downshift/pause on
pressure/cost without affecting product. One current negotiated lease, Machine <=60s and client
<=5min monotonic anchored at request start, revoke/expire on disabled/disconnect/principal/generation;
continuous same lifetime renewal, no dedicated timer/poll/empty flush, client refresh only on real
authenticated existing request/response (one-way Ping insufficient). No hidden/offline capture.
Controller immediate relay refusal, local stop on revoke/expiry, bounded settlement
before release; draining if unconfirmed, fence replacement until actual old lifetime settles,
never stop product process; no cross-lifetime unsent replay. Active/draining generation pins
and lifecycle reconciliation per req-5r8c2e. All absent/disabled settled: zero optional resource
launches/hooks/reads/timers/counters/bridge/imports/queue/relay work, same existing Core health/effects;
independent enhanced Core diagnostic switches default off and do not spend resource budgets.
No resource sampler or policy in Core. Independent valid A/B/device/actual cost
receipts required before enabling; reads of retained evidence allowed.

- Verified-by: manual:Planned independent cost/quiet A/B and fake-time admission, overbudget, kill switch, offline expiry, generation swap, no work after off and identical operational effect/observation fixtures; exact physical-client acceptance as applicable.

### ADDED req-fp7011: Admitted producer evidence and explicit optional coverage

Core validates each `resource_evidence_batch_v1` against one exact installed/Service-selected generation, current
lease/authority, descriptor, accepted dictionary, scope/type/unit/temporality/finite labels and
independent producer budgets before dedup/queue/sink; no raw content or IDs in metric
labels/resources. `client_resource_v1` aggregate lane/store/reader are proposed chg-kaszke;
authenticated same-origin `POST /api/observability/resource-batch`, uncompressed application/json
closed envelope <=8KiB, one grant/capability, typed Delta Sum/Histogram and coverage, bounded
admission receipt, unchanged raw protobuf `/api/otlp`. Same serial idle/flush slot and shared
30s/four-turn/body/queue/age/combined wire caps, latency priority, separate pending families,
no mixed batch/additional renewal/upload owner. Exact identical retry only while live original lease.
Server standard OTLP into accepted local Clio resource-only policy with exact interval query, no new generic
Matrix store, egress or collector. Preserve separate producer marker, source intervals,
coverage/verdict and rollups, no infer from Clio ingest bucket. Provider identity is provenance
not authorization. Catalog/UI expose installed or Service-selected identity or null, capability/build, declared/
measured cost/health, configured/effective state including not_installed, disabled, unsupported,
awaiting_acceptance, ownership_conflict, active, paused_cost, draining, unavailable;
connectivity/scan/producer coverage separate. Authoritative absence of installed or selected generation only
not_installed; unknown/offline/unsupported inventory unavailable/unsupported, never inferred absence. Absent/disabled never zero/pass; historical
permitted accepted evidence labelled original generation/coverage, no reactivation by query.
Core mandatory health/trace/UI/AI always usable; no Plugin launch on reads.

- Verified-by: manual:Planned producer manifest/relay fixtures for wrong/stale generation, wrong scope/tuple/label, unavailable local source, duplicate/partial/conflicting/dropped evidence, same UI/MCP availability and historical scope, no collection from query.

### ADDED req-fp7012: Active Provider report publication and scoped fact sessions

Supply internal resource_fact_snapshot, resource_query_local and publish_resource_rollup only to
exact admitted target/capability lifetime. Machine-local signed collector owns samples; Controller
Service facts require separate service grant and authenticated private local IPC with verified
colocation, exact launch/kernel peer lifetime and current lease. No per-event Plugin IPC, raw paths
or Service-local collector fallback. Query only own verified configured local source with typed
bounded exact read and receipt. Provider computes closed rollup/episode only while active; Core
validates resource_rollup_publish_v1 identity/source/window/coverage/rule/digest and current lease
before immutable atomic publication/receipt into separately capped private local report archive
(max 1 MiB/report, stricter producer/host size/age caps, no raw data/TSDB or borrowed latency/failure
space). Identical replay reuses receipt; only compatible strictly stronger proven coverage may
advance selected report, no weaker/conflicting overwrite or unknown replay. Core serves retained
authorized historical summaries without Provider activation or on-read computation; generic bounded
owned-file expiry only off-state. Profile separately approved safe target/permission or unsupported.

- Verified-by: manual:Planned colocated service/machine independent grants and kernel peer/lifetime failure cases, local source-scoped read and immutable rollup publication/replay/conflict/cap/expiry, revoke/uninstall historical read with zero Provider starts.

### MODIFIED req-5r8c2a @ sha256:9c1235b77b3f: Generic Plugin lifecycle (CR-0, CR-2)

One generic Plugin manifest defines the independently installed product;
Agent Provider is a typed payload, not a second lifecycle. Core owns signing,
Catalog, installation, upgrade, rollback and uninstall.

| Plugin kind | Contract boundary |
| --- | --- |
| Agent Provider | Native runtime, typed Provider contract |
| Authentication Provider | Controller-owned closed driver |
| Code intelligence | Separate Code runtime (Zed) |
| Workspace extension | Bounded workspace resource contract |
| Telemetry backend | Data-only ingestion contract; installation alone grants no egress |
| Memory backend / call profile | Data-only session extensions; placement and grants remain core |
| MCP server / Machine browser | Distinct typed runtime contracts |
| Review extension | Signed data-only Core review contract (req-rr1c06) |
| Resource Evidence Provider | Optional typed scoped resource driver and local evidence contract (req-fp7009–11), no permission to sample from installation alone |

The manifest declares exact ID, SemVer, kind, entry point and component
dependencies. Component dependencies are pinned by exact version. Shared code lives
in components rather than another Plugin's source. Component release schema 3
checks the actual transitive dependency closure; unchanged Plugins may retain
their prior release label only while exact inputs still match. Retiring a
first-party Plugin uses the explicit release removal record, never a rewrite
of historical releases. For memory, new publication, installation,
reactivation of a retained generation and enrollment admit only `zion`
with protocol `zion_http_v1` and tool names from the four-tool Zion catalog.
Previously signed `matrix_http_v1` packages remain decodable and verifiable
for Catalog inspection, Machine inventory, uninstall and retirement. The session must name the active backend in its private
descriptor; there is no implicit host enrollment. Resource Evidence
Providers use the same signed lifecycle: Machine installation for
`isolated_host`, exact Service data-only selection for `embedded_client`,
default disabled. Live exact generation/capability/cost/owner admission
is separate from installation/selection, signing or telemetry egress.
No new general execution or
client/native code-loading authority.

Source: `components/plugin-sdk/src/lib.rs`,
`tools/check-plugin-components.ts`, `tools/plugin-component-closure.ts`.

- Verified-by: `test:components/plugin-sdk/src/lib.rs::manifest_rejects_ranges_and_duplicate_components`
- Verified-by: `check:plugin-check`
- Verified-by: `test:components/plugin-sdk/src/session_extension.rs::memory_contract_round_trips_zion_and_rejects_retired_enrollment`
- Verified-by: `test:components/server/src/plugin_catalog_tests.rs::catalog_inspects_historical_signed_matrix_memory_release`
- Verified-by: `test:components/machine/src/machine_plugins/retirement/tests.rs::historical_matrix_generation_handshakes_and_retires_but_cannot_be_used`
- Verified-by: `test:tools/immutable-publication_test.ts::a historically signed Zion package with obsolete tools cannot be published`
- Verified-by: `test:components/machine/src/machine_plugins/session_extensions.rs::descriptor_carries_active_extensions_and_session_switches`
- Verified-by: `test:components/machine/src/machine_plugins.rs::zed_uses_the_same_signed_plugin_generation_lifecycle`
- Verified-by: manual:Planned signed Resource Evidence Provider lifecycle and installation-is-not-admission fixture.

### MODIFIED req-5r8c2c @ sha256:51c7aa15c606: Decoder compatibility before transfer (CR-6)

The signed Machine hello exposes separate generic Plugin and Agent Provider
contract inventories. Require both applicable predicates for install/upgrade;
a missing or incompatible inventory fails closed before package transfer.
Web selects the newest ready release accepted by both predicates.

Current decoder contracts, not legacy document snapshots:

| Layer | Supported contract |
| --- | --- |
| Plugin SDK | 1.27.0 |
| Manifest / package | 1 / 1 |
| Release | 1–9 (2: host, 3: workspace, 4: execution Agent, 5: session extension, 6: MCP server, 7: Machine browser, 8: ReviewExtension and WorkspaceExtension review support, 9: ResourceEvidenceProvider) |
| Generic host bundle / host spec | 1 / 1 |
| Authentication / Code payload | 1–2 / 1–2 |
| Telemetry payload | 1–2; protocol floors 8 / 9 respectively |
| Resource Evidence Provider | payload 1; release floor 9, Plugin SDK >=1.27.0, post-Welcome negotiated resource capability v1 for host, exact Service-selected data-only descriptor for client |
| Agent Provider | Provider contracts (req-6m3v9e) |

Unsupported future releases may be skipped without decoding their payload;
supported malformed releases are rejected. SDK version checks are prefilters,
not substitutes for structural, interface, platform and digest validation.
The Controller repeats applicable predicates immediately before transfer;
unsupported inventory returns a typed update-Machine explanation, not a raw
foreign decoder error. Retained historical exact-release readers keep their
compatible closed schemas. Old Catalog skips schema 9 before decoding new
kind. Never serialize the new kind in `MachineHello.plugins` or legacy
`MachineEvent::PluginInventory`; announce a closed `ResourcePluginInventoryV1`
only after authenticated Welcome negotiates the proposed resource floor 75.
Missing new
inventory is unavailable, not absence; rollback parks new generations and
cannot remove from filtered membership. Machine-scoped new-kind lifecycle,
transfer and admission require negotiated resource capability; embedded
clients use exact Service selection and compatible client descriptor schema.
Only explicit HTTP
`plugin_schema=2` opt-in gets new-kind inventory/overview/detail/history/
receipt projections, confirmed by `X-Matrix-Plugin-Schema: 2`; centrally filter all nested legacy responses and
legacy WS/MCP/CLI shapes, refuse new-kind effect through legacy decoder.
Recheck actual build/platform/
accepted cost separately for sampling; generic SDK version alone is not
driver or activation proof. See req-4p2k7c, req-rr1c06 and req-fp7009–11.

Source: `components/plugin-sdk/src/lib.rs`, `src/plugin_catalog.rs`,
`components/wire/src/machine_protocol.rs`.

- Verified-by: `test:components/plugin-sdk/src/lib.rs::generic_machine_inventory_rejects_outer_release_and_host_schemas`
- Verified-by: `test:components/server/src/plugin_catalog_tests.rs::reader_ignores_uncommitted_and_future_packages_without_decoding_them`
- Verified-by: `test:web/src/providerSdk.test.ts::generic Plugin capabilities reject a newer outer release before install`
- Verified-by: manual:Planned schema 9 old/new Catalog/Machine/Web/SDK decoder, new Machine with installed resource generation reconnect to old Controller, post-Welcome subset/missing inventory, cached old Web legacy HTTP/WS/history, parked rollback/convergence and retained signed fingerprint parity fixtures.

### MODIFIED req-v10011 @ sha256:3413f62ad542: Service memory versus daemon memory

Keep daemon RSS distinct from total service cgroup memory (which includes
children). The cgroup-v2 peak falls back to current charge when unavailable;
the allocator's compiled policy and runtime override are separate evidence.
Do not interpret fallback counters as independently measured peaks.
These diagnostic-only RSS/cgroup readings are optional Resource Evidence
Provider evidence, not mandatory Core collection. `memory_schema=2` opt-in on
`/api/metrics`, `/api/admin/overview`, `/api/observability/overview` storage.runtime,
confirmed `memory_schema: 2` in modern projection (otherwise decode legacy):
only optional memory fields nullable with provider/availability/observation age
and cgroup_peak_source measured/fallback_current/unavailable; cache only, no
read-induced probe or fake zero. Preserve mandatory operational fields and
capacity/health/reclaim; omit unavailable Prometheus optional series.
Controller first serves both schemas; strict unnegotiated v1 stays unchanged
with labelled inherited read cost while supported Web/native/scrape (including
cached bundles) migrate. Only after verified consumer migration and explicit
accepted retirement floor make v2 default, retire explicit v1 and remove all
diagnostic-only probes. No strict v1 nullable-shape or operational-data failure
during supported transition; blocked retirement is not zero-probe acceptance.
Keep original source/peak semantics.

Source: `src/memory_observability.rs`, `src/observability_overview.rs`,
`components/server-runtime/src/server/observability_api.rs`,
`components/server-auth/src/server/admin_api.rs`.

- Verified-by: manual:Planned strict old Web Info/admin and v2 negotiated consumers, cached old bundles, migration floor/retirement and Prometheus, absent/disabled nullable or omitted resource fields, no read-induced probe, measured vs fallback distinction, unchanged operational health.


### MODIFIED req-5r8c2d @ sha256:f01451de1f35: Catalog publication is not activation (CR-7)

Source-bundled entries are typed unbound descriptions; installable releases
require a trusted signed envelope. Exact generation lookup never substitutes
a different release.

- Catalog refresh stages candidates and publishes the runtime snapshot
  atomically; rejected candidates keep the previous accepted snapshot.
- Released Controller hosts with storage require exact selection before
  activation, regardless of Plugin kind. Publication alone cannot start a
  storage migration. Preflight is not activation or a storage readiness test.
- Source fallback cannot regain authority after successful signed Catalog
  cutover. Retained exact releases remain available to captured leases.
- `embedded_client` resource releases are signed data-only Service selections
  by exact existing owner admission selector, no Machine runtime/platform
  installation (`supported_platforms=[]`, no runtime artifacts/host bundle),
  desired membership or source/latest fallback. Master off
  leaves selection disabled. Pin exact Catalog bytes while selected or
  active/draining; revoke/settle before replacing or forgetting the lease.
- Existing Catalog hosts the immutable bounded `resource-acceptance-v1`
  records (<=16KiB/record, <=512/8MiB total): canonical digest and existing
  namespaced signature under explicitly host-wired independent owner
  acceptance public key (`--resource-cost-acceptance-key`, not a publisher
  key). Typed exact lookup, no in-request scans/package-selected URL;
  match current verified contract, artifact/build/cap-set and budget/track,
  recheck current trust at grant/renewal. ResourceCostReceipt and distinct
  `core_perf_cost_v1` signed records; no automatic activation or self-approval,
  no cyclic receipt reference, and independently appended combined-set
  receipts need no unchanged package re-sign. Pin referenced receipts and
  packages for selected/live/draining scopes, retain historical closed
  evidence under original policy, not perpetual runtime pins.

Source: `src/plugin_catalog.rs`, `src/plugin_activation.rs`.

- Verified-by: `test:components/server/src/plugin_catalog_tests.rs::failed_refresh_keeps_the_previous_catalog_and_runtime_snapshot`
- Verified-by: `test:components/server/src/plugin_catalog_tests.rs::every_released_storage_kind_requires_an_exact_pin_in_both_source_modes`
- Verified-by: `test:components/server/src/plugin_catalog_tests/leases.rs::release_lease_requires_an_exact_signed_entry_and_owns_immutable_bytes`
- Verified-by: manual:Planned data-only exact Service selection with offline/different Machine generations, publication/selection/off separation, wrong/missing acceptance key and artifact/build/receipt, combined-set append, trust/removal revocation and Catalog retention tests.

### MODIFIED req-5r8c2e @ sha256:ebd124de6e95: Machine-scoped stage, probe and retain (CR-7)

Install/upgrade is scoped to one Machine and Plugin. Stage side by side,
verify and probe before changing active generation; failures preserve the
previous installation. Retain active, rollback and leased generations.
Existing sessions do not silently adopt different runtime bytes.

Resource collector launch acquires an authoritative Machine-local generation
pin under lifecycle admission before process start; active/draining/uncertain
pins join retirement under the same owner lock, including restart and actual
process settlement evidence. Negotiated resource lease status is separate
from Agent active_session_leases; planner skips unsettled resource leases.
Machine upgrade/uninstall closes admission then revokes/settles exact
collector under lifecycle authority before active/rollback change or
tombstone. Unknown stop keeps pin and effect fenced, reconcile original
receipt, no release/replacement by absence or unrelated session count.

Service-declared membership is an installation decision distinct from
publication; clients cannot independently mutate that Machine's membership.
Uncertain operations remain fenced until correlated evidence resolves them;
absence alone is not success.

Source: `components/machine/src/machine_plugins.rs`,
`src/machine_convergence.rs`,
`components/server-plugins/src/server/lifecycle.rs`.

- Verified-by: `test:components/machine/src/machine_plugins.rs::signed_provider_installs_exact_runtime_and_uninstalls_as_one_unit`
- Verified-by: `test:components/machine/src/machine_plugins.rs::retention_keeps_active_rollback_and_pinned_generations_only`
- Verified-by: `test:components/machine/src/machine_plugins.rs::later_probe_cannot_tamper_earlier_component_or_shared_cache_blob`
- Verified-by: manual:Planned resource launch/upgrade/uninstall/retention races, active/draining pin and restart, unknown stop/reconcile, disabled selection and old Controller rollback without generation retirement.

### MODIFIED req-5r8c2g @ sha256:daf5f93012b5: Release-bound host invocation (CR-6)

The generic Plugin SDK owns the closed host specification. A released
collector runs from its verified exact generation, not a Controller-supplied
command or filesystem path.

- Resolve a closed host operation against the active release and applicable
  authentication scope. Recheck the signed bundle and runtime before
  invocation; bound the payload, output and process lifetime.
- Host storage, renderer and process declarations are validated at the
  SDK boundary. Declared collector sidecars are typed dependencies, not
  arbitrary command injection.
- Data-only telemetry uses its own export contract, not executable Agent
  hosts.
- `isolated_host` Resource Evidence Provider uses exact signed schema-9
  runtime component `PluginComponentKind::ResourceEvidenceCollector`
  (resource_evidence_collector), one approved native artifact per initial
  platform, no host bundle/host.json or Agent usage binding; existing
  host bundle/spec 1 unchanged. `collect_resource_evidence` is a closed
  internal Machine-local lease runner operation, not one-shot InvokePluginHost
  or public executor. Reuse verified generation/store/staging, private typed
  grant/revoke/settlement and numeric resource_fact_snapshot/resource_query_local/
  publish_resource_rollup and typed batch ports, bounded process/IPC, no
  arbitrary paths/args, per-event or off-state invocation. Revoke/settle and
  pin under req-5r8c2e. `embedded_client` is data-only, no runtime artifacts.

Source: `components/plugin-sdk/src/host.rs`,
`components/machine/src/machine_plugins.rs`, `src/plugin_process.rs`.

- Verified-by: `test:components/plugin-sdk/src/host.rs::host_spec_requires_both_sql_dialects`
- Verified-by: `test:components/plugin-sdk/src/host.rs::usage_sidecar_targets_are_explicit_bounded_loopback_paths`
- Verified-by: `test:src/plugin_process.rs::command_output_is_bounded_before_the_child_exits`
- Verified-by: manual:Planned exact schema-9 collector artifact role, rejection of host bundle/usage and wrong platform/entrypoint, no-sampling stage/probe, continuous renewal and bounded actual stop/revoke fixtures.

## First design review disposition (retained fixes)

Requested one Neon High design review. First attempt `call-fpzs255x` failed
before any prompt (`configuration_unconfirmed`, observed configuration
empty), not a review. Completed fresh review `call-kbwbb5h7`,
Antigravity `gemini-neon-high`, actual `gemini-4-neon` high,
input revision `sha256:28ed5db8743afad9fb0cf3fa8aa86ad094668bc65e83ba3d4853be62d924ed6c`
(draft at `279615585`, base 0c2675a03). Verdict **needs-attention**, five
high and three medium findings. Independently checked against current
tracked source. At final draft, fetched main `4d19f5fba719b6c685e1c760460bdcfb93500626`
had no intervening changes to the relevant trace, diagnostic-store, wire,
release or telemetry specification paths checked. The following dispositions and owner-supplied producer
handoffs amend that draft before approval; this is not a reviewer approve
verdict, not implementation evidence, and no second review/fallback.

| Finding | Verified evidence | Resolution in this proposal and planned lock |
| --- | --- | --- |
| F1 high: protected wire invalidates old worker-pin host release | `flake.nix` retained-worker-interface-drift and release matrix, `nix/retained-worker-interface.nix`, req-4p2k7g; `components/wire/src/runtime_trace.rs::deserialize_spans` drops vectors with unknown records | C/D explicit accepted worker-generation maintenance, Controller first, compatible new pin and writer-host/startup selection, no release if not accepted. Test all three capability intersections, protected-file drift and exact artifact selection. |
| F2 high: missing trace-to-session authority after restart | `src/otlp.rs::runtime_span`, `src/runtime_telemetry.rs` bounded ephemeral map, `src/logs/capture.rs::runtime_spans` bare session | A persists scoped local bind evidence, C legacy remote detail admin-only, D trusted stamps after per-peer acceptance; reauthorize, partition same trace ID. Fixture restart/eviction, two owners, generation/agent advance and deletion. |
| F3 high: skewed span actually disappears or collapses | `src/otlp.rs` raw duration validation then independent `time()` clamps; `src/runtime_telemetry.rs::accept` absolute wall check | Preserve valid original local endpoints/duration and observation clock, label skew, keep auth/replay/lifetime fences; separate existing export normalization. Fixture >5m ahead/>7d behind, zero/inverted/overflow, duplicate/foreign and duration fidelity. |
| F4 high: whole-store diagnostic read lock starves evidence writers | `src/logs/storage.rs::query_with_deadline/metrics`, `storage/aggregate.rs` 5s scan, `storage/append.rs::lock_for_append` exclusive; cursor constructed before budget check | Actual bounded reader slices with yield/writer priority, shared deadline/count/byte controls and no incomplete cursor. Fail-before/pass-after concurrent append/maintenance, cancellation/rotation, slow active segment and aggregate deadline. |
| F5 high: flat GET, oversized cursor and page arithmetic | `components/server-agent-api/src/server/agent_api/control/validation.rs` flat scalar mapping and 16KiB MCP envelope | Exact flat fields, 2KiB encoded query, <=64B handle/ephemeral capped registry, reserve target summaries, <=32 rows/48 total points and exact 12KiB JSON. Test worst-size filters, cursors, coverage, escaping, expiry/replay/cap and UI/MCP parity. |
| F6 medium: wrong heartbeat direction, over-dense anchors, unstamped clock overlap | `components/wire/src/machine_protocol/frame.rs`, `machine_cli.rs`, `machine_connection/frames.rs`, 15s heartbeat; current diagnostic records lack clock epoch | Explicit optional Controller probe after inbound heartbeat, sparse persisted anchors, bounded drift/age and epoch stamps, ambiguous/legacy overlaps unaligned; fake clocks and restart/eviction tests. |
| F7 medium: Device MCP write absent | `components/server-agent-api/src/server/agent_api/observations.rs` schema/read, `control/config_routes.rs` Service-only writes; req-4p2k7e | Fleet Service kill-switch, Device schema/effective status only and owner-local validation/edit, documented exception. Test discovery and no Device write/remote authority. |
| F8 medium: inclusive overview vs half-open store | `src/analytical_query.rs::bucket_start`, `src/observability_overview.rs` inclusive checks, `src/ui_logs.rs`, `src/logs/storage.rs` observed-time SQL | Explicit endpoint seam and identical-window golden fixture, unchanged legacy API semantics and producer native intervals. |

### Companion server review prerequisites

Owner forwarded completed server Neon High review `call-f2y5fwjz`
(3 high, 1 medium) while the Core re-review snapshot was running. The
shared fixes above narrow to Machine-local-only collector, independently
authorized Controller/Machine host-local fact session with actual kernel
peer/lifetime proof, and active-only bounded exact local producer
query/immutable report publication with Core historical custody. No
new raw store, privilege, Service-local collector, off-state rollup,
Clio request or protected-root drift in ordinary Plugin updates. Profile
remains deferred/unsupported without safe accepted permission. These
are companion review dispositions and explicit owner coordination,
not a second Core review or tests already run.

The server owner reports the post-review **unapproved** checkpoint
`4644df134bf23d8c22cfe7f990a0f6198dcd61c7`, pinned `doc-mrbf8r1r`,
with matching Vasco/Controller digest
`sha256:93074de3bd54cb1374df02b059e377a46fd3ac73896844ae451c5c17fc10397b`.
The tracked specification at that commit confirms the placement, scoped
fact-session, exact local query and archive custody prerequisites, and
standalone native workspace boundary. The sibling's approval, when granted,
does not approve this shared Core change, host permission changes or any
deployment. Field activation needs both approved contracts and all applicable
placement, capability and cost receipts. This is a historical checkpoint:
the server owner has since withdrawn its approval request to align the new
Core re-review corrections. Earlier server digests are superseded.

### Optional Provider design re-review disposition

Owner-requested Neon High re-review `call-gmyff837`, Antigravity
`gemini-neon-high` (actual `gemini-4-neon`, high), completed and
`review_complete=true`, verdict **needs-attention**, 5 high and 4 medium.
Reviewed immutable draft `63730772ab072ad39b272bea8201cc83032db142`
against `ccb20f38eb36f2aef0aa5aa283212915b88494ea`, input revision
`sha256:c943cb945454caf2d6925856c4ad8b350f78135e6e49d571e90fa6cab5b9ece3`.
The review checked existing baseline hashes and retained prior fixes
except the new clock gate; cited external companion drafts were a review
gap, not a clean result. Read both result pages, independently checked
the concrete code boundaries and tracked companion proposals. Fetched
main `cc153ed90ab0ec3546490a2d274e53ea4d2c1a0b` has no intervening changes
to the checked SDK/wire, Catalog, host invocation, native bridge, intake,
memory DTO and living requirement source paths since the inventory base.
Resolve the nine findings below once; no confirmation review/Sol fallback.
These are design corrections and planned acceptance locks, not executed
implementation tests or a reviewer approve verdict.

| Finding | Source evidence verified | Resolution and planned lock |
| --- | --- | --- |
| R1 high: pre-Welcome/old Web enum decoding | `components/wire/src/machine_protocol/frame.rs` Challenge only proof version; `components/machine/src/machine_cli.rs` Hello before Welcome; `machine_handshake.rs` closed decode; `web/src/api/upgradesApi.ts`, `web/src/pluginInstallation.ts`, `components/provider-ui/src/pluginKinds.ts` strict kinds. | Always filter new kind in pre-negotiation and legacy frames, explicit post-Welcome resource subset; parked rollback; HTTP plugin_schema=2 with confirmed response, legacy WS/MCP filtering and no legacy effects. Mixed reconnect and cached Web/all nested response fixture. req-5r8c2c. |
| R2 high: collector not constructible via host spec/one-shot RPC | `components/plugin-sdk/src/{host,lib}.rs` closed host schema/roles; `machine_protocol.rs::PluginHostOperation`; `components/machine/src/machine_plugins.rs` Agent usage invocation. | Dedicated lease-supervised Machine runner and signed runtime artifact role, no host bundle/usage or one-shot invocation. Exact component/stage/revoke/continuous renewal, no per-sample start. req-fp7009/req-5r8c2g. |
| R3 high: undefined designated Machine placement | `src/auth_plugins.rs` exact Catalog selection; `PluginPayload::AuthenticationProvider` empty Machine platform/runtime set; `src/serve_args.rs` existing colocated allowlist; `code_context.rs` declaration not local proof. | Data-only embedded_client Service exact Catalog selection independent of Machines; service host explicitly wired to one enrolled Machine plus independent service grant/local fact identity proof (req-fp7012), unavailable if not proven. No fallback/membership inference. Multi-Machine/offline client selection and two-scope placement tests. |
| R4 high: native shell lacks independent Service grant verification | req-n9s002 thin shell/trusted origin; `CowboyPasskeyBridge.mm` actual WebView main-frame/origin check, no independent HTTP credentials or signing key. | Trusted configured HTTPS main-frame carries a host-owned one-use nonce/start and matched real-request grant; native actual view/driver/scope/caps, Controller validates live principal/dataset. Not a native cryptographic attestation, no extra native auth channel. Wrong/stale frame/view/build/nonce/lease and physical actual-App fixtures; unavailable if not enforceable. |
| R5 high: ResourceCapability cannot own Core trace/clock cost | existing sampled `src/runtime_telemetry.rs`, `machine_protocol/frame.rs` heartbeat; resource capability lanes are only resource evidence. | Separate default-off Core trace/clock switches, exact accepted diagnostic cost receipts, no new root or timer and no Provider dependency. Resource-off always zero optional resource sampling; full default-off baseline has zero new timing/probes. Test independent toggles/all-off/combined accepted costs and fake clocks. req-fp7002/3/5. |
| R6 medium: protobuf raw intake cannot carry resource envelope | `components/server-runtime/src/server/observability_api.rs::api_otlp` raw protobuf and no encoding; current frontend admission only, no shipped client_resource_v1. | Mark producer lane/store/reader prospective. Dedicated authenticated bounded JSON resource-batch intake within existing serial idle/flush owner and quotas, one exact live capability envelope, no OTLP label IDs; untouched legacy endpoint. Media/framing, identical/revoked retry and fairness tests. req-fp7011. |
| R7 medium: independent cost trust, combined sets and build coupling | existing `src/plugin_catalog.rs` exact signed release lookup/lease, no independent resource receipt index. | Bound immutable acceptance records with separate owner-approved verification key in same Catalog; exact independent combined-set lookup, no cyclic references or re-sign unchanged package. Preserve the owner's stricter actual full-client-build acceptance, using independent new exact build binding to a compatible descriptor rather than automatic module-only inheritance; no Core release for data-only selection alone. Test publisher/self-assertion refusal, receipt and trust changes, independent release ordering/new build without receipt, explicit compatible exact new build and combined caps. req-fp7010/req-5r8c2d. |
| R8 medium: mixed mandatory DTOs and ambiguous peak fallback | `observability_api.rs::api_metrics`, `server-auth/types.rs::AdminOverview`, `web/src/useServiceMetricsController.ts` required numeric RSS; `src/memory_observability.rs::own_cgroup_memory` current fallback; existing runtime overview nullable bytes but no source marker. | memory_schema=2 compatible opt-in, current evidence nullable with explicit peak source, preserve mandatory operational fields. Migrate/accept supported legacy consumer floor before retiring v1 probes/default; block final parity claim if strict consumers remain. Mixed modern/legacy/disabled and fallback tests. req-v10011. |
| R9 medium: active/draining non-Agent generation retention | `src/machine_convergence/plugin_plan.rs` session lease check; `components/server-plugins/src/server/plugin_uninstall.rs`; `components/machine/src/machine_plugins.rs::retire_generations` active/rollback and runtime pins. | Machine-local resource generation pin under lifecycle lock before launch through actual settlement/restart, separate negotiated lease inventory, skip planner and authoritative revoke/settle before active pointer/tombstone changes, unresolved fence. Catalog data-only selection pin; never substitute Agent lease count. Race/unknown stop/rollback/retention tests. req-5r8c2e. |

Client owner reported completed companion review `call-h1bned03`
(5 high, 2 medium); closed coarse capability rows fit <=33 client
selectors, exact single-grant envelope, shared serial intake and primary
measurement coverage, full loaded build acceptance, trusted native nonce
carrier, real request/response renewal and OS-report continuity are
incorporated in this seam. No actual client collector or review of a later
client snapshot is claimed. Server companion review's fact-session,
closed historical archive, profile deferment and standalone crate fixes
are retained. The Core re-review changes include Service Catalog selection
instead of the earlier client Machine placement, signed collector role/
runner/pins, explicit host wiring, versioned intake/decoder projections,
independent acceptance metadata and Core timing gate. Sent concrete
alignment with notify to `sess-q25qeb5x` and `sess-9w3615m6` (operations
`perf-optional-client-provider-review-alignment-20261211-v1` and
`perf-optional-server-provider-review-alignment-20261211-v1`). Both watched
turns completed. Client owner confirmed all four shared corrections and
no concrete interface conflict (`sess-q25qeb5x`, durable reply 17420,
working commit `8f3ed6711f47f21571157ac4392074f52e724bf0`); server owner
confirmed the dedicated native artifact/runner, host placement, cost
receipts, negotiated inventory and lifecycle boundary (`sess-9w3615m6`,
durable reply 7872, working commit
`1507ffca2df7db44aa6a3c450491f7347a9a3489`). Independently verified the
tracked blobs, including client req-cm6m04/07/09 and server req-sre001/007.
Both await the final Core checkpoint to present their own replacement exact
digests; previous approval requests remain withdrawn, no code/activation.
This proposal does not approve or edit their packages. Clio generic request
remains unchanged.

## Verification

Before coding: the superseding owner requirement, shared-interface
agreement and one requested Neon High design re-review are recorded above;
all concrete findings have a specified design disposition. Present the
**new** exact `vasco spec status` digest for owner approval. Prior completed
review fixes retained; superseded doc/digest not approval. Companion
contracts require their own final exact approvals, and all source/host/
cost and release prerequisites before affected field activation.
No design findings are claimed verified as implemented.
Commit that approval checkpoint before implementing. For each subsequent
slice add executable anchors for the planned fixtures, show fail-before /
pass-after, run the complete gate on exact integrated commit and verify
narrow release receipts as above. Close via Vasco only after requirements
and test/device evidence are satisfied (or explicitly scoped unavailable
evidence under this contract); no silent deferral of required capability.

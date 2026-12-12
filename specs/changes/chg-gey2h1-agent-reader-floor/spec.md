# Reader floor for Agents, Backends and Account custody

## Goal

Implement Migration step 1 of chg-dn35k8 at cef10bdc0 with the owner’s
Decision 0 amendment at 8d9ed0a5b. Controller,
Web, Machine host and worker must understand future records before a writer
can depend on them. Preserve existing serialization and UI, and preserve legacy execution and
admission only within the Anthropic identity pin below. R1 owns the caller restriction. Reader validation and
rejection of unenforceable future bindings are required even on rollback.

Only empty additive schema, nullable columns and decoder capability versions ship. No data
backfill, defaults retirement, new package publication, Browser records or
links, gate storage, Agent generation, target resolution, shadow traffic,
credential reseal, path move, new UI or MCP actions. No production writer
populates new columns, tables, manifests, sidecars or wire fields, including
on copy-forward, retry, startup or recovery. Administrative store copy must
preserve existing rows. Tests inject future fixtures independently of writers.

## Decision 0 — Anthropic subscription identity pin

The host alone selects the Machine for an Anthropic subscription (today
OVH). Apply this rule before every use, including legacy projection,
recovery and rollback. No reader, signed package, session preference,
owner flag or prior success may supply a missing pin. OVH is the fixture,
never a compiled default. Browser placement and destination policy remain
with chg-b11y68. R2 cannot use a browser holding subscription cookies to
bypass the same Machine restriction.

Here W denotes `components/wire/src`.

**Resolve before admitting.** Only a verified predecessor shape with
both fields absent and an unambiguous legacy `claude-code` subscription
may synthesize `backend_id=claude-code.anthropic` and
`custody=machine_native` (W/provider_account.rs:382,399,437). Match the
original scope, package, Account and method evidence. Preserve legacy
serialized bytes. A new or mixed record missing either field, an unknown
or null custody, contradictory metadata, a stripped extension or an
unresolved legacy identity is refused. Never infer `portable` from absence,
a default-account exception, absent native home or a sibling Backend.
A subscription explicitly labeled portable is refused even on the pinned
Machine. Only a separately verified API-key method and matching frozen
Account can establish portable custody under Decision 3. A legacy default
or retired card cannot reactivate or reclassify a subscription.

**Require positive placement evidence.** Normalize the host flag
`--provider-runtime-machine claude-code=ovh` to the Anthropic Backend
before lookup in `RuntimeRestrictions`. Match the runtime, Backend and
applicable credential kind, preserving the legacy pin across both names.
Require a single unambiguous host designation and exact authenticated
Machine match. Refuse absent, conflicting or unusable restrictions.
Use `pinned` semantics as in `allows_vendor_request`
(`src/project_placement.rs:43–89`). Do not pass a dotted Backend id
through the old Provider allowlist check, which otherwise falls through
to permissive `allows`. Recheck before sign-in, refresh, worker start or
resume, each model request, usage collection, quota reset and every
credential-bearing browser operation reached by these readers. A selected
Machine going offline, a stale binding or the pin disappearing stops
admission. Never retry elsewhere or through Controller-local bootstrap.

**Phase test matrix.** Seed a verified named Claude subscription, run
each reader with a legacy pair omitted, a matching explicit pair, then
each invalid combination above. Repeat with OVH pinned, a different
Machine selected, no pin, and a conflicting Backend restriction. Use
fixture transports and count dispatches, credential reads and writes.

| Reader or transition | Required evidence |
| --- | --- |
| `StartSession` | Legacy and explicit bindings select only the Anthropic native profile on OVH. Reject off-pin launches and model requests, including reopen, automation retry, managed and delegated launches. No fallback when the home is missing. |
| `NamedAccountAuthRequest` | Resolve the same native scope and retain its native generation floor. Never select a portable donor, export a secret, refresh elsewhere or delete native evidence on ambiguity. |
| `SealedProviderAuth` | Verify original proof before interpretation. The legacy subscription maps to native custody. Reject portable apply, wipe and offline persistence even on OVH, with no Service-key pin, pending roll, replica, vault or CAS mutation. |
| `PortableUsageRequest` | Normalize legacy `plugin_id=claude-code` to the native pair and reject portable collection and reset, including on OVH. Positive native usage and reset controls run only on the pinned Machine. |
| Worker journal, launch frame and declaration | A verified old binding without a sidecar resolves to the native pair. Reject missing evidence on an extended launch, cross-Backend replay, off-pin donor, recovery or Hub adoption. Never retry as portable. |
| Placement, copy and rollback | Compare the legacy and Backend keys across database copy, restart and mixed-version reads. Run the previous release against R2-produced legacy state with the unchanged host flag. Require identical native-only behavior, OVH-only vendor contact and zero off-pin effects. |

Keep the predecessor-readable host flag throughout the rollback window.
Exercise missing-pin and conflicting-pin rollback as refusal cases.
`src/project_placement.rs:500–517` shows that the previous generic session
predicate alone permits an unconfigured Provider. If the predecessor
cannot enforce the pin, refuse rollback admission before it can serve
a Claude identity. Never treat successful deserialization as evidence of
safe placement. Retest with a valid pin and require successful native
recovery without rewriting the Account, journal, policy or credentials.

## Ordered implementation commits

Each slice includes its tests. Paths are relative to the repository, with
W = `components/wire/src`, S = `components/store/src`, M =
`components/machine/src/machine_plugins`. Keep the release gated on all seven.
Slices 1–6 land readers and fixture tests only. Keep advertised versions,
package authoring defaults and capability selection unchanged until slice 7.
Do not release a partial series. Run the registry gate on the complete
series once the new component digests and versions are recorded.

### 1. Add storage and copy readers

`migrations/0063_provider_accounts.sql:3` stores one serialized registry per
owner. Put per-Account columns in a companion relation. Add matching new
migrations in `migrations/` and `migrations/sqlite/`. Use these logical
tables in parent-before-child order, with owner-scoped lookups and explicit
schema versions for structured payloads.

| Relation | Required read contract |
| --- | --- |
| `account_metadata` | Owner and Account id key, vendor, kind (subscription or api_key), credential_schema, custody, credential lifecycle, identity version/scope and fingerprint. Join only to an existing owner registry member. A missing row permits only verified legacy interpretation under Decision 0. |
| `agents`, `agent_revisions` | Stable owner/id, name, archive state and current revision reference. Immutable (owner, Agent, revision) entries carry runtime, backend, account, model, effort, override policy, placement, tools, MCP bindings, skills, budgets, concurrency, roles and derived unattended eligibility. |
| `routes` | Owner/id, role/class and ordered Agent references under Decision 21. Read without changing routing eligibility or choosing a candidate. |
| `binding_snapshots` | Immutable owner/id and canonical resolved revision payload including the execution policy, concrete placement and digest. Preserve historical revisions independently of the current Agent pointer. |
| `automation_revision_bindings` | One row per revision with primary key `revision_id REFERENCES automation_revisions(id) ON DELETE CASCADE` and a foreign key to the same owner’s immutable snapshot, with digest version and snapshot digest. Verify owner through revision and automation. |

Add nullable agent_id, agent_revision and backend_id columns to session_agents.
Read them by (session_id, agent_no), preserving all legacy nulls and frame
checks. Do not repurpose agent_no as a product Agent id.
Register all six in S/store/copy.rs:19,156–158 (e4e8b1509), after dependencies, with
column/type mappings including JSON and null handling. Detect broken,
cross-owner and unsupported records on use. Never merge partial data with
a different revision. Leave existing migrations and serialized values intact. The standalone browser
tables already present on e4e8b1509 keep their existing copy behavior.

Tests: migrate populated and empty databases twice through normal startup,
read missing, valid, malformed, wrong-owner and dangling rows, reject
duplicate revisions, compare every column after FK-checked PG to SQLite
copy, and open unchanged legacy values with predecessor decoders.

### 2. Decode signed Backends and method contracts on both hosts and Web

At `components/provider-sdk/src/lib.rs:19–27,50–96,1070–1104,1332,1716–1723`
and `components/provider-ui/src/index.ts:32–39,311`, separate the highest
readable schema from legacy authoring and emission defaults. Use private
reader constants in this slice. Existing signed ranges covering Controller
2 and Machine 4 remain usable through their legacy decoder even when the
maxima are exactly 2 and 4. Machine Provider contract 4 stays fixed
throughout R2, independently of the Machine protocol ceiling. Preserve
signature, dependency, schema and inventory checks. No blanket range widening or rewriting signed bytes.

Gate the new grammar before typed conversion and fingerprinting, following
the SDK feature floors at `components/provider-sdk/src/lib.rs:1602–1670`
and schema checks at :1519,2607. Read package schemas 2–3 and auth 1–2.
Package 2/auth 1 stays closed to all new metadata, even empty arrays or
null fields and even at a newer SDK. Require package 3 **and** auth 2
**and** SDK >=3.10.0 within the supported 3.x authoring interval for Backend
or per-method metadata. Require signed Controller/Machine ranges including
3/4. Reject partial upgrades, unsupported ranges and SDK downgrades in
raw, historical, authoring, UI and installation readers. Historical validation
retains its existing SDK ceiling exception only. Validate the originating
package before UI projection, retaining the SDK and auth version checks on
the projection. Keep runtime binding 2 and old package/auth emission 2/1.

**Per-entry Web compatibility.** At `components/provider-ui/src/index.ts:502–521,
2937–2945`, replace both comparisons and the error detail using
`PROVIDER_PACKAGE_SCHEMA_VERSION` with the specific entry's Provider
package schema. Match the inclusive inventory interval exactly as Rust
does at `components/provider-sdk/src/lib.rs:1396–1404`. Read optional
`ProviderCatalogEntry.provider_package_schema` sourced only from verified
`ProviderPackage.package_schema` (`src/provider_catalog.rs:23–56`).
Neither the outer Plugin's `compatibility_requirements.package_schema`
nor the local decoder maximum identifies the Provider package. Legacy
rows lack the field and imply 2 only for the legacy grammar. Reject missing
schema on Backend metadata, null, malformed or contradictory values.
R2 does not emit this new catalog field. Test future entries as fixtures.
Preserve the separate SDK, runtime, UI, host and signed Machine contract
checks, including :2987–2997. A schema 2 entry must still pass on 2..2
and 2..3, while schema 3 fails on 2..2 and passes on 2..3 when otherwise
compatible. Test both entries in one catalog, including disagreement with
the outer Plugin schema and a signed maximum Machine contract of 4.

Decode a nonempty `backends[]` with unique ids, method lists and availability
per Backend. A Backend carries vendor, methods, projections, sidecars,
model catalog and lineage, presets and usage collector. Test a single
mapping per legacy package in `plugins/` using stable runtime.backend ids.
Cover `claude-code` → `claude-code.anthropic`, `claude-deepseek` → Claude Code
/ DeepSeek, `codex` and `codex-deepseek` → Codex / OpenAI and DeepSeek
respectively, `matrix-pi-{openai,deepseek,gemini}` → Pi / OpenAI, DeepSeek
and Google respectively, and single-Backend Antigravity, Grok and DeepSeek
Harness. No inference from vendor alone.
Reject ambiguous ids, unsafe path components and contradictory declarations.
A disabled sibling cannot disable a usable Backend. Preserve legacy package
identity on existing sessions. Keep the Web projection data-only.

Tests: paired Rust and TypeScript legacy and mixed-custody fixtures,
unknown fields, missing required method properties, duplicate ids,
each version axis independently too low or too high, disabled sibling, hostile path id, host pin in signed
input, retained UI rendering, redaction and byte-identical old projection.

### 3. Read credential generations and versioned identities

Use W/provider_account/portable_contract.rs:15–88, S/provider_service.rs:682,
714,797–808,1163,1224,1368 and W/provider_account.rs:16,52. Resolve a legacy
method and its portable twin through a versioned alias scoped to the verified
package, Backend and schema. Validate the original bundle, fingerprint,
generation and method before interpreting an alias. Compare identity under
its stored version. No second refresh chain, upgrade-on-read or change to
owner controls. A layout digest computed over signed native credential
paths, projection, native executors, identity/logout recipes and relevant
runtime layout must distinguish incompatible homes while allowing a manifest
reorganization. Check the original receipt against its signed-in release
before cross-version layout comparison. Cover the additional fingerprint
gate at `components/server-accounts/src/server/provider_accounts/native_generation.rs:32–38`
and the Machine recheck at M/native_profile.rs:612.

**Native verification order.** Authenticate the retained package, exact
source version/digest, account, Backend and generation first. Require
`auth_contract_fingerprint` equality to that source before any alias or
layout test. For same-format reads keep all legacy fingerprint, method and
whole-auth comparisons. Only for verified cross-format carry compare the
source and target native-layout digests and require a unique compatible
method alias. Validate the target's own signed fingerprint independently.
Never compare an old receipt only to the new package or accept digest
equality in lieu of authenticating the source. Apply this ordering at
M/native_profile.rs:602–612, its retention.rs:332 and logout.rs:135–152,
M/auth_export.rs:324–331, Controller native_generation.rs:32–45 and
portable/promotion.rs:197–205,289 under
`components/server-accounts/src/server/provider_accounts/`. Antigravity
promotion still requires the verified Google method, including when
reading its legacy `google-account` id. Keep the login discovery and
`components/server-runtime/src/server/provider_auth_flow.rs:315` checks aligned.

**Portable verification sites.** Use one versioned reader returning the
verified source tuple (method, schema, fingerprint, projection, generation)
and a separate normalized method. Never substitute normalized bytes into
the proof, AAD, comparisons of the same generation or CAS base.

| Machine reader | Required coverage |
| --- | --- |
| `components/machine/src/machine_plugins.rs:2169–2179,2239–2296,2361–2523,2799–2808` | Prepare/decrypt, runtime projection and equality, materialization, existing replica reads and projection generation checks. Preserve the original metadata identity. |
| Same file :3360–3415,3524–3537,3891,3993–4011,4058–4064 | Refresh baseline and projected bundle reconstruction, materialization metadata, replica transition, schema and method lookup. Keep same-generation replay exact and CAS bound to the original replica. |
| M/account_stop/portable_carry.rs:172–279,322–438,519 | Validate both retained and target contracts, reconciled metadata and actual projected inputs at carry and launch recheck. |
| M/auth_export.rs:21–99,183–236 and M/auth_refresh.rs:191–216,256–295 | Resolve native/portable twins, secret input, candidate method, identity recipe and credential projection by verified schema. Require portable custody for export. |
| M/antigravity_refresh.rs:139–141,339 | Validate each side of the Google schema comparison, retaining its dedicated refresh restrictions. |

Tests: independently corrupt a source fingerprint while keeping layout and
alias valid, substitute a wrong target recipe and replay against a sibling
Backend. Run these for native launch and Google promotion. At each portable
site pair a valid old and unified vector with a bad tuple. Include
old twin and unified vectors, wrong method/schema/fingerprint,
v1 and v2 subject and tenant mismatch, unverifiable owner declaration,
unchanged vault and CAS generation, OVH layout carry, rejection after
recipe or path changes, bad source receipt and unchanged legacy comparison.

### 4. Decode Backend and custody on launch, retention, usage and sealed auth

Add optional inbound `backend_id` and Account `custody` on W/runtime_wire.rs:550
(`StartSession`), `src/generation_retention.rs:163` (`NamedAccountAuthRequest`),
W/machine_protocol/portable_usage.rs:16 (`PortableUsageRequest`, provider
from `plugin_id`) and W/machine_protocol.rs:628 (`SealedProviderAuth`).
Keep absence distinct from invalid/null input. Normalize only after checking
the version and original signature. Decode missing legacy values using
W/provider_account.rs:399,437 subject to Decision 0. The default-account
exception never authorizes portable use of a Claude subscription.
An old peer receives the exact legacy shape. Never silently downcast an
explicit multi-Backend or mixed-custody request. Use inbound-only DTOs or
explicit legacy encoders to prevent forwarding normalized fields.

**Enclosing carriers.** Reserve Machine protocol 76 after portable translation
75 (W/machine_protocol.rs:107, W/machine_protocol/portable_usage.rs:153).
Use optional sibling fields `backend_id` (validated runtime.backend string)
and `custody` (`portable` or `machine_native`) on the following account-scoped
variants. Both absent means legacy on a legacy scope. For explicit scope
require both together, protocol >=76 and an exact match to any nested
request, signed envelope, binding and correlated request id. Reject a pair
below the floor, partial fields, a missing echo on an explicit request and
cross-scope replies before consuming observations. No variant emits either
field in R2. Keep request-id-only continuations bound to the original scope.

| Wire file | Variants |
| --- | --- |
| W/machine_protocol/command.rs:35–135 | `QueryAccountAdmission`, `StopAccountAdmission`, `Execution` for scoped operations, `BeginNativeLogin`, `QueryNativeProfile`, `ExportNativeLogin`, `CollectNativeUsage`, `ConsumeNativeReset`, `CollectPortableUsage`, `ConsumePortableReset`, `RenewPortableCredential`, `TranslatePortableBlocks`, `NativeLogout`, `QueryLoginStop`, `QueryWorkerExit`, `AccountSandboxFence`, `AccountSandboxRemove`, `PurgeNativeConversation` |
| Same file :153–176,258–275,303–313 | `PrepareNativeBinding`, `BeginLogin`, `CancelLogin`, `CancelLoginRequest`, `SubmitLoginCode`, `ApplyProviderAuth`, `FinalizeProviderAuthCandidate`, scoped `AdapterRequest`, `InvokePluginHost` and `ProviderUsageAck` |
| W/machine_protocol.rs:916–1050 | `AccountAdmissionObserved`, scoped `ExecutionResponse`, `ProviderAuthReceipt`, `NativeProfileCompleted`, `NativeProfileObserved`, `NativeLoginExported`, `NativeLogoutObserved`, `LoginStopObserved`, `WorkerExitObserved`, `AccountSandboxFenceObserved`, `AccountSandboxRemoveObserved`, `NativeConversationPurged` |
| Same file :1098–1257 | `NativeBindingPrepared`, `ServiceAuthCandidate`, `ProviderAuthRefreshCandidate`, scoped `CommandResult`, `PluginHostResponse`, `LoginChallenge`, `LoginState`, `AdapterResponse` and single-scope `ProviderUsageBatch`. Never apply one pair across mixed scopes. |

Keep proof schemas 1 and 2 byte-exact (W/machine_protocol.rs:646–681).
Reserve schema 3 requiring both fields, domain-separated, length-framed
and binding all existing fields including account plus Backend and custody.
Match encryption associated data at S/provider_service.rs:1458 and Machine
open. Reject old-schema extensions, stripped fields, conflicting declarations,
unsupported versions and relabeling before apply, wipe or persistence for
an uninstalled package. S/provider_service.rs:1018 keeps emitting 1/2.

**Validate before persistence.** At `components/machine/src/machine_plugins.rs:2044–2180`
the preliminary prepare currently treats failures as a roll, and the
fallible prepare follows replica publication. Replace this for extended
inputs and all legacy Apply/Wipe paths with one mandatory preflight under the account/Backend admission
and publication guard. Verify scope, proof and trusted Service key without
persisting a new pin, check transition and replay, then authenticate and
decode Apply. Require an exact verified method declaring portable custody,
matching schema and projection, and no machine-native method lineage for
that account and Backend across retained generations. Missing home does
not erase lineage. A Wipe has no bundle. Verify its signed scope and
portable target against trusted lineage and never remove native material.
Recheck any evidence collected outside the guard immediately before commit.

An uninstalled Backend requires trusted signed retained contract evidence
for the same checks. Without it refuse extended input before publication.
`NotInstalled` alone proves nothing. Preserve legacy 1/2 signatures and
legacy offline storage for eligible legacy scopes using verified legacy
contract evidence for the same method and lineage checks, with no implicit permission for mixed custody. Never turn a
validation error into `runtime_changed=true`. Only after successful preflight
may a pin, pending roll, numbered replica, current pointer, materialization
or prune be committed. Keep the existing durable roll-before-pointer order.

Tests: golden bytes in both peer directions, explicit new inputs,
old strict decoders, malformed partial values, default and named cases,
mixed-method usage and retention, apply/wipe, each signed field tampered,
downgrade and not-yet-installed storage refusal without side effects.
For each variant exercise 75/76 absence, mismatch and omission on output.
Compare the entire auth tree before and after bad proof, rejected method,
missing contract or native conflict, both installed and absent. Include
a concurrent lineage change, portable Google promotion and valid legacy
offline replay.

### 5. Read worker bindings and isolated namespaces

Follow M/account_stop/worker_exit.rs:40–99. Read a separate versioned
`session-account-worker-bindings/` sidecar outside existing scan directories,
keyed by session, agent number and launch UUID. Match account, provider,
version, release digest and generation against the journal before accepting
Backend and custody. Missing means legacy only for a legacy binding.
Reject stale or malformed evidence for the current launch. Never borrow a
sibling's donor, receipt, generation or home. No sidecar creation.

Read Backend-qualified paths as distinct validated segments under the
existing account root. Keep legacy path lookup exact for its one mapped
Backend. Apply the same namespace to launch and native login, auth, vault,
replicas, admission locks, fences, worker journals, isolated `CODEX_HOME`
and `CLAUDE_CONFIG_DIR`, admission leases (components/machine/src/machine_plugins.rs:353,1772) and session-agent frame checks
(`migrations/0126_session_agents.sql:19`). Machine receives concrete scope
only. `src/project_placement.rs:13,43–91` reads host restrictions by runtime,
Backend and optional kind, preserving `claude-code=ovh` as the Anthropic pin.

**Retained-worker probe.** Accept optional `--backend-id` in
`src/bin/cowboy-acp-worker.rs:17–27`. Keep it visible in `--help`.
At `components/machine/src/machine_broker/worker_launch.rs:247–270,681–715`,
resolve the exact executable from the requested immutable generation.
Before an explicit Backend launch, call `worker_accepts_argument(worker,
"--backend-id")` following the delegation guard, checking the exact flag
token and caching only by immutable worker path. Require that generation
to support the authenticated scope frame too (a distinct
`--check-capability backend-launch-v1` at `src/bin/cowboy-acp-worker.rs:66–84,
100–113`). A missing flag, unknown capability, timeout or probe error
refuses before spawn or auth projection. Never substitute another generation,
drop a required argument or use the package parser probe as evidence of
CLI support. Legacy launches skip both new probes and receive no extra descriptor. The R2 builder
(:298–370) never emits the flag or scope frame. Only fixtures exercise
the explicit path until a later writer release.

**Authenticated custody carrier.** The worker builds its own `StartSession`.
It does not receive the broker's in-memory declaration. Define a closed
`WorkerLaunchScopeV1` with version 1, launch UUID, session id, agent number,
worker generation, provider id, release version and digest, Account id,
auth and effective credential generations, `backend_id` and `custody`.
The broker takes custody from the admitted, authenticated launch after
checking the frozen Account and method. Neither CLI arguments nor the
environment convey or establish custody.

For an explicit launch, extend the broker-owned one-shot startup pipe
(`components/machine/src/machine_broker/systemd_exit.rs:63–87`,
M/account_stop/worker_exit.rs:605–655). On systemd, keep the existing
launch token and append a bounded length-prefixed scope frame on the
same private stdin before closing it. Direct launches require an equivalent
private child stdin pipe from the broker, with a fresh per-spawn UUID.
The broker alone owns the write end. Bind it to the exact child and active
journal reservation. Release only under the existing admission lock after
rechecking fences, scope, generation, native/portable evidence and launch
identity. Require a Machine signature over the domain-separated frame
(`cowboy.worker.launch-scope.v1`) and the launch UUID. Verify against the
public half of the enrolled Machine identity (W/machine_auth.rs:41–94,
`identity_ed25519.pub`). For the future explicit launch path, the trusted
host launcher must supply a separate read-only, per-spawn descriptor
containing that pinned public key and the expected reservation UUID,
independent of the signed stdin frame. Consume it once and close it before
Provider setup. Never accept a verification key or expected UUID from the
scope frame, argv or environment. The worker never loads or creates the
Machine private key. Use test descriptors only in R2.
If the trusted key, authenticated pipe or live reservation cannot be
established, refuse the explicit launch. Do not expose the pipe or signing
key to the Provider. Legacy systemd retains its exact 37-byte token and
legacy direct launch has no new stdin dependency.

At `src/bin/cowboy-acp-worker.rs:114–123,188–193` and
`src/worker/startup_gate.rs:8–20`, consume and verify the frame before
provider preparation. Reject EOF, malformed or extra data, replay, wrong
signature, stale UUID, or mismatch with launch identity, package, Account,
generation or CLI Backend selector. Preserve the verified pair in
`WorkerArgs` (`src/worker.rs:49–54`). In `src/worker/execution_launch.rs:53–90`
use that pair in the worker's own declaration, including its agent number.
Legacy absence leaves both fields omitted and the declaration byte-identical.
No production R2 path creates, signs or forwards an extended declaration.

**Backend selection and pinning.** Thread that verified scope through
`src/worker.rs:564–607` into ordinary, managed, automation and delegation
preparation. At `src/provider/mod.rs:476,504–635` have
`prepare_package_launch` resolve exactly one available Backend from the
verified package before opening a home, preparing auth, selecting arguments
or starting any sidecar. Use the same selection for launch profile, commands,
sidecars, credential directories, projection, environment, runtime capabilities
and presets. Pass that selection to `provider::behavior` (:1015–1022) and
its callers so configuration and permission behavior match the launched
Backend. Reject missing, unavailable, ambiguous or wrong-runtime selections
and package-less explicit launches. Keep the package-level and legacy
behavior fallbacks only for old inputs.

The Hub must match the declared Backend and custody to
the pinned session agent before accepting frames, snapshots, native
projection, reload, adoption or repin (`src/core/hub_provider_pins.rs:335,
400,483,652–703`). Do not relax this for default accounts or let a
missing declaration reconcile a Backend-qualified pin.

**Paths.** Parse `runtime.backend` into two individually validated slugs.
For explicit bindings use
`$HOME/.local/state/matrix/backends/<runtime>/<backend>/<leaf>`
with `codex-home`, `claude-config` or `home` at `src/provider/mod.rs:378–391,
1156–1254`. Retain per-component symlink refusal and private mode. For
legacy launches preserve the current matrix/cowboy preference and
`providers/<plugin_id>/<leaf>` exactly. No fallback, copy or link between
trees. Fixtures must prove old workers cannot mistake a Backend for a
Provider, even if a slug equals a legacy id.

For Machine auth, define `root` as `<state>/provider-auth` for default
and `<state>/provider-auth/accounts/<account_id>` for named scopes
(`components/machine/src/machine_plugins.rs:455,524–532`). Explicit auth
uses `<root>/backends/<runtime>/<backend>/` for native profiles, candidates,
replicas, pending rolls and runtime generations. Keep
`<root>/providers/<provider_id>/` untouched. A legacy mapping for comparison
does not migrate the physical scope. Use one validated dual-tree iterator
for auth root/watch and CAS scans (:3187–3193,3252–3294), M/auth_watch.rs:63,
auth_candidate.rs:196, native_profile.rs:105, native_profile/retention.rs:463,
retirement/auth.rs:103, operations/maintenance.rs:141 and uninstall.rs:210.
Include accounts with only a Backend tree. Never follow symlinks, merge
refresh lineages, create a missing directory on read or dispatch twice
on duplicate evidence. Fail closed for an ambiguous scope.

**Custody migration inventory.** Limit `native_only` to legacy normalization
(W/provider_account.rs:399,437). For explicit bindings require Backend and
frozen Account custody plus the verified method at every current decision.

| Call sites | Boundary |
| --- | --- |
| `components/machine/src/machine_broker.rs:1877`, `components/machine/src/machine_plugins.rs:1936`, M/native_profile.rs:693, native_profile/retention.rs:235 | Broker launch, Service-key pinning, native lookup and retention floor |
| M/account_stop/portable_carry.rs:449, worker_exit.rs:519,541 | Portable carry and worker donor eligibility |
| `src/remote_runtime/native_donor.rs:83,197,245`, hibernation.rs:106 | Donor, recovery and hibernation |
| `src/provider_catalog.rs:394,406,418`, S/store/provider_accounts/logins.rs:432, logins/native_admission.rs:103 | Catalog, vault cohort, login generation and admission |
| `components/server-accounts/src/server/provider_accounts/` login.rs:72, login/options.rs:67, revocation/native.rs:213, browser/network.rs:211 | Method selection, revocation and preservation of existing network restrictions |

Cover indirect `portable_credentials_allowed` consumers at
`components/machine/src/machine_plugins.rs:2003,3341`, M/service_trust.rs:19–21,
auth_candidate.rs:74,135, auth_export.rs:19,30,157,198,247,
account_stop/portable_carry.rs:339,453,531, native_usage/portable.rs:968
and `components/machine/src/machine_cli/command_provider_auth.rs:714`.
Include vault roll, login/secret export, usage and CAS refresh. A shared schema cannot change
custody. Preserve named-only and default-account exceptions only within
Decision 0.

Tests: fixture workers supporting neither probe, just the flag and both
capabilities, misleading flag prefixes, timeout and generation changes.
Check both spawn modes, token-only legacy input, missing/truncated, forged
and replayed frames, conflicting CLI and environment hints, and correct
declaration round-trip with a mixed-custody package. Give two Backends
different sidecars, auth projection and permission behavior. Assert the
chosen settings agree in all four launch modes and that refusal starts no
sidecar. Cover absent, invalid and explicit CLI flags, identical legacy argv,
launch declaration and Hub rejection on Backend/custody mismatch, symlink
boundaries, both scanner roots, Backend-only accounts, duplicate lineage,
old scanner over a seeded sidecar directory, reboot and stale launch,
wrong agent/account/digest, two Backends sharing a runtime, missing native
home, legacy pin and missing required pin, no cross-Backend frames, paths,
fences or donor evidence. Exercise every custody consumer in req-rf4wr3.

### 6. Enforce automation bindings on every revision read that grants execution

**Binding format and enforceable subset.** Define a closed JSON object
`AutomationBindingV1`. Every field below is required, including nullable
fields. Reject duplicate or unknown keys, wrong types, unknown versions,
noncanonical ids and unresolved references. Use only immutable owner-scoped
rows. A Run references its original revision through `automation_runs.revision_id`
(S/store/automations/types.rs:331–375). Never consult a live Agent or Route.

| Fields | Reader contract and exact R2 acceptance |
| --- | --- |
| `schema`, `owner_user_id`, `automation_id`, `revision_id`, `agent_id`, `agent_revision` | Integer 1, four nonempty strings and positive integer revision, respectively. Match the enclosing owner, automation, revision and immutable Agent revision. Require unattended eligibility. |
| `runtime`, `backend_id`, `account_id`, `placement` | Concrete strings and the full W/automations.rs:83 `ResolvedPlacementV1` object with all ten keys including nullable pins. Require the one legacy mapping of the resolved Provider, the same explicit named Account, Machine ids and fingerprints, workspace id/path and both pins. No late default-account resolution. |
| `model`, `effort`, `preset` | String or null for each. R2 accepts only three explicit nulls, meaning no selector beyond the legacy launch. Reject a concrete selector even if a mutable preset currently appears equivalent. |
| `tools`, `mcp_bindings`, `skills`, `constraints` | Ordered arrays of unique strings and a closed object. R2 accepts only three empty arrays and an empty object, meaning no extra binding requirements. Never interpret an explicit deny-all policy as absence. Require absent preset, empty skills, no extra read scopes and `allow_calls=false` in the matching legacy AgentSpec. |
| `execution_profile`, `read_confinement`, `session_mode` | Exact enum strings from W/automations/spec.rs:142–245, matching canonical config and supported by the existing signed unattended launch. All legacy quota, timeout, placement, admission and policy checks remain mandatory. |

This is the intersection with the current launch path at
`components/server-runtime/src/server/automations/engine/launch.rs:352,527–633,768–870`.
A full future snapshot with any unrepresented requirement is readable for
diagnostics but cannot grant execution. No loss of constraints through
defaults, ignored fields, unknown arrays or a mismatch with the Agent
revision. For legacy definitions without side rows retain all existing
behavior within Decision 0. Revalidate the live host pin on every grant
and retry, including for legacy revisions. Do not stage edits or write snapshots.

**Digest framing.** Recompute the existing bundle and tree digests from
the captured inputs using W/automations/capture.rs:75. Rebuild placement
from the locked revision. Let `L` be the full ASCII `sha256:<lowerhex>`
returned by W/automations.rs:99, including its prefix. Let `J` be UTF-8
RFC 8785 canonical JSON for the complete snapshot (safe integers only).
Use `F(x) = u64be(byte_length(x)) || x` and `||` for byte concatenation.
Domain strings below are ASCII, with `\0` denoting one zero byte.

- `B = SHA256("cowboy.automation.binding.v1\0" || F(J))` (32 raw bytes).
  Store `sha256:` followed by lowercase hex of B as the snapshot digest.
- `D = SHA256("cowboy.automation.rev.v2\0" || F(L) || F(B))`.
  Store `v2:sha256:` followed by lowercase hex of D as `definition_digest`
  with side-row digest version 2. Compare the entire value in approval
  challenges, expected revision checks and execution validation.

Keep the current staging writer at api.rs:343. Accept legacy digests only
with no side row. Require exactly one matching revision side row and
snapshot for v2. Missing, substituted or extra rows, unknown framing,
incorrect digests and malformed evidence fail closed. Deleting a revision
cascades to its side row in both stores. Never delete independent snapshot
history as a consequence of removing that reference.

**Verification sites.** Share a typed verifier inside the existing write
transaction under the same revision/automation locks (SQLite immediate
transaction). Recheck at each grant even after an earlier successful read.
For a Run load its own immutable revision and compare owner, account and
placement before any capacity claim, state promotion or external dispatch.

| S/store/automations/ path | Mandatory grant checks |
| --- | --- |
| queries.rs:387,743,805,922,1011 | Distinguish read-only diagnostics from executable revision loads. Verify challenge creation and consumption, approval and ResumeCircuit against the selected revision before mutation. Keep reject, pause, archive and stop available. |
| runs/admission.rs:382,488,619,745,872 | Scheduled slot claim, manual run, deferred re-admission, shared locked admission and admitted dispatch claim. Check before overlap cancellation, capacity accounting, Run insert or slot consumption. |
| runs/settlement.rs:26,174,363,619 | Guard execution-granting state transitions, launch binding and queued follow-up promotion. Refuse an invalid follow-up independently so terminal settlement and capacity release still commit. |
| runs.rs:240,272,291 and queries.rs:1340,1367,1386 | Verify each admitted, deferred, due and recovered item independently. Neutral schedule advancement cannot circumvent refusal. Leave stop and cleanup paths available. |

Recheck in `components/server-runtime/src/server/automations/`
api/approval.rs:76,258,403,442 for intent, challenge, revision selection
and consumption, api.rs:516,868
before manual admission or deriving a continuation, engine.rs:418,906,1012,
1071,1102 at recovery, scheduling, retry, dispatch and spec load, and
engine/launch.rs:59,352,645,768,909 before preflight, handoff, binding and
launch. A typed binding refusal is local to one revision. Surface the
reason, preserve approval, pause, circuit latch and scheduled slot, then
continue scanning. Page by stable due order plus id past rejected rows,
including a full batch of 32, with bounded retry delay for invalid rows
in wake selection. Never spin on the earliest invalid row, abort the
whole tick or hide infrastructure errors as a binding refusal.

Tests: fixed independent digest vectors for nulls, Unicode, byte lengths,
key permutation and a mutation of each field. Exercise FK cascade, a
binding changed between challenge and consumption and between every
grant above on PG and SQLite, invalid queued follow-up with successful
parent settlement, 33 refused due items before a valid one, mixed deferred,
dispatch and recovery batches and bounded next wake. Cover legacy approvals and runs, valid enforceable fixture, removed or
unexpected side row, wrong owner/revision, unknown version, tampered snapshot
and each changed execution parameter invalidating a challenge. Exercise
unsupported constraints, changed live Agent, retries and recovery, asserting
no fallback launch, additional capacity claim or circuit-latch reset.

### 7. Advance decoder capabilities and the in-repository release together

Only after all reader tests pass, advance `PROVIDER_SDK_VERSION` from
3.9.0 to 3.10.0 via the Rust crate version and TypeScript mirror. Set
reader maxima package 3, auth 2 and Controller 3 together. Preserve
`MACHINE_CONTRACT_VERSION`, `PROVIDER_MACHINE_CONTRACT_VERSION` and
`ProviderContractInventory.machine_contract` at **4 in every R2 slice**
for every peer. Preserve the legacy validator and writer defaults. The
Machine protocol 76 reader ceiling in slice 4 is a separate version axis.

**One signed inventory.** W/machine_protocol/frame.rs:8–24 and
`components/machine/src/machine_cli.rs:1310–1375` send Challenge, signed
Hello, then Welcome. The challenge identifies no Controller capability.
W/machine_protocol/challenge_proof.rs:65–85 binds the inventory values.
Construct one peer-independent inventory before computing that proof.
No post-Welcome substitution, negotiation branch or reconnect upgrade.
Keep the closed SDK inventory shape (:1265–1342) and proof framing unchanged.
In slice 7 advertise SDK 3.10.0 and widen only the existing package range
from 2..2 to 2..3, with runtime binding 2..2. Package 3 implies the auth 2
reader under slice 2. Do not add an auth range to the signed inventory.
Pass the same values through `MachineSummary.provider_contracts`. Old
Controllers and Web clients can continue checking schema 2 and contract 4.
No R2 component requires the wider interval or any new capability to
serve legacy traffic. Never infer a new writer or permission to transfer
a future package from the presence of the reader.

Append one immutable release after the then-active `components/registry.json`
entry (3.243.0 at e4e8b1509), update `active_release`, source digests,
component versions and dependency closure. Bump `cowboy.provider-sdk` and
`cowboy.provider-ui` (UI package version is independently 3.12.0 today),
their dependents `cowboy.plugin-sdk` and `cowboy.provider-authoring`, and
every further affected component. Recompute the Plugin closure with
`tools/check-plugin-components.ts --print-closure`. Update affected Plugin
versions, component_release pins, component links and source digests,
manifests and lockfiles together. Preserve unrelated pins and prior releases.
No publishing, signing for distribution, installation or activation.

Tests: verify the same signed Hello with old and new Controller readers,
including after reconnect. Feed its MachineSummary to pre-R2 Web and
confirm shipped Providers with max_machine_contract 4 remain compatible.
Assert 4 on every inventory path and check per-entry Rust/Web parity,
refusal of a new package by an old inventory,
unknown-key rejection and no new payloads after the bump. Run pinned
`just plugin-check` (including closure, registry and worker input checks)
and `just check-compact` on the final tree.

### Closed decoder inventory and rollback

Keep `deny_unknown_fields` on every strict decoder. The following inventory
bounds the types touched. New schemas get separate closed readers. Legacy
serializers never gain extension keys, including explicit nulls.

| Strict types and location | Strategy |
| --- | --- |
| Slice 5 `WorkerLaunchScopeV1` | New closed input on the explicit private launch pipe only. No extension to the old token, argv or worker journal for legacy launches. |
| W/session_agent_advance.rs:13–73 `AgentRef`, `ExitProof`, `AdvanceReceipt`, `Journal` | Keep protocol-73 receipts unchanged. Match both endpoints against independently pinned session-agent scope, never a shared inferred Backend. |
| W/execution_environment.rs `BindingV1`, `ManagedBindingV1`, `RuntimeLocation`, `ManagedChildV1`, `PreparationV1`, `RecoveryV1`, `EnvironmentLocation`, `WorkspaceLocation`, execution_environment/automation_run.rs `AutomationRunV1`, colocated.rs `ColocatedPendingV1`, `ColocatedBindingV1` | Preserve serialized execution bindings, including queued and restored launches. Compare against external snapshot and placement. |
| `src/legacy_provider_release.rs` `LegacyProviderRelease`, SDK delegation_profiles.rs `CodexDelegationConfig`, W/worker_task.rs `TerminalTarget`, `components/machine/src/account_admission/policy.rs` `PolicyFile` | Keep release, delegation, worker target and host policy decoders unchanged. Namespace admission in the resolved key. |
| S/provider_service/ deliveries.rs `Delivery`, `LegacyDelivery`, legacy_moves.rs `LegacyMove`, root_retirement.rs `AdmittedRetirement`, M/auth_candidate/stops.rs `Receipt` | Match verified scope externally. No rewriting delivery, stop or migration evidence. |
| S/store/provider_accounts/ logins/native_logout.rs `Completion`, revocation/{stops,remote_wipes,account_removals,login_stops,browser_revocations}.rs (each `Evidence`) | Keep historical cleanup evidence intact and match the verified lineage. |
| S/managed_calls/ round.rs `RoundMarker`, cli.rs `Wiring`, `components/server-runtime/src/server/` managed_calls.rs `Page`, `Dismissal`, `ApprovalDecision`, agent_tools/effort_store.rs `PredecessorTools`, `PredecessorCalls`, `PredecessorSession`, `PredecessorSessionCalls` | Keep legacy call and policy readers closed. No migration of stored target restrictions. |
| `components/server-runtime/src/server/automations/` api.rs `StageRequest`, `OperationRequest`, api/approval.rs `IntentRequest`, `ChallengeRequest`, `ConsumeChallengeRequest` | Preserve client inputs. Validate the versioned digest and server-owned side table without accepting a snapshot from a caller. |
| W/mcp_binding.rs `Binding`, `ProcessProfile`, `AppGrant`, `AppCapabilities`, `TransportRequest`, `RelayRequest`, `RelayAction`, `NativeDescriptor`, `NativeBridgeCapabilities`, `NativeLaunchPlan`, `NativeLaunchBinding` | Do not extend saved bindings or plans. Refuse additional MCP constraints at the automation boundary. |
| W/execution_protocol.rs `RuntimeRequest`, `RuntimeReply`, `LaunchContract`, `ManagedExecution`, `Executor`, `Scope`, `Request`, `Command`, `Invocation`, `Response`, `Outcome`, `Event` | Scope stays external to closed runtime messages. |
| SDK lib.rs:42,1265 `ProviderPackage`, `ProviderContractInventory` | Dispatch on the signed package schema. Keep one closed inventory shape and wire contract 4 for all peers. Only the existing package interval widens. |
| SDK lib.rs and native_identity.rs:14,28 `StandardProviderSource`, `RuntimeContract`, `RuntimeBinding`, `RuntimeSidecar`, `RuntimeSidecarTransport`, `AgentRuntimeBinding`, `AuthExecutor`, `AuthComponent`, `AuthPreflight`, `CredentialFile`, `NativeLogoutRecipe`, `NativeIdentityRecipe` | Reuse the closed historical payloads. Separate versioned method and Backend DTOs own new metadata. |
| `src/generation_retention.rs:17,44,122,154,188` `Request`, `UninstalledRequest`, `AuthRequest`, `NativeAuthRetention`, `NamedAccountAuthOutcome` | Only the named request has an extended reader. Keep legacy retention commands, nested variants and responses byte-compatible. |
| W/provider_account.rs:180,197,210,264,292,333 `WorkerExitObservation`, `LoginStopObservation`, `NativeLogoutObservation`, `AccountFenceObservation`, `AccountRemoveObservation`, `NativeConversationPurgeObservation` | Correlate via outer MachineEvent fields only. |
| W/runtime_wire.rs:27,207,219,542,767 `DeliveryTarget`, `UncertainEffect`, `AccountUnitHandle`, `DelegationLaunchSpec`, `SessionExtensions`, `src/project_placement.rs:203,222` `Policy`, `Configuration` | Preserve nested structures. Take scope from the launch or host mapping. |
| M/account_stop.rs `Admission`, account_sandbox.rs `OrderedDisposition`, `RemovalTombstone`, `AccountControlRecord`, session_agents.rs `AgentRecord`, `LaunchOwner`, `SocketIdentity`, `EraFence`, `DirectCustody`, `components/machine/src/machine_plugins.rs:4108` `InstalledRuntimeMetadata`, `InstalledRuntimeCommand` | No inline journal extensions. Bind by separate sidecar or enclosing request and validated root. |
| S/store/provider_accounts.rs `Mutation`, `Change`, logins.rs `Request`, `Receipt`, `NativeCompletion`, transitions.rs `Request`, `Intent`, `BindingCommit`, grants.rs `Phase`, `Receipt`, portable.rs `Target`, `LocalWipe`, `RemoteWipe`, revocation.rs `LocalWipe`, `OperationTarget`, `SessionTarget`, `BrowserTarget`, `Plan` | Leave operation payloads and replay identities untouched. Join companion metadata by owner and immutable account. |
| W/automations/spec.rs `MisfireSpec`, `TriggerSpec`, `WorkspaceSpec`, `TargetSpec`, `QuotaPolicySpec`, `AgentSpec`, `PromptSpec`, `PreflightSpec`, `RetentionSpec`, `OutcomeSpec`, W/automations.rs `PreflightResultV1`, `OutcomeArtifactV1`, `AutomationOutcomeV1` | No binding fields inside signed config, preflight or outcomes. |
| W/machine_protocol/execution.rs `Request`, `Action`, `ManagedRoundPreflight`, `AutomationRunPrepareV1`, `AutomationPreflightOutcomeV1`, `AutomationPreparedV1`, `Response`, `ExecutorInventory`, `Profile`, `Rule` | Keep nested execution types intact. Validate the scoped outer command/event and pinned revision independently. |
| W/managed_calls/ protocol.rs `Action`, `Grant`, `ChildRound`, `ChildPrepared`, `PreparedFile`, `LocalRequest`, history.rs `SessionScope`, `ContextDocument`, lifecycle.rs `CallError`, media.rs `ImageArtifact`, `Delivery`, review.rs `RoutingPaths` | No extension to persisted requests, progress, evidence or results. |
| S/store/provider_accounts.rs:22–54 `Account`, `Registry`, S/provider_service.rs:110 `StoredProviderAuthentication`, W/machine_protocol/portable_bundle.rs:5 `PortableCredentialBundle`, W/provider_account.rs:44,93 `NativeIdentity`, `NativeProfileReceipt` | Companion metadata, versioned interpretation of existing strings and verified source evidence. Keep blobs unchanged. |
| `components/provider-sdk/src/lib.rs:50,70,86,95,1070,1092,1182` `ProviderManifest`, `ProviderUiManifest`, `ProviderUiAuthenticationContract`, `ProviderUiAuthMethod`, `AuthenticationContract`, `AuthMethod`, `CompatibilityClaim` | Dispatch to versioned signed and UI readers. Reuse closed executor and compatibility shapes. Leave old fingerprints and package output intact. |
| `NamedAccountAuthRequest`, `PortableUsageRequest` (slice 4), `PortableSidecar` at W/machine_protocol/portable_usage.rs:40 | Accept extensions only on the two request readers. Keep nested sidecar and retention variants unchanged. `StartSession` and `SealedProviderAuth` are permissive today and still need explicit version checks. |
| W/provider_account.rs:107–135,188,247,282,305 `NativeLoginSpec`, `NativeLogoutRequest`, `LoginStopRequest`, `WorkerExitRequest`, `PreparedBinding`, `AccountFenceRequest`, `AccountRemoveRequest`, `NativeConversationPurgeRequest` | Read scope from versioned enclosing context and validate it against existing keys. No added fields inside old nested requests, observations or receipts. |
| M/native_profile.rs:46 `Profile`, M/native_profile/retention.rs:17 `Retirement`, processes.rs:12 `Reservation`, logout.rs:6 `Record` | Preserve evidence in place. Derive scope from the exact path, signed release and matching receipt. |
| W/machine_protocol/portable_usage.rs:163,178,280,310 `PortableTranslationBlock`, `PortableTranslationRequest`, `PortableResetRequest`, `PortableRenewalRequest`, native_usage.rs:7,24 `NativeResetRequest`, `NativeResetDispatch`, native_promotion.rs:5,15 `Request`, `Bundle` | Keep nested payloads closed. Require applicable scope and host placement in the dispatch context before reading account material. |
| M/account_stop/worker_exit.rs:40,73,87,330 `WorkerExit`, `WorkerBinding`, `WorkerDonorSidecar`, `SystemdWorker`, M/account_stop/portable_carry.rs:24 `ReconciledEnvelopeMetadata` | Separate slice 5 sidecar and verified envelope context only. Old journal and carry scans remain usable. |
| W/automations/spec.rs:42 `AutomationSpecV1`, W/managed_calls.rs:48,103,137,144 `Request`, `Context`, `Conversation`, `OutputFormat`, W/managed_calls/lifecycle.rs:57,97 `Placement`, `Record` | Side tables only. No Agent keys in canonical config, nested specs or managed-call JSON. |
| S/store/preferences/skills.rs:24–185 `Candidate`, `ReviewTiers`, `QuotaConserveTiers`, `ReviewRounds`, `ReviewSkillConfig`, `Executors`, `DelegationSkillConfig` and `components/server-runtime/src/server/agent_tools.rs:143–357,1400` `AgentTools`, `MemoryTools`, `CallsPolicyWire`, `CallTarget`, `SessionTools`, `MemoryOverride`, `CallsOverride`, `ReviewPreferences`, `ReviewOverride`, `AgentUpdate`, `AgentToolsWire` | Keep every policy decoder unchanged. Only separate revision/snapshot data can carry new references. Exercise old round trips and unknown-field rejection. |


## Delta

### MODIFIED req-6m3v9e @ sha256:502e1dcd4440: Agent decoder contract (CR-6)

Current Rust and TypeScript Provider SDK is 3.10.0. Compatibility is same
major and no newer than the validating host for new authoring; retained
historical packages still undergo structural validation.

| Layer | Schema / contract |
| --- | --- |
| Provider package / runtime binding | 2–3 / 2 |
| UI / host presentation | 1–2 / 1–2 |
| Logic / auth | 1 / 1–2 |
| Controller / Machine Provider contract | legacy 2 / 4, Backend reader 3 / 4 |

Fingerprints, closed schemas, assets, runtime bindings, exact dependency
links, platform and authentication contracts are validated independently of
SDK version. Agent compatibility complements the generic Plugin predicate.

The Controller, Machine and Web readers accept versioned Backend manifests
and per-method kind, credential_schema, custody (`portable` or
`machine_native`), host-pin and Service-admission requirements, network
constraints and identity extractor. Signed data never names Machines.
Old packages remain readable through their original contracts. The floor
does not emit new manifest fields or require new packages. Backend metadata
requires SDK 3.10.0 or newer in the compatible major, package 3, auth 2
and support for 3/4. Every signed Hello and projected MachineSummary
retains `machine_contract=4`. Express reader support through the existing
package interval 2..3 and keep 2..2 peers usable. Web checks each signed
Provider entry's package schema against that interval. Only a legacy
entry without a schema defaults to 2. Advance SDK and schema capabilities
in the final registry release with their component and Plugin closure.

- Verified-by: manual:planned R2 slice 7 — test:components/wire/src/machine_protocol.rs::signed_provider_inventory_keeps_contract_four
- Verified-by: manual:planned R2 slice 2 — test:web/src/providerSdk.test.ts::Provider compatibility uses each catalog entry package schema
- Verified-by: manual:planned R2 slice 7 — test:web/src/providerSdk.test.ts::legacy MachineSummary accepts contract four Providers

- Verified-by: manual:planned R2 slice 2 — test:components/provider-sdk/src/lib.rs::backend_manifest_reader_matrix
- Verified-by: manual:planned R2 slice 2 — test:web/src/providerSdk.test.ts::Backend reader preserves legacy projections

Source: `components/provider-sdk/Cargo.toml`,
`components/provider-sdk/src/lib.rs`, `components/provider-ui/src/index.ts`.

- Verified-by: `test:components/provider-sdk/src/lib.rs::provider_sdk_versions_are_compatibility_checked`
- Verified-by: `test:components/provider-sdk/src/lib.rs::machine_contract_inventory_rejects_new_host_schema_before_install`
- Verified-by: `test:web/src/providerSdk.test.ts::Provider SDK rejects incompatible authoring SDK versions before rendering`
- Verified-by: `test:web/src/providerSdk.test.ts::a retained older-SDK generation still renders but never installs`

### ADDED req-rf4st1: Reader schema preserves existing owner data

For `specs/domains/durable-store.md`, additive per-Account metadata,
Agents, immutable revisions, ordered Routes, binding snapshots and automation
revision bindings are readable on PostgreSQL and SQLite with equivalent
keys, owner isolation and lossless store copy. No registry rewrite or
automatic population occurs. Existing closed records remain decodable
by the predecessor.

- Verified-by: test:components/store/src/store/copy.rs::copy_contract_covers_the_complete_migrated_schema
- Verified-by: manual:planned R2 slice 1 — test:components/store/src/store/copy.rs::reader_floor_preserves_binding_rows

### ADDED req-rf4kd4: Account credential readers preserve one identity and lineage

For `specs/domains/accounts/provider-accounts-and-isolation.md`, credential
lifecycle (`unset`, `ready`, `expiring`, `needs_reauth`, `revoking`, `revoked`)
is independent of control severity, revisions, fences and admission.
Read frozen custody by method and credential compatibility by schema.
Preserve legacy method ids, portable schemas, contract fingerprints and
refresh lineage. Treat unversioned identity as `v1:<legacy provider_id>`,
accept `v2:<credential_schema>` only with verified provenance, and never
advance identity on read or infer verification from `owner_declared_v1`.
Require compatible signed native layout for cross-format home carry.

- Verified-by: test:components/store/src/store/provider_accounts.rs::native_identity_fingerprint_is_scoped_and_unambiguous
- Verified-by: test:components/wire/src/provider_account/portable_contract.rs::native_recipes_do_not_change_legacy_credentials_but_remain_signed
- Verified-by: manual:planned R2 slice 3 — test:components/wire/src/provider_account.rs::versioned_identity_and_native_layout_matrix

### ADDED req-rf4wr3: Backend and Account custody survive every reader boundary

For `specs/domains/accounts/provider-accounts-and-isolation.md`, read Backend
and custody on launch, named retention, sealed proof, portable usage and
worker recovery. Only legacy absence defaults to the single mapped Backend
and existing native-only rules. Preserve per-Backend isolation and require
host pins where declared for login, refresh, launch, usage, vendor requests
and resets. Use explicit custody for native lookup and retention, scoped
auth, Service-key pinning, carry evidence, donor admission, vault roll,
portable login, secret export, usage and replica CAS scans. Never fall back
from missing native credentials to portable auth. Require a portable method
for portable apply and refuse conflicts with machine-native lineage for the
same account and Backend. Preserve promotable Antigravity legacy lineage.
Bind Backend and custody into the versioned proof for apply and wipe.
Verify the source fingerprint before native-layout carry or promotion.
Authenticate portable method and lineage before any pending roll or
replica write even without an active package. Keep legacy signatures
and payload formats unchanged. Protocol 76 carries optional paired scope
on enclosing commands and events, unused by R2 writers. Explicit homes
and auth material live in sibling Backend trees outside `providers/`.
An explicit worker launch requires the retained executable's Backend flag
and authenticated launch-frame capability. Verify Account custody from
the broker's signed per-launch frame before preparing any Provider. Use
one verified Backend for package launch, behavior, the worker's own
declaration and Hub pin checks. Legacy workers receive no new arguments
or frames.

An Anthropic subscription always requires the single host-pinned Machine.
Only verified predecessor records omitting both fields resolve legacy
`claude-code` to `claude-code.anthropic` and `machine_native`. Reject
missing or unknown custody otherwise, portable projection and any
conflicting evidence. Preserve `claude-code=ovh` through Backend lookup.
Missing pin denies every identity use, including on rollback.

| Decision 0 test row | Assertion |
| --- | --- |
| Launch and retention | `StartSession` and `NamedAccountAuthRequest` normalize to the native pair. Only the pinned Machine may use the identity. |
| Portable boundaries | `SealedProviderAuth` and `PortableUsageRequest` normalize legacy Claude subscription scope to native and refuse portable operations before effects. |
| Worker and recovery | Old worker bindings keep native scope. Missing or invalid explicit custody fails closed. Copy, restart and predecessor rollback preserve the pin or refuse activation. |

- Verified-by: test:src/project_placement.rs::pinned_vendor_providers_need_an_explicit_pinned_machine
- Verified-by: manual:planned R2 slice 4 — test:components/wire/src/machine_protocol.rs::claude_subscription_legacy_and_explicit_custody_matrix
- Verified-by: manual:planned R2 slice 4 — test:src/generation_retention.rs::claude_retention_never_defaults_to_portable
- Verified-by: manual:planned R2 slice 5 — test:components/machine/src/machine_plugins/account_stop/worker_exit.rs::claude_worker_recovery_requires_native_scope
- Verified-by: manual:planned R2 slice 5 — test:src/project_placement.rs::anthropic_backend_preserves_legacy_pin_and_refuses_absence
- Verified-by: manual:planned R2 slice 7 — test:src/supervisor.rs::claude_reader_floor_rollback_preserves_host_pin

- Verified-by: manual:planned R2 slice 5 — test:components/machine/src/machine_broker/worker_launch.rs::retained_worker_requires_backend_flag_and_scope_reader
- Verified-by: manual:planned R2 slice 5 — test:src/worker/startup_gate.rs::worker_scope_authenticates_custody_and_launch
- Verified-by: manual:planned R2 slice 5 — test:src/provider/mod.rs::package_launch_and_behavior_select_the_same_backend

- Verified-by: test:components/machine/src/machine_plugins/account_stop/worker_exit.rs::agent_one_keeps_the_legacy_slot_formats
- Verified-by: manual:planned R2 slice 3 — test:components/machine/src/machine_plugins.rs::portable_source_tuple_matrix
- Verified-by: manual:planned R2 slice 4 — test:components/machine/src/machine_plugins.rs::scoped_auth_failure_preserves_replica_tree
- Verified-by: manual:planned R2 slice 5 — test:src/core/hub_provider_pins.rs::worker_backend_declaration_matches_pins
- Verified-by: manual:planned R2 slice 5 — test:src/provider/mod.rs::backend_homes_preserve_legacy_paths
- Verified-by: manual:planned R2 slice 4 — test:components/wire/src/machine_protocol.rs::backend_custody_proof_vectors
- Verified-by: manual:planned R2 slice 4 — test:src/generation_retention.rs::legacy_and_explicit_custody_requests
- Verified-by: manual:planned R2 slice 5 — test:components/machine/src/machine_plugins/account_stop/worker_exit.rs::backend_sidecar_recovery_matrix
- Verified-by: manual:planned R2 slice 5 — test:components/machine/src/machine_plugins.rs::mixed_custody_boundary_matrix

### ADDED req-rf4at2: Approval and execution enforce the revision binding

For `specs/domains/execution/automations.md`, bind the concrete Agent id and
revision, runtime, Backend, Account, model, effort, tools, MCP bindings,
skills and effective constraints to the approved automation revision via
a canonical side-table digest included in the versioned `definition_digest`.
Keep `canonical_config_json`, placement, preset and `provider_account_id`
legacy-compatible. Legacy digest with absent side row retains old behavior.
Reject missing, inconsistent, unsupported or unenforceable versioned evidence
before approval or execution. Runs, retries and recovery use that pinned
binding before capacity admission and never resolve a live Route or Agent.
For v2, hash the length-framed RFC 8785 snapshot under
`cowboy.automation.binding.v1`. Bind that raw SHA-256 digest after the
legacy ASCII definition digest under `cowboy.automation.rev.v2` using
NUL-terminated domains and unsigned 64-bit big-endian byte lengths.
Encode the result as `v2:sha256:<lowerhex>`. Only accept a matching
legacy launch with explicit named Account and placement, null model,
effort and preset, empty tools, MCP bindings and skills, no extra
constraints or read scopes and calls disabled. Revision
deletion cascades to its side row. Verify every grant including follow-up
promotion and recovery. A refusal must leave other automations schedulable.

- Verified-by: manual:planned R2 slice 6 — test:components/server-runtime/src/server/automations/engine.rs::refused_bindings_do_not_starve_due_runs

- Verified-by: test:components/store/src/store/automations/tests.rs::sqlite_core_approval_and_replay_contract
- Verified-by: manual:planned R2 slice 6 — test:components/store/src/store/automations/tests.rs::revision_binding_enforcement_matrix
- Verified-by: manual:planned R2 slice 6 — test:components/wire/src/automations.rs::snapshot_digest_covers_execution_parameters

## Verification

For each implementation commit run its listed vectors under the pinned
shell. Run `nix develop -c just check-compact` on the integrated floor.
Compare serialized legacy requests, journals, signed packages, challenge
digests and policy blobs with fixtures from cef10bdc0. Exercise old/new
Controller, Web, Machine host and worker combinations with old traffic,
then seeded new inputs on floor readers. Assert no automatic writes to
new storage, no new wire keys or changed decisions for valid pinned legacy traffic, and
closed rejection of unenforceable data. Verify rollback with predecessor
readers on floor-produced state. Once later writers exist, the minimum
rollback target is this complete floor. Require evidence of all four
deployed readers before any later change enables a writer.

# Reader floor for Agents, Backends and Account custody

## Goal

Implement only Migration step 1 of chg-dn35k8 at cef10bdc0. Controller,
Web, Machine host and worker must understand future records before a writer
can depend on them. Existing data yields identical execution, admission,
serialization and UI. R1 owns the caller restriction. Reader validation and
rejection of unenforceable future bindings are required even on rollback.

Only empty additive schema, nullable columns and decoder capability versions ship. No data
backfill, defaults retirement, new package publication, Browser records or
links, gate storage, Agent generation, target resolution, shadow traffic,
credential reseal, path move, new UI or MCP actions. No production writer
populates new columns, tables, manifests, sidecars or wire fields, including
on copy-forward, retry, startup or recovery. Administrative store copy must
preserve existing rows. Tests inject future fixtures independently of writers.

## Ordered implementation commits

Each slice includes its tests. Paths are relative to the repository, with
W = `components/wire/src`, S = `components/store/src`, M =
`components/machine/src/machine_plugins`. Keep the release gated on all six.

### 1. Add storage and copy readers

`migrations/0063_provider_accounts.sql:3` stores one serialized registry per
owner. Put per-Account columns in a companion relation. Add matching new
migrations in `migrations/` and `migrations/sqlite/`. Use these logical
tables in parent-before-child order, with owner-scoped lookups and explicit
schema versions for structured payloads.

| Relation | Required read contract |
| --- | --- |
| `account_metadata` | Owner and Account id key, vendor, kind (subscription or api_key), credential_schema, custody, credential lifecycle, identity version/scope and fingerprint. Join only to an existing owner registry member. Missing row means legacy interpretation. |
| `agents`, `agent_revisions` | Stable owner/id, name, archive state and current revision reference. Immutable (owner, Agent, revision) entries carry runtime, backend, account, model, effort, override policy, placement, tools, MCP bindings, skills, budgets, concurrency, roles and derived unattended eligibility. |
| `routes` | Owner/id, role/class and ordered Agent references under Decision 21. Read without changing routing eligibility or choosing a candidate. |
| `binding_snapshots` | Immutable owner/id and canonical resolved revision payload including the execution policy, concrete placement and digest. Preserve historical revisions independently of the current Agent pointer. |
| `automation_revision_bindings` | One row per revision referencing `automation_revisions.id` and the same owner's immutable snapshot, with digest version and snapshot digest. Verify owner through revision and automation. |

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
readable contract from legacy authoring and emission defaults. Advance the
SDK and decoder constants together per the delta. Existing signed ranges
covering Controller 2 and Machine 4 must remain usable through their legacy
decoder, including when maxima exclude 3 or 5. A new contract requires
support on each participating host. Preserve signature, dependency, schema
and inventory checks. No blanket range widening or rewriting signed bytes.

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
unsupported versions, disabled sibling, hostile path id, host pin in signed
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

Tests: old twin and unified vectors, wrong method/schema/fingerprint,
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
W/provider_account.rs:399,437 including the default-account exception.
An old peer receives the exact legacy shape. Never silently downcast an
explicit multi-Backend or mixed-custody request. Use inbound-only DTOs or
explicit legacy encoders to prevent forwarding normalized fields.

Keep proof schemas 1 and 2 byte-exact (W/machine_protocol.rs:646–681).
Reserve schema 3 requiring both fields, domain-separated, length-framed
and binding all existing fields including account plus Backend and custody.
Match encryption associated data at S/provider_service.rs:1458 and Machine
open. Reject old-schema extensions, stripped fields, conflicting declarations,
unsupported versions and relabeling before apply, wipe or persistence for
an uninstalled package. S/provider_service.rs:1018 keeps emitting 1/2.

Tests: golden bytes in both peer directions, explicit new inputs,
old strict decoders, malformed partial values, default and named cases,
mixed-method usage and retention, apply/wipe, each signed field tampered,
downgrade and not-yet-installed storage refusal without side effects.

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

Tests: old scanner over a seeded sidecar directory, reboot and stale launch,
wrong agent/account/digest, two Backends sharing a runtime, missing native
home, legacy pin and missing required pin, no cross-Backend frames, paths,
fences or donor evidence. Exercise every custody consumer in req-rf4wr3.

### 6. Enforce automation bindings on every revision read that grants execution

Join through S/store/automations/queries.rs and S/store/automations/runs.rs.
Keep W/automations.rs:99 and `components/server-runtime/src/server/automations/api.rs:343`
as the legacy digest and staging path. For a versioned definition use a
distinct version marker and domain-separated hash of the placement-bound
digest and canonical snapshot digest with unambiguous length framing.
Verify at challenge, approval, scheduling, manual dispatch, capacity admission,
retry and restart. Resolve by pinned revision only. If the current execution
path cannot represent a constraint, refuse before launch. Do not stage edits,
change approval or pause state, or write new Run snapshots in R2.

Tests: legacy approvals and runs, valid enforceable fixture, removed or
unexpected side row, wrong owner/revision, unknown version, tampered snapshot
and each changed execution parameter invalidating a challenge. Exercise
unsupported constraints, changed live Agent, retries and recovery, asserting
no fallback launch, additional capacity claim or circuit-latch reset.

### Closed decoder inventory and rollback

Keep `deny_unknown_fields` on every strict decoder. The following inventory
bounds the types touched. New schemas get separate closed readers. Legacy
serializers never gain extension keys, including explicit nulls.

| Strict types and location | Strategy |
| --- | --- |
| S/store/provider_accounts.rs:22–54 `Account`, `Registry`, S/provider_service.rs:110 `StoredProviderAuthentication`, W/machine_protocol/portable_bundle.rs:5 `PortableCredentialBundle`, W/provider_account.rs:44,93 `NativeIdentity`, `NativeProfileReceipt` | Companion metadata, versioned interpretation of existing strings and verified source evidence. Keep blobs unchanged. |
| `components/provider-sdk/src/lib.rs:50,70,86,95,1070,1092,1182` `ProviderManifest`, `ProviderUiManifest`, `ProviderUiAuthenticationContract`, `ProviderUiAuthMethod`, `AuthenticationContract`, `AuthMethod`, `CompatibilityClaim` | Dispatch to versioned signed and UI readers. Reuse closed executor and compatibility shapes. Leave old fingerprints and package output intact. |
| `NamedAccountAuthRequest`, `PortableUsageRequest` (slice 4), `PortableSidecar` at W/machine_protocol/portable_usage.rs:40 | Accept extensions only on the two request readers. Keep nested sidecar and retention variants unchanged. `StartSession` and `SealedProviderAuth` are permissive today and still need explicit version checks. |
| W/provider_account.rs:107–135,188,247,282,305 `NativeLoginSpec`, `NativeLogoutRequest`, `LoginStopRequest`, `WorkerExitRequest`, `PreparedBinding`, `AccountFenceRequest`, `AccountRemoveRequest`, `NativeConversationPurgeRequest` | Read scope from versioned enclosing context and validate it against existing keys. No added fields inside old nested requests, observations or receipts. |
| M/native_profile.rs:46 `Profile`, M/native_profile/retention.rs:17 `Retirement`, processes.rs:12 `Reservation`, logout.rs:6 `Record` | Preserve evidence in place. Derive scope from the exact path, signed release and matching receipt. |
| W/machine_protocol/portable_usage.rs:163,178,280,310 `PortableTranslationBlock`, `PortableTranslationRequest`, `PortableResetRequest`, `PortableRenewalRequest`, native_usage.rs:7,24 `NativeResetRequest`, `NativeResetDispatch`, native_promotion.rs:5,15 `Request`, `Bundle` | Keep nested payloads closed. Require applicable scope and host placement in the dispatch context before reading account material. |
| M/account_stop/worker_exit.rs:40,73,87,330 `WorkerExit`, `WorkerBinding`, `WorkerDonorSidecar`, `SystemdWorker`, M/account_stop/portable_carry.rs:24 `ReconciledEnvelopeMetadata` | Separate slice 5 sidecar and verified envelope context only. Old journal and carry scans remain usable. |
| W/automations/spec.rs:42 `AutomationSpecV1`, W/managed_calls.rs:48,103,137,144 `Request`, `Context`, `Conversation`, `OutputFormat`, W/managed_calls/lifecycle.rs:57,97 `Placement`, `Record` | Side tables only. No Agent keys in canonical config, nested specs or managed-call JSON. |
| S/store/preferences/skills.rs:24–185 `Candidate`, `ReviewTiers`, `QuotaConserveTiers`, `ReviewRounds`, `ReviewSkillConfig`, `Executors`, `DelegationSkillConfig` and `components/server-runtime/src/server/agent_tools.rs:143–357,1400` `AgentTools`, `MemoryTools`, `CallsPolicyWire`, `CallTarget`, `SessionTools`, `MemoryOverride`, `CallsOverride`, `ReviewPreferences`, `ReviewOverride`, `AgentToolsWire` | Keep every policy decoder unchanged. Only separate revision/snapshot data can carry new references. Exercise old round trips and unknown-field rejection. |


## Delta

### MODIFIED req-6m3v9e @ sha256:502e1dcd4440: Agent decoder contract (CR-6)

Current Rust and TypeScript Provider SDK is 3.10.0. Compatibility is same
major and no newer than the validating host for new authoring; retained
historical packages still undergo structural validation.

| Layer | Schema / contract |
| --- | --- |
| Provider package / runtime binding | 2 / 2 |
| UI / host presentation | 1–2 / 1–2 |
| Logic / auth | 1 / 1 |
| Controller / Machine Provider contract | 3 / 5 |

Fingerprints, closed schemas, assets, runtime bindings, exact dependency
links, platform and authentication contracts are validated independently of
SDK version. Agent compatibility complements the generic Plugin predicate.

The Controller, Machine and Web readers accept versioned Backend manifests
and per-method kind, credential_schema, custody (`portable` or
`machine_native`), host-pin and Service-admission requirements, network
constraints and identity extractor. Signed data never names Machines.
Old packages remain readable through their original contracts. The floor
does not emit new manifest fields or require new packages.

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
Keep legacy signatures and all production output formats unchanged.

- Verified-by: test:components/machine/src/machine_plugins/account_stop/worker_exit.rs::agent_one_keeps_the_legacy_slot_formats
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
new storage, no new wire keys or changed decisions for old traffic, and
closed rejection of unenforceable data. Verify rollback with predecessor
readers on floor-produced state. Once later writers exist, the minimum
rollback target is this complete floor. Require evidence of all four
deployed readers before any later change enables a writer.

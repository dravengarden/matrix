---
description: Read before changing Plugin kinds, component pins, signed releases, Catalog selection or Machine installation.
---

# Plugin releases

### req-5r8c2a: Generic Plugin lifecycle (CR-0, CR-2)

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
descriptor; there is no implicit host enrollment.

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

### req-5r8c2b: Immutable complete release (CR-3)

A Plugin builds independently against its exact component and SDK contracts.
The signed envelope binds ID, kind, version, publisher, component release,
package digest, composite artifact digest, contract fingerprint and complete
platform runtime-artifact set.

- Universal package data and private platform runtime files are distinct;
  exact component commands and digests are resolved from the generation.
- No moving runtime dependency ranges or shared mutable installation. A
  changed dependency or Plugin source requires a new release.
- Catalog validation verifies envelope and publisher trust; Machine staging
  independently validates actual bytes and readiness before activation.

Source: `components/plugin-sdk/src/lib.rs`, `src/plugin_catalog.rs`,
`components/machine/src/machine_plugins.rs`.

- Verified-by: `test:components/provider-sdk/src/lib.rs::release_requires_a_complete_exact_runtime_binding`
- Verified-by: `test:components/machine/src/machine_plugins.rs::failed_runtime_staging_removes_partial_generation`

### req-5r8c2c: Decoder compatibility before transfer (CR-6)

The signed Machine hello exposes separate generic Plugin and Agent Provider
contract inventories. Require both applicable predicates for install/upgrade;
a missing or incompatible inventory fails closed before package transfer.
Web selects the newest ready release accepted by both predicates.

Current decoder contracts, not legacy document snapshots:

| Layer | Supported contract |
| --- | --- |
| Plugin SDK | 1.26.0 |
| Manifest / package | 1 / 1 |
| Release | 1–8 (2: host, 3: workspace, 4: execution Agent, 5: session extension, 6: MCP server, 7: Machine browser, 8: ReviewExtension and WorkspaceExtension review support) |
| Generic host bundle / host spec | 1 / 1 |
| Authentication / Code payload | 1–2 / 1–2 |
| Telemetry payload | 1–2; protocol floors 8 / 9 respectively |
| Agent Provider | Provider contracts (req-6m3v9e) |

Unsupported future releases may be skipped without decoding their payload;
supported malformed releases are rejected. SDK version checks are prefilters,
not substitutes for structural, interface, platform and digest validation.
The Controller repeats applicable predicates immediately before transfer;
unsupported inventory returns a typed update-Machine explanation, not a raw
foreign decoder error. Retained historical exact-release readers keep their
compatible closed schemas. See req-4p2k7c and req-rr1c06.

Source: `components/plugin-sdk/src/lib.rs`, `src/plugin_catalog.rs`,
`components/wire/src/machine_protocol.rs`.

- Verified-by: `test:components/plugin-sdk/src/lib.rs::generic_machine_inventory_rejects_outer_release_and_host_schemas`
- Verified-by: `test:components/server/src/plugin_catalog_tests.rs::reader_ignores_uncommitted_and_future_packages_without_decoding_them`
- Verified-by: `test:web/src/providerSdk.test.ts::generic Plugin capabilities reject a newer outer release before install`

### req-5r8c2d: Catalog publication is not activation (CR-7)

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

Source: `src/plugin_catalog.rs`, `src/plugin_activation.rs`.

- Verified-by: `test:components/server/src/plugin_catalog_tests.rs::failed_refresh_keeps_the_previous_catalog_and_runtime_snapshot`
- Verified-by: `test:components/server/src/plugin_catalog_tests.rs::every_released_storage_kind_requires_an_exact_pin_in_both_source_modes`
- Verified-by: `test:components/server/src/plugin_catalog_tests/leases.rs::release_lease_requires_an_exact_signed_entry_and_owns_immutable_bytes`

### req-5r8c2e: Machine-scoped stage, probe and retain (CR-7)

Install/upgrade is scoped to one Machine and Plugin. Stage side by side,
verify and probe before changing active generation; failures preserve the
previous installation. Retain active, rollback and leased generations.
Existing sessions do not silently adopt different runtime bytes.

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

### req-5r8c2g: Release-bound host invocation (CR-6)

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

Source: `components/plugin-sdk/src/host.rs`,
`components/machine/src/machine_plugins.rs`, `src/plugin_process.rs`.

- Verified-by: `test:components/plugin-sdk/src/host.rs::host_spec_requires_both_sql_dialects`
- Verified-by: `test:components/plugin-sdk/src/host.rs::usage_sidecar_targets_are_explicit_bounded_loopback_paths`
- Verified-by: `test:src/plugin_process.rs::command_output_is_bounded_before_the_child_exits`

### req-5r8c2f: Repository-owned release automation (CR-11)

Use the versioned `/matrix:upgrade` procedure and
[release runbooks](../../docs/upgrades/README.md). Audit exact pins, run
component closure and build/conformance checks, build/sign an immutable
release and verify Catalog publication. Publishing is not authority to
install on a Machine or perform Service login. The built-in skill also
classifies installation, session reload and core maintenance as separate
scenarios with separate authorization and receipts.

Source: `src/cowboy_skills_catalog.rs`,
`src/cowboy_skills_catalog/upgrade/SKILL.md`.

- Verified-by: `check:plugin-check`
- Verified-by: `test:src/cowboy_skills_catalog.rs::static_digests_and_resource_identity_are_exact`

### req-51wfre: One convergence planner owns Plugin drift verdicts

CLI convergence, MCP `diagnostics.upgrade_overview` and Web must agree on
Machine membership and exact-release drift. A single planner selects the
newest ready platform-compatible release, never downgrades, handles
declared-only vs keep/uninstall membership and skips a Plugin with reported
session leases. Machines report zero leases, so this skip protects no running
session; retained generations do
([req-5r8c2e](#req-5r8c2e-machine-scoped-stage-probe-and-retain-cr-7)). Overview
adds live admission/SDK/fence evidence and exhaustively projects the
planner's install/upgrade/remove/skip decisions into typed status;
a same-version different digest is an integrity warning, never an upgrade
or a new effect identity.

Source: `src/machine_convergence/plugin_plan.rs`,
`src/local_operator/converge.rs`, `src/upgrade_overview.rs`.

- Verified-by: `test:src/upgrade_overview.rs::parity_current`
- Verified-by: `test:src/upgrade_overview.rs::parity_missing_desired`
- Verified-by: `test:src/upgrade_overview.rs::parity_extra_undesired`
- Verified-by: `test:src/upgrade_overview.rs::parity_ahead_of_catalog`
- Verified-by: `test:src/upgrade_overview.rs::parity_draining_leases`
- Verified-by: `test:src/upgrade_overview.rs::parity_sdk_incompatible`
- Verified-by: `test:src/upgrade_overview.rs::parity_digest_mismatch_is_not_an_upgrade`

### req-9qmpw8: Upgrades overview is bounded read-only evidence

Trailing sessions come from the Hub's authoritative Provider update offers
(not client version comparison), exclude managed children, and filter by
caller visibility before rows or counts. Operation attention includes
unresolved journals and reconciliation fences even when recent history is
omitted. AuthenticationPending is informational, not a failed install.
Bound history and projections; initiator is only caller-relative
(self/other product/admin/host operator), never a raw actor identity.

The GUI reads these verdicts and exposes scoped copyable upgrade/recovery
handoffs, not mutation controls or fresh operation identities for uncertain
work. Host-only component reconcile/update and bootstrap remain on the
explicitly delegated local Operator surface; sign-in remains independent.

Source: `src/upgrade_overview.rs`, `web/src/upgrades/`,
`src/local_operator.rs`.

- Verified-by: `test:src/upgrade_overview.rs::provider_update_offer_privacy_uses_hub_authority_not_versions`
- Verified-by: `test:src/upgrade_overview.rs::private_evidence_actor_is_only_caller_relative_in_both_projections`
- Verified-by: `test:src/upgrade_overview.rs::full_filters_and_fence_absent_from_inventory`
- Verified-by: `test:web/src/upgrades/upgradesViews.test.ts::all four read-only views expose no mutation controls and include contextual handoffs`
- Verified-by: `test:web/src/upgrades/upgradesModel.test.ts::fresh unresolved evidence wins over cached history and auth pending is terminal informational`

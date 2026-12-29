---
description: Read before changing Provider authoring, native runtime bindings, typed UI, Provider variants or model selection.
---

# Agent Provider contracts

### req-6m3v9a: Provider-agnostic host (CR-1, CR-2)

Core owns shell, scheduling, lifecycle, persistence and typed extension
interfaces. Ordinary UI presents the Provider rather than its ACP adapter,
gateway, agent CLI or model protocol. Developer diagnostics may expose
those internals.

Codex, Claude Code, Antigravity, Grok, Codex DeepSeek and Claude DeepSeek
are independently versioned Agent Provider Plugins. Their manifests select
runtime and presentation; Code intelligence is a separate Plugin kind.

Source: `plugins/*/plugin.json`, `components/provider-sdk/src/lib.rs`,
`components/provider-ui/src/index.ts`.

- Verified-by: `test:web/src/providerSdk.test.ts::Machine Plugin inventory projects only Agent capability entries`
- Verified-by: `test:web/src/providerSdk.test.ts::Machine Provider UI resolves the exact installed package`

### req-6m3v9b: Exact runtime and sidecar binding (CR-3, CR-6)

Every native launch uses generation-local declared component commands.
Arguments and environment bindings are closed typed values; a declared
session sidecar has its own loopback endpoint and readiness contract.
A release must bind every declared platform and private component exactly.

Managed native profiles are signed capabilities, not inferred from a Provider
name or another runtime's features. Discovery and execution remain separate.

For Claude Code, Claude DeepSeek and Pi Anthropic, an empty response stream
ends the turn with a visible failure. The worker writes one `session/prompt`
and waits for a person to decide whether to try again.

Source: `components/provider-sdk/src/lib.rs`, `src/provider/mod.rs`.

- Verified-by: `test:src/acp_session_conformance_tests/claude_safety_tests.rs::empty_stream_is_visible_and_never_resubmitted`
- Verified-by: `test:components/provider-sdk/src/lib.rs::managed_profiles_validate_runtime_links_and_reject_unknown_modes`
- Verified-by: `test:web/src/providerSdk.test.ts::Provider SDK links session sidecars, components, and auth projections`
- Verified-by: `test:web/src/providerSdk.test.ts::Provider SDK rejects runtime bindings that do not export their launch command`

### req-6m3v9c: Typed closed presentation (CR-4)

Providers compose data-only Matrix primitives in approved slots; the host
owns interaction, responsive layout, focus, motion, accessibility and error
isolation. No executable UI or arbitrary markup/style injection.

- Activity indicators, vector gradients and Transcript variants are bounded
  typed records. Host schema 2 requires Transcript presentation schema 1;
  host schema 1 forbids it.
- Service authentication is rendered once, with account vs API-key
  presentation derived from auth methods. Machine cards use the exact
  installed package; a newer Catalog entry is an upgrade target.
- Configuration-option and tool presentation are closed declared records,
  not per-Provider renderer branches.

Source: `components/provider-sdk/src/lib.rs`,
`components/provider-ui/src/index.ts`.

- Verified-by: `test:web/src/providerSdk.test.ts::Provider UI schema 2 accepts bounded gradient and activity IR`
- Verified-by: `test:components/provider-sdk/src/lib.rs::transcript_presentation_schema_and_tokens_fail_closed`
- Verified-by: `test:web/src/providerSdk.test.ts::Provider UI accepts only closed Service authentication presentations`
- Verified-by: `test:web/src/providerSdk.test.ts::Provider SDK validates closed signed tool presentation links`

### req-6m3v9d: Linked behavior and effect ownership (CR-5)

Closed typed state, messages, expressions, reducers and effects are checked
by SDK and host; mismatched types or unknown schema members fail closed.
There is no executable behavior escape hatch.

| Surface | Lifecycle effect |
| --- | --- |
| Setup | Service authentication/logout |
| Empty | Machine installation |
| Settings | Machine upgrade/uninstall |

The host blocks Machine lifecycle capabilities in the ordinary GUI
(including manual/legacy Machines), retaining the approved typed layout
and explanatory, copyable `/matrix:upgrade` handoff, not a mutation
control. Unpublished/Service-declared membership remains independently
fenced. Service authentication is not a Plugin lifecycle effect. An empty
manual Machine without a Provider session may bootstrap the first Provider
only through explicitly authorized Controller-host Operator CLI, with the
same exact-release admission and account boundaries. Documentation links are
lifecycle-neutral. New schema members require a versioned host implementation.

Source: `components/provider-sdk/src/lib.rs`,
`components/provider-ui/src/index.ts`.

- Verified-by: `test:web/src/providerSdk.test.ts::Provider SDK validates and executes linked typed logic`
- Verified-by: `test:web/src/providerSdk.test.ts::Provider SDK rejects assignment type drift before rendering`
- Verified-by: `test:components/provider-sdk/src/lib.rs::lifecycle_effects_cannot_escape_their_typed_ui_surface`
- Verified-by: `test:web/src/providerSdk.test.ts::Provider UI rejects v2 nodes in v1 and unknown future interfaces`
- Verified-by: `test:web/src/upgrades/providerRetirement.test.ts::missing-Catalog cards on manual, managed and legacy Machines have no lifecycle mutation controls`

### req-6m3v9e: Agent decoder contract (CR-6)

Current Rust and TypeScript Provider SDK is 3.11.0. Compatibility is same
major and no newer than the validating host for new authoring; retained
historical packages still undergo structural validation. Component release
3.245.0 shipped SDK 3.10.0 before the Backend grammar was available.
The first reader for Backend and method metadata is therefore 3.11.0.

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
requires SDK 3.11.0 or newer in the compatible major, package 3, auth 2
and support for 3/4. Every signed Hello and projected MachineSummary
retains `machine_contract=4`. Express reader support through the existing
package interval 2..3 and keep 2..2 peers usable. Web checks each signed
Provider entry's package schema against that interval. Only a legacy
entry without a schema defaults to 2. Advance SDK and schema capabilities
in the final registry release with their component and Plugin closure.

- Verified-by: test:components/wire/src/machine_protocol.rs::signed_provider_inventory_keeps_contract_four
- Verified-by: test:web/src/providerSdk.test.ts::Provider compatibility uses each catalog entry package schema
- Verified-by: test:web/src/providerSdk.test.ts::legacy MachineSummary accepts contract four Providers

- Verified-by: test:components/provider-sdk/src/lib.rs::backend_manifest_reader_matrix
- Verified-by: test:web/src/providerSdk.test.ts::Backend reader preserves legacy projections

Source: `components/provider-sdk/Cargo.toml`,
`components/provider-sdk/src/lib.rs`, `components/provider-ui/src/index.ts`.

- Verified-by: `test:components/provider-sdk/src/lib.rs::provider_sdk_versions_are_compatibility_checked`
- Verified-by: `test:components/provider-sdk/src/lib.rs::machine_contract_inventory_rejects_new_host_schema_before_install`
- Verified-by: `test:web/src/providerSdk.test.ts::Provider SDK rejects incompatible authoring SDK versions before rendering`
- Verified-by: `test:web/src/providerSdk.test.ts::a retained older-SDK generation still renders but never installs`

### req-6m3v9f: Variant runtime isolation

Codex DeepSeek and Claude DeepSeek own separate mutable runtime homes;
sharing an adapter executable does not imply sharing configuration or state.

- Codex DeepSeek uses its own `CODEX_HOME`; Claude DeepSeek uses its own
  `CLAUDE_CONFIG_DIR`. Neither reads or links the standard runtime's
  settings, credentials, history, Plugins or skills.
- Provider manifest environment removal and managed routing protect each
  variant's runtime contract from inherited settings. Creation refuses
  unsafe home boundaries.

Source: `src/provider/mod.rs`, `plugins/codex-deepseek/provider.json`,
`plugins/claude-deepseek/provider.json`, their `host.json` descriptors.

- Verified-by: `test:src/provider/mod.rs::deepseek_home_never_reads_or_links_openai_codex_state`
- Verified-by: `test:src/provider/mod.rs::codex_deepseek_home_does_not_read_or_link_standard_plugins_and_skills`
- Verified-by: `test:src/provider/mod.rs::claude_deepseek_config_never_reads_or_links_standard_claude_state`
- Verified-by: `test:src/provider/mod.rs::claude_deepseek_config_does_not_read_or_link_standard_plugins_and_skills`
- Verified-by: `test:src/provider/mod.rs::isolated_homes_reject_symlink_boundaries_for_every_convention`

### req-6m3v9g: Model evidence is not selection authority

The versioned evidence summary is embedded in the Controller and served on
demand as revisioned model help; it does not authorize a model or require a
Machine release. Explicit user choice, preferences and applicable call
admission remain authoritative.

Managed-call routing uses `models/routing.json` schema 1. Match resolved
model family/value and effort rather than preset IDs, which can map to
different models in different signed generations. A missing evidence tier
does not invent a recommendation.

Source: `components/server-runtime/src/server/model_catalog.rs`,
`components/server-runtime/src/server/managed_calls/selection/routing.rs`.

- Verified-by: `test:components/server-runtime/src/server/model_catalog.rs::the_models_topic_is_small_and_self_describing`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/selection.rs::routing_tiers_choose_and_bound_reviewers_within_the_family_lists`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/selection.rs::analysis_routing_picks_cheap_presets_without_widening_reviewers`

### req-pa7k01: Pinned vendor Providers fail closed on every placement path

For every Provider in `PINNED_VENDOR_PROVIDERS`, runtime placement, managed
calls, delegation, readiness, login, credential delivery, usage and resets
require `allows_vendor_request`. A missing restriction refuses all Machines.

- Verified-by: `test:src/project_placement.rs::pinned_vendor_runtime_placement_fails_closed`
- Verified-by: `test:components/server-runtime/src/server/session_placement_tests.rs::matrix_pi_anthropic_runs_only_on_the_pinned_machine`

### req-pa7k03: Pinned split-only Providers never run colocated

A Provider whose runtime declares `execution_required` starts sessions,
managed calls and delegated sessions only with an execution binding to a
Machine other than its runtime Machine. Refuse missing and colocated targets
with `execution_target_required`.

- Verified-by: `test:components/server-runtime/src/server/session_placement_tests.rs::execution_required_provider_refuses_colocated_and_unbound`

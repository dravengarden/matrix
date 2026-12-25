---
description: Read before changing Controller routing, Machine placement, composition proposals or cross-process wire contracts.
---

# Platform topology

### req-4p2k7a: One Service endpoint, separate execution lifetimes

The Controller is one axum HTTP/WebSocket process; the SPA is served by its
static fallback, but its files are separately deployable. Clients do not
connect directly to Provider processes.

- The Controller composes platform, Provider, Machine, Session, Code and
  agent API routes with shared application state; Product authentication
  and secure transport are host middleware.
- A Machine owns local execution, installed Plugin generations and worker
  lifetimes. A session's native process is not a Controller request lifetime.
- Static requests resolve the current Web root. Previously served shell
  generations retain lazy-chunk availability across a Web release; the
  admin document is not the session SPA.

Source: `components/server/src/server.rs`,
`components/server-runtime/src/server/static_web.rs`,
`components/server-runtime/src/server/web_roots.rs`.

- Verified-by: `test:components/server-runtime/src/server/static_asset_tests.rs::successful_shell_reads_retain_lazy_chunks_after_the_next_web_release`
- Verified-by: `test:components/server-runtime/src/server/static_asset_tests.rs::missing_admin_html_is_not_the_session_spa`

### req-4p2k7b: Structural composition is not activation authority

A composition proposal is untrusted, read-only input. The deterministic
checker returns a non-authorizing report, not a verified release or executable
plan.

- Scopes and sites constrain placement and visibility; local ports cannot
  cross sites. Service nodes cannot execute Machine executables.
- A generation resolves to one exact release; distinct generations may
  coexist. Bindings have explicit cardinality and dependency order; cycles
  are rejected even across remote ports.
- Runtime integration independently resolves real verified packages,
  authority and lifecycle state. The checker never reads current credentials,
  Catalog or live state.

Source: `src/composition/mod.rs`, `src/composition/wire.rs`.

- Verified-by: `test:src/composition/tests.rs::generation_maps_to_exact_release_but_old_generation_may_coexist`
- Verified-by: `test:src/composition/tests.rs::one_optional_many_have_explicit_selection_not_last_registration_wins`
- Verified-by: `test:src/composition/tests.rs::dependency_cycle_cannot_hide_behind_remote_ports`

### req-4p2k7c: Wire evolution is capability-gated

Wire contracts are independent of Plugin SDK SemVer and Provider private
protocols. New Machine commands declare a minimum protocol; compatibility
with an older peer does not imply support for all commands.

- Current Machine protocol is **71**, minimum supported protocol is 1.
  Protocol 7 is the historical generic Plugin host execution floor, not
  the current wire revision.
- The local Machine/worker IPC protocol is **12**, minimum 1. Select the
  newest overlapping version; rolling deployments retain overlap until old
  workers drain. This is separate from downstream ACP. Consult
  `components/wire/src/runtime_wire.rs` and command minima in
  `components/wire/src/machine_command_protocol.rs`.
- Rust client inbound/outbound discriminants must match the corresponding
  TypeScript unions; existing optional metadata remains backward compatible.
- Plugin decoder compatibility additionally uses the inventories in
  [Plugin releases](../domains/plugin-releases.md).

- Verified-by: `test:components/wire/src/runtime_wire.rs::protocol_negotiation_requires_overlap_and_selects_newest`
- Verified-by: `test:src/protocol_contract.rs::inbound_tags_match_typescript`
- Verified-by: `test:src/protocol_contract.rs::outbound_tags_match_typescript`
- Verified-by: `test:src/protocol_contract.rs::session_meta_owner_fields_are_optional_on_the_wire`
- Verified-by: `test:components/plugin-sdk/src/review_extension/tests.rs::schema_eight_requires_sdk_1_26_and_refuses_host_or_runtime_code`

### req-b7m4rx: Owner-operated remote browsers

Desktop and Mobile viewers send authenticated input and receive the display through the Controller. A
viewer's location must never select the execution Machine. The browser
process, profile, DNS resolution, redirects and site requests stay on the
designated Machine. This includes pop-ups, verification and sign-in. Viewer
transport is separate from Provider traffic.

Controller and Machine must independently verify host and account
authorization. The Machine must reject a Controller request that lacks
local authorization. Claude and Anthropic sites remain blocked for all
unauthorized browsers and on every non-designated Machine. Placement
alone grants no site permission. The current Guarded policy blocks those
sites and does not satisfy the authorized sign-in requirement.

For authorized Claude access, the Rust core requires an agreed signed policy,
sealed AppArmor and namespace isolation, managed browser restrictions,
and verified kernel-enforced IPv4-only networking through the approved
native egress with no inherited proxy. This applies to own, shared and
standalone browsers regardless of Provider manifest defaults.

Both sides enforce these conditions on launch, reuse, adoption after
restart, attachment, reconnection, each driving command and throughout
active viewing. Missing or incompatible policy requires a policy-specific
refusal. Neither a viewer nor a Plugin can override a denial. On loss of
placement, authorization, connectivity or confinement, terminate viewing
and stop or hibernate noncompliant instances. Never fall back to the
viewer, Controller or another Machine. Keep owner stop, hibernate, reset
and revoke available under their existing authorization and identity checks.

See [account isolation](../domains/accounts/provider-account-admission-and-acceptance.md#req-z3w7sn-owner-operated-browser-transit-is-not-credential-custody)
and [standalone browsers](../domains/standalone-browsers.md#req-sbr4a3-standalone-browsers-run-on-the-unchanged-sealed-machine-runtime).

- Verified-by: manual:Use an isolated test identity and an instrumented HTTPS fixture on Desktop and Mobile. Check input, reload, resume, DNS, pop-ups and redirects. Verify sealed isolation, approved egress, denied IPv6 and zero site requests from viewer or Controller.
- Verified-by: manual:Reject unauthorized hosts, mismatched or missing policies and viewer or Plugin overrides. Revoke authorization during viewing and disconnect the Machine separately. Check command refusal, viewer termination, instance shutdown and owner cleanup. Restart Controller and Machine separately and reject incompatible survivors before reconnecting.
- Verified-by: manual:Record authorized Claude acceptance separately. The owner must reach an interactive sign-in page from both clients with verified confinement and a dedicated authorized test identity. A blank tab, blocked page or successful fixture alone fails acceptance.

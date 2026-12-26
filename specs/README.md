# Matrix Living Specs

This directory is the canonical English source of truth for Matrix specifications
managed by Vasco SDD (`vasco spec`).

## Structure

- `specs/vasco-spec.ts` — repository area map, custom kinds, and bloat limits
- `specs/architecture/` — cross-module system boundaries and runtime invariants
- `specs/domains/` — domain behavior and API contracts
- `specs/ui/` — Desktop and Mobile UX / interaction contracts
- `specs/decisions/` — durable architecture decision records (ADRs)
- `specs/changes/` — active in-flight change packages (deleted on `vasco spec close`;
  immutable history lives in Git via `vasco spec history <chg-id>`)

## Canonical contracts

All 11 production areas require specs. New Matrix changes flow through
`specs/changes/` and Living Specs under `specs/`.
The [documentation index](../docs/INDEX.md) preserves guides, runbooks, release
records, and historical design documents; Living Specs take precedence for
normative requirements. Do not add new dated plan/design files under `docs/`.

## Living Spec index

<!-- vasco:auto-index:start -->

## specs/architecture

- [Core principles: small stable Rust core, strict TypeScript, quality with speed](architecture/core-principles.md) — Read before adding a Rust crate, choosing Rust or TypeScript for new code, laying out an actor, or changing which checks a change must pass.
- [Typed failure signals](architecture/failure-signals.md) — Read before changing failure recording, the signal registry, discard ratchets, client failure transport or the diagnostic triage loop.
- [Component releases and convergence](architecture/platform-releases.md) — Read before changing component release outputs, worker retention, boot admission or host recovery.
- [Platform topology](architecture/platform-topology.md) — Read before changing Controller routing, Machine placement, composition proposals or cross-process wire contracts.
- [Reviewable resources](architecture/reviewable-resources.md) — Read before changing Core reviewable-resource contracts, declarative recognizers, ReviewProjection, universal docs.present resource admission or Plugin review drivers.
- [Session agents](architecture/session-agents.md) — Read before changing session agent rows, agent-scoped runtime frames, native conversation attribution, session agent advance or agent-scoped Machine journals.

## specs/decisions

- [ADR: Independent release boundaries](decisions/adr-4p2k7j-independent-release-boundaries.md) — Read before collapsing Controller, Web, Machine and Plugin deployment lifecycles into a shared upgrade.

## specs/domains

- [Client resource and persistence lifetimes](domains/client-resource-lifetimes.md) — Read before changing outbox observation, local connection lease, store owner disposal or sign-out ordering.
- [Client state synchronization](domains/client-state-sync.md) — Read before changing the product sync dataset, WebSocket sync, replicated client state, the IndexedDB outbox, draft-document CAS or client command idempotency.
- [Controller startup](domains/controller-startup.md) — Read before changing what the Controller reads, checks or logs between its process start and the open listener.
- [Document translation](domains/doc-translation.md) — Read before changing block translation, viewport scheduling, deterministic verification or the Controller translation cache.
- [Durable store and migration policy](domains/durable-store.md) — Read before adding a migration, changing SQLite/PostgreSQL storage, load-time tolerance or a revision-guarded write in the Controller store.
- [Zion memory integration](domains/memory-integration.md) — Read before changing Zion memory delivery, relay routing, project/executor binding, fail-open budgets or how Provider adapters disable native memory.
- [Native clients](domains/native-client.md) — Read before changing the thin native product shell, platform bridges, native release evidence or macOS Machine Manager.
- [Platform configuration](domains/platform-configuration.md) — Read before adding a Service or Device setting, changing config discovery, reload behavior or typed configuration writes.
- [Plugin releases](domains/plugin-releases.md) — Read before changing Plugin kinds, component pins, signed releases, Catalog selection or Machine installation.
- [Plugin uninstall lifecycle](domains/plugin-uninstall-lifecycle.md) — Read before changing Plugin uninstall confirmation, durable intent, compensation or receipt-based resolution.
- [Agent Provider contracts](domains/provider-contracts.md) — Read before changing Provider authoring, native runtime bindings, typed UI, Provider variants or model selection.
- [Session deletion lifecycle](domains/session-deletion-lifecycle.md) — Read before changing Session Trash, restore, retention, permanent deletion, or the Machine deletion journal, incarnation and writer admission.
- [Standalone browsers](domains/standalone-browsers.md) — Read before changing standalone Machine browsers, their Controller routes, browser keys, deletion fence, gate or Desktop entry points.

## specs/domains/accounts

- [Account preferences, controls and Operator delegation](domains/accounts/preferences-and-controls.md) — Read before changing account preference scopes or writes, Provider account controls, rate limits, logout or host Operator delegation.
- [Product authentication and security](domains/accounts/product-auth-and-security.md) — Read before changing product sign-in, sessions, passkeys, OIDC, device credentials, transport security, the Provider credential vault or Machine enrollment.
- [Provider account admission and acceptance](domains/accounts/provider-account-admission-and-acceptance.md) — Read before changing named-account identity, credential admission, browser ownership, revocation or release acceptance.
- [Provider accounts and isolation](domains/accounts/provider-accounts-and-isolation.md) — Read before changing Provider sign-in, named-account credential storage, generation delivery, retention or per-account Machine admission.

## specs/domains/agent-api

- [Matrix MCP contract](domains/agent-api/mcp-contract.md) — Read before changing Matrix MCP discovery, bounded reads, effect admission, receipts or agent-facing identity.
- [Skills, capabilities and bindings](domains/agent-api/skills-and-bindings.md) — Read before changing native-first capability discovery, built-in skills, agent tool policy, MCP bindings or local Operator access.

## specs/domains/code-workspace

- [Code Review and owned buffers](domains/code-workspace/code-and-buffers.md) — Read before changing code reads, Review diffs, language intelligence or native buffer ownership.
- [Workspace placement, preparation and artifacts](domains/code-workspace/workspaces-and-artifacts.md) — Read before changing Machine workspace discovery, project placement, session worktree preparation or artifact browsing.

## specs/domains/execution

- [Scheduled automations](domains/execution/automations.md) — Read before changing scheduled run admission, dispatch, stopping or automation recovery.
- [Project execution environments](domains/execution/execution-environment.md) — Read before changing project toolchains, variables, workload limits or the environment Card.
- [Managed calls and delegation](domains/execution/managed-calls-and-delegation.md) — Read before changing managed call routing, completion notices, background task projection or child session orchestration.
- [Session residency](domains/execution/session-residency.md) — Read before changing startup session index, tail admission, residency, client list projection or eviction.
- [Turns, steering and recovery](domains/execution/turns-steering-and-recovery.md) — Read before changing ACP negotiation, native turn delivery, resume, or split effect settlement.
- [Worker and Machine lifecycle](domains/execution/worker-and-machine-lifecycle.md) — Read before changing Machine worker admission, Provider release binding, execution placement or process containment.

## specs/domains/observability

- [SQLite and prompt-cache evidence](domains/observability/sqlite-and-cache-metrics.md) — Read before changing SQLite lock observation, Clio histogram interpretation, request-cache rollups or turn-cache attribution.
- [Telemetry and diagnostic logs](domains/observability/telemetry-and-logs.md) — Read before changing local diagnostic evidence, OTLP ingress and egress, telemetry binding lifecycle or analytical dashboard projections.
- [Provider usage observations](domains/observability/usage.md) — Read before changing Provider usage observation, collector refresh admission, cached snapshots or usage recovery UI.

## specs/ui

- [Matrix design](ui/design.md) — Read before changing any Matrix surface, color, size, motion, notice or visual baseline.
- [Spec review](ui/spec-review.md) — Review session-scoped spec inspection, immutable snapshots, annotation identity and approval when changing the document reader.

## specs/ui/web

- [Background work and navigation](ui/web/background-work-and-navigation.md) — Read before changing task summaries, reconnect reconciliation, background traffic or new-session navigation.
- [Composer, transcript and mobile spatial presentation](ui/web/composer-transcript-and-mobile.md) — Read before changing editor presentation, transcript scroll ownership, mobile drawers, keyboard geometry or shared sheet primitives.
- [Desktop cockpit and keyboard ownership](ui/web/desktop-cockpit-and-shortcuts.md) — Read before changing Desktop tabs, focus layers, region shortcuts, Vim prompt keys or splitters.
- [Desktop layout and control presentation](ui/web/desktop-layout-and-controls.md) — Read before changing Desktop geometry, design scale, chrome, modal/toolbar presentation or attention.
- [Frontend measurement and acceptance budgets](ui/web/performance-budgets.md) — Read before changing frontend lab workload, capture, production cohorts, budget verdicts or verification policy.
- [Shell continuity and deterministic performance](ui/web/shell-continuity-and-perf.md) — Read before changing boot, update coordination, layout continuity, shared design tokens or frontend performance gates.
- [Structured widgets and retained compatibility](ui/web/widget-rendering.md) — Read before changing widget admission, rendering, retired app receipts or signed MCP view compatibility.

<!-- vasco:auto-index:end -->

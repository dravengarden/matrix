---
type: docs_index
description: Matrix architecture, transport, frontend, deployment, and operations documentation.
---

# Documentation index

## Scope

Start with **[Living Specs](../specs/README.md)**, the canonical normative
contract across all 11 areas: platform, execution, providers, accounts, state,
agent-api, code-workspace, web, native-client, observability, and spec-review.
The `docs/` tree preserves guides, runbooks, release records, and historical
design notes for reference; Living Specs take precedence for requirements.
Compatibility integrations are intentionally listed last because they are not
part of the primary phone/desktop product path.

Machine names in these documents are examples: **workshop** runs the Controller
and executes sessions, **studio** runs Agent runtimes for sessions that execute
elsewhere, **attic** is a second development Machine and **laptop** a Mac.

## Reading order

- [Living Specs](../specs/README.md) — canonical English Vasco requirements and verification evidence

- [`workspace-documents.md`](workspace-documents.md) — Unified Draft/Session navigation, shared directories, content ownership, migration and Undo
- [`editor-plugins.md`](editor-plugins.md) — Installable sandboxed editor plugins (manifest, API, lifecycle, isolation) and Desktop editing parity with Obsidian 1.13.7

- [`architecture/00-overview.md`](architecture/00-overview.md) — Control plane, Machines, workers, storage, and client topology
- [`architecture/extensible-engine-and-ui-system.md`](architecture/extensible-engine-and-ui-system.md) — Target architecture: Matrix microkernel vs bundled/installable extensions, `WorkspaceView` T1/T2 & Prompt binding, Side Session unification, `DocReviewSurface` (Plan/Reply/Lasso), 4-state fullscreen/capture, and shared `web/src/ui/` 24-primitive design system
- [`desktop-cockpit-v4-requirements.md`](desktop-cockpit-v4-requirements.md) — Historical Desktop v4 decision-row pointers to the current Living Specs
- [`configuration.md`](configuration.md) — Unified Service/Device configuration files, `matrix config` CLI, reload classes, rolling-update pre-flight, and how to decide config file vs database vs wiring
- [`antigravity-provider-plan.md`](antigravity-provider-plan.md) — Proposed Antigravity CLI Provider: consumer-subscription account-risk boundary, feasibility spike and phases; not implemented
- [`antigravity-real-accounts-design.md`](antigravity-real-accounts-design.md) — Antigravity real accounts on Studio — design (account sandbox identities, split execution, controls)
- [`antigravity-colocated-in-place-non-git-2026-12-06.md`](antigravity-colocated-in-place-non-git-2026-12-06.md) — Protocol 70 support for registered non-Git in-place workspaces in Antigravity `direct-native` colocated mode while preserving Git worktree isolation
- [`antigravity-native-steering-and-parity-2026-12-06.md`](antigravity-native-steering-and-parity-2026-12-06.md) — Native mid-turn steering (`_session/steering` to concurrent `session/prompt` handoff), `direct-native` `args` fallback, `wrapUpSteering` cleanup, and tool-card parity for Antigravity (`agy 1.5.22`)
- [`antigravity-parity-round-2.md`](antigravity-parity-round-2.md) — Antigravity parity with Claude Code and Codex, round 2a (implemented): confirmed subagent model labels, the built-in skills note scoped to the recipient's tools and Web provider labels, shipped as a Plugin and a Web release; post-edit diagnostics, steering, user MCP servers and plan mode deferred to round 3 as redesign requirements
- [`antigravity-steering-r1-design.md`](antigravity-steering-r1-design.md) — Antigravity wrap-up steering (R1) queue-backed design on top of C-auth: provider-identity `wrap_up_steering` gate, existing C-auth front-of-queue Owner delivery, stateless bounded/coalesced target-fenced `WrapUpHint`, turn-bound once-per-turn facade advisory note, shared `COWBOY_WS` compaction alignment, proxy-local root Stop cleanup barrier, and mixed-version/rollback contract
- [`antigravity-post-edit-r4-design.md`](antigravity-post-edit-r4-design.md) — Antigravity post-edit diagnostics (R4) design (rev 9, implemented): independent authenticated HTTPS pull (`POST /api/machine/post-edit-inspect` with per-connection secret token, zero runtime-Machine primary WS traffic, outer Machine 53 unchanged) over descriptor-gated local `/diagnostics` WS on `/run/cowboy-exec.sock` and `Runtime 9` Broker frames, reusing existing `SessionReadScope` / `code.post_edit` parity (including target-side `AdapterRequest` on loopback/target Machine) without modifying `execution_host` or `zed-adapter`, observation-only diagnostics split with atomic post-lock authorization and sole baseline commit, per-target settlement permits, serialized per-file monotonic baselines, `beforeSend` pre-effect re-auth, BOM-excluded LF-SHA256 parity, terminal-only unambiguous Web diffs, unified single-owner `serveMcp` handoff, canary-only `--canary-trace-file` stdout proof, and populated-ledger fallback verification
- [`antigravity-user-mcp-r2-design.md`](antigravity-user-mcp-r2-design.md) — Antigravity User MCP Servers (R2) design (Revision 4): owner-approved Option 1 same-UID parity, target-local `~/.claude.json` resolution with neutral external cwd and `envPolicy.inherit="none"`, fail-closed `managerGate` with live-reloadable `[execution]` switches, keeper-authoritative `cowboy/stopUserMcp` under `cowboy-worker-mcp-user-*` prefix, Schema-1 sentinel durability (`>= f2aa86175` floor), registration-timed correlated `cowboyAck` (`15 s` / `MAX_ACK=8`), demand-triggered Phase 2, and zero `components/wire/src` churn
- [`antigravity-d3-background-commands.md`](antigravity-d3-background-commands.md) — Antigravity D3 cross-turn background commands and `agy` Orchestrator support (Stage 1 design, Revision 9): Controller-owned `background_commands` + `background_command_notices` (guarded `ON DELETE CASCADE`, full `managed_call_notices` parity, synchronous `<= 5 s` `Start` spawn ack + single completion delivery path, 30 s online reconciliation of all `running` rows + 10 m full-manifest sweep) over `matrix_execute`/`matrix_read`/`matrix_receipt` with `PermissionBehavior`, capability-gated `background` schema, and facade subagent policy; standalone Target Machine `background_commands::Manager` (Machine 57, SHA-256 `Namespace`-scoped state, staged `renameat2(RENAME_NOREPLACE)` claims, split control/wait lanes, retryable finite-limit slice self-probe, zero Runtime bump, zero `execution_host` keeper coupling) running each job in true sibling `cowboy-background.slice` (`MemoryHigh=infinity`, hard `MemoryMax=20G`, excluded from `cowboy-agents.slice` headroom, core `cgroup.freeze`/`cgroup.kill` on child `task/` without `subtree_control`, surviving Machine restarts) with minimal PID-1 init supervising PID-2 shell, fresh `/proc`, disk-backed per-job `/tmp` + rw `/tmp/cowboy-gate-slots` parity, and read-only masks over `/sys/fs/cgroup`, `/run/user/<uid>`, `/run/cowboy`, `state_dir`, and Machine sockets; Clear CAS on `session_widget_clears.generation`, async local/bound Close confirmation, full revocation serialization across `BeginRevocation`/`pass.rs:126`/`revocation.rs:54`/`completion.rs`/`provider_account_controls`, 4-step Workshop rollout verifying rev-to-rev `cowboy-execution-runtime.executorDigest`, and M2 Orchestrator conservative quota attribution, turn-bound 429 scoping, plugin-manifest-derived `agy` build with zero-outage legacy handling, and acceptance gate
- [`antigravity-m3-complete-subagents.md`](antigravity-m3-complete-subagents.md) — Stage 2 (M3) Complete Antigravity Subagents design (Revision 2): unified 5-tool surface (`Subagent`, `SendSubagentMessage`, `ManageSubagents`, `DefineSubagent`, `StopSubagent`) backed by two cleanly separated tiers — Tier A fast in-turn proxy-hosted reusable subagents with per-channel read-only/MCP enforcement and bounded idle LRU, and Tier B Controller-owned durable cross-turn & isolated-worktree (`share`/`branch` via existing Machine protocol 54+ `PrepareWorkspaceRequest`) subagent sessions with `subagent-notice:` durable wakeup, `SUBAGENT_UPDATE` UI anchors, depth-1 recursion guard, and Clear/Close/Delete/Revocation fences
- [`antigravity-stage3-swarm-design.md`](antigravity-stage3-swarm-design.md) — Stage 3 Matrix-Hosted Swarm design (Revision 5; its Controller storage and coordinator were replaced by the `swarm` actor): Controller-owned durable multi-agent Message Board (`#seq`, channels, `swarm_read_cursors` UPSERT per-channel `(last_read_seq, delivered_seq, pending_wake_seq)` watermarks with contiguous-only `since` advancement, `@mention`/`@all`, atomic `claim_next` task queue with kill/fail requeue, Overview plan), capacity-gated Owner-Paced Async Wakeup via shared `notice_delivery.rs` + `projection.rs::NOTICE_TABLES` (`parent_session_id`, oldest-first contiguous `covered_cursors_json` advancing `delivered_seq` strictly on `turn_completed`, post-commit `TurnEnd` hook, coordinator budget/cooldown with persisted one-shot alert override), deterministic 180 s Stall Watchdog (including hibernated coordinators), immutable `participant_id` authority & `:member_id` REST routes, depth-2 helper hierarchy, isolated `inherit`/`share`/`branch` worktrees via existing `Action::Prepare` (zero `executorDigest` bump), trusted `StartSession.swarm_policy` (Machine protocol 59, exhaustive `EnsureSession`/`RecoverExecutionSession`/`ReadmitAccountSession` gate), unified `is_orchestrated_child` gate + grep ratchet & shared `child_capacity` global lock order, transactional `write_fence` + durable `held` Stop/Resume (including `starting -> working` fence) vs destructive Kill, compact 2-tool `Swarm`/`SwarmBoard` Antigravity MCP facade, and Desktop/Mobile Swarm UI
- [`antigravity-stage4-run-workflow-design.md`](antigravity-stage4-run-workflow-design.md) — Stage 4 Target-hosted `run_workflow` design (Revision 4, implemented): Python workflow orchestration on Target Machine inside isolated `cowboy-background.slice` (bwrap + read-only `runtime.py` mount + relative `lease_file` self-fence + authenticated Unix socket bridge), Machine protocol 60 (`Workflow`, `WorkflowResponse`, `WorkflowCapability`, `WorkflowTerminal`, `WorkflowRpc` with `run_incarnation`), Controller-owned durable `workflows`/`workflow_agents`/`workflow_events`/`workflow_rpc_receipts`/`workflow_notices` (strict `sync_wait_reserved` lease handoff, bounded capacity waits, strict draft-07 schema validation, turn-token-authenticated `Finish` with pre-Finish clean-git check and post-commit `TurnEnd` settlement, confirmed cleanup gating account revocation), trusted `WorkflowAgentLaunchPolicy` mutual exclusion, `RunWorkflow`/`StopWorkflow`/`Finish` Antigravity ACP facade tools (`antigravity 0.2.59`, release `3.179.0`), and Desktop/Mobile Workflows UI panel
- [`phase2-antigravity-direct-tasks-acpv2-plan.md`](phase2-antigravity-direct-tasks-acpv2-plan.md) — Proposed Phase 2 design and phased execution plan (Revision 4, post-Phase 1 commit `10168fd43`, 3-round Astra Max audited): Antigravity Direct Native Mode on Linux (Option 2A vs 2B owner trust-boundary gate, Workshop/Attic via repeated `--provider-runtime-machine` flags, `agy 1.5.22` two-stage probes & canary acceptance, full `[R3-3]` Landlock/systemd confinement profile per role, single-UUID-safe per-session SQLite/WAL storage & layout-aware purge rollback fence, single-use bound approvals + plan-mode read-only process switch, `ColocatedPendingV1 -> ColocatedBindingV1` CAS, uniform 4-combination Tier A/B confinement + child-launch deadlock guard, start-correlated worker pins), independent 5-gate laptop/Darwin track, Unified Matrix Tasks UI (21-consumer matrix with DB-transactional reversible Trash preservation, per-owner/source `reports_worker_pins` without `.or()` fallback, entity-typed & assignment-scoped identities, durable worker observations + boot-epoch watermark across Controller restart, Target progress subscription + passive `no-store` HTTP/WS + `can_mutate` Stop, 4-caller unified fenced `CancelTurn` with ACP delivery reconciliation), Rust-broker tool provenance & capability-gated MCP demotion, and negotiated ACP v2 driver (`LowerVersion`/`-32022` fresh-v1 downgrade, outward v1 `acp_bridge.rs` normalization, Codex decoupled open run + orthogonal axes + `idempotencyKey`, source-built Claude v2 `_session/steering` delta & waiter-held 0-completion-turn keeper Bash Stop); design, not implemented
- [`phase2-remaining-execution-plan.md`](phase2-remaining-execution-plan.md) — Retained Phase 2 execution record (all five source tasks integrated at f9d2c9c08); owner-gated supervisor and native acceptance work remains
- [`antigravity-linux-supervisor-design.md`](antigravity-linux-supervisor-design.md) — Linux restricted-role supervision options, plan-mode and child confinement, and A1/A2 evidence requirements
- [`antigravity-direct-native-parity-2026-12-06.md`](antigravity-direct-native-parity-2026-12-06.md) — Decision-complete delegation plan for Antigravity direct-native parity (environment forwarding, custom-agent staging, tool cards, pin release, auto mode mapping, colocated MCP bindings, and writable-mode deny-list)
- [`antigravity-direct-native-post-edit-and-tasks-2026-12-07.md`](antigravity-direct-native-post-edit-and-tasks-2026-12-07.md) — Decision-complete delegation plan for Antigravity direct-native post-edit LSP diagnostics delivery (`code.post_edit`) and fine-grained `DirectNativeObserved` background task reporting with precise worker pin lifecycle cleanup
- [`legacy-card-retirement.md`](legacy-card-retirement.md) — Retiring the legacy default usage cards (Lynx, Pika, Fox, Mole): removed vs kept code, historical `default` sessions, credential wipes, browser share migration and the Controller startup gate
- [`execution-environments.md`](execution-environments.md) — Native remote execution, ownership, staged acceptance and Studio egress/context audit
- [`uncertain-effect-recovery.md`](uncertain-effect-recovery.md) — Uncertain target effects across Controller restarts: incident root cause (executor's 30 s closed-process retention), facade settlement by observation, Controller drain, worker receipts and recovery UX
- [`host-isolation-design.md`](host-isolation-design.md) — Proposed heartbeat stall attribution (L0), deferred worker/adapter split and liveness-lane requirements, and binding requirements for a later control-UID/peer-credential identity boundary on Workshop and Studio; design, not implemented
- [`heartbeat-gap-repro.md`](heartbeat-gap-repro.md) — L0-b VM reproduction matrix for worker heartbeat gaps: harness, scaled slice shape, cases and the 2026-11-23 results
- [`execution-connection-recovery.md`](execution-connection-recovery.md) — Machine heartbeat, native handshake and execution lifetime recovery, including Retry preflight
- [`agent-api.md`](agent-api.md) — Matrix MCP: dynamic product control catalog, session/history/usage reads, durable receipts, coverage ledger and protocol 30–32 compatibility
- [`evals.md`](evals.md) — Matrix Evals ledger, capture, projector and retention health
- [`durable-session-notices.md`](durable-session-notices.md) — Durable session notices design (Step B draft, not implemented; open prerequisites listed): restart-safe `queue.submit`/`sessions.create` `notify:true` watches settled from committed evidence, tracked `session-notice:` notice kind with recovery, bounded approval/question/no-progress reminders, planner/executor policy in skills
- [`session-heartbeat.md`](session-heartbeat.md) — Planner prompt-cache keep-warm design (revision 3): phase A wait-on-spawn, attempt-level cache evidence, effective TTL, wake classification, shadow heartbeat accounting, recurring audit and Claude refresh feasibility spike; phase B heartbeat sending gated on proof
- [`sessions-delegate.md`](sessions-delegate.md) — `sessions.delegate` design: validated thin wrapper over `sessions.create` (preset/workspace checks, base merge step, versioned executor contract, task metadata, read-only shared managed-call results for the executor)
- [`design/sqlite-lock-observability.md`](design/sqlite-lock-observability.md) — Controller SQLite lock hold and wait attribution, local OTLP evidence, and observe-only rollout
- [`design/color-system.md`](design/color-system.md) — Strict semantic colour tokens, theme definition and derivation, contrast matrix, Provider brand marks, the Draven Garden default and community IDE themes, and the keyboard-first theme picker
- [`design/artifact-browser.md`](design/artifact-browser.md) — Artifacts as directories: files column plus type-specific viewers (Markdown, item.ts metadata, images, JSON, logs, diffs), cross-file notes and the keyboard model for the Plan / artifact surface
- [`design/session-pinned-docs-and-vasco-provider.md`](design/session-pinned-docs-and-vasco-provider.md) — Session-bound immutable Doc/Spec Review, pinned Markdown tabs, 6-state snapshot UX, Controller-owned `_cowboy.doc_card`, `docs.present` MCP, Vim fast approval, and Phase 2 `plugins/vasco/` provider guardrails
- [`design/attention-banner.md`](design/attention-banner.md) — One place per blocking request (dock in view, attention banner elsewhere), Peek-and-answer in place, `␣AG` jump to the session with automatic return and the `⌃O`/`⌃I` jumplist
- [`design/widget-design-system.md`](design/widget-design-system.md) — One widget kit for request cards (permission, question, call), Mobile overlays, delegated inputs, published widgets and document cards: UI face, 28 px option rows with stable digit keys, text-first answer chips, readable measure, glyph-only tone, the dialog grammar in cards and `␣AF`; audit of base `5b309c69e`
- [`design/shell-resilience.md`](design/shell-resilience.md) — Desktop Cockpit v4 P-01 Shell Resilience (all 6 production degraded, blocking, and empty states) and P-02 Settings 8-Section IA (`L86`) visual contracts
- [`design/delegation-reliability-plan.md`](design/delegation-reliability-plan.md) — Retained delegation/review reliability plan and acceptance criteria, including Columbus T5 and post-deploy measurements
- [`design/native-first-capability-exposure-plan.md`](design/native-first-capability-exposure-plan.md) — Retained native-first capability and delegation rollout plan; fleet and worker acceptance exceptions remain
- [`design/cowboy-mcp-skills.md`](design/cowboy-mcp-skills.md) — Matrix MCP Skills design principles and universal Skills over MCP architecture: SEP-2640 (`io.modelcontextprotocol/skills`), default/priority-only Skill Config (`review` & `delegation`), `Settings → Matrix Integration`, stateless explicit `/cowboy:<skill>` bridge, and Sol delegation toggle removal
- [`design/matrix-observability-perf-and-bugs-plan.md`](design/matrix-observability-perf-and-bugs-plan.md) — Decision-complete implementation plan for 100% Clio-native Matrix observability (local `main_thread_stall` + `scope: "all"`), canonical `/matrix:*` skills prefix with `/matrix:perf` meta skill, unified strictly read-only Observability/Performance/Bugs GUI (Desktop + Mobile), and Phase 2 frontend performance gates
- [`upgrades/README.md`](upgrades/README.md) — Stable Matrix upgrade runbook routing (S1–S7)
- [`upgrades/agent-provider-upgrades.md`](upgrades/agent-provider-upgrades.md) — Upstream dependencies, telemetry and Recommended configuration
- [`upgrades/plugin-publication.md`](upgrades/plugin-publication.md) — Immutable Plugin releases, reader floors, publication and convergence
- [`upgrades/claude-remote-and-remote-checks.md`](upgrades/claude-remote-and-remote-checks.md) — Claude Remote compatibility and change-selected checks
- [`upgrades/core-and-machine-rollouts.md`](upgrades/core-and-machine-rollouts.md) — Core activation, resident/worker maintenance and trailing sessions
- [`design/matrix-analytical-mcp-query-contract.md`](design/matrix-analytical-mcp-query-contract.md) — Normative analytical MCP query contract balancing expressiveness and agent safety (`TimeRangeQuery` flexible durations + `from_ms`/`to_ms`, scalar CSV multi-filters, server-owned coverage/privacy invariants, retryable 429 admission, content-keyset pagination, echoed `resolved_query`, and fixed self-correcting errors across the migrated `/matrix:perf` and `/matrix:upgrade` reads, with guidance for future `/matrix:evals`)
- [`design/antigravity-cache-and-delegation-plan.md`](design/antigravity-cache-and-delegation-plan.md) — Antigravity prompt cache and delegation optimization plan: split-execution resume prefix stability, signed `executor_v1` delegation launch without wire/SDK changes, direct-native ambient MCP skipping, and 60-minute `context_rollover` threshold
- [`design/unified-multi-provider-cache-strategy.md`](design/unified-multi-provider-cache-strategy.md) — Unified multi-provider prompt cache strategy (Antigravity, Claude Code, Codex): Phase 0/Wave 1 zero-cost fixes (completion-notice 2s projection race, Provider-aware delegated executor retention, independent cold-resume UI projection), first-request observability, Codex 240m promotion, and bounded Phase 3 active-wait keep-warm criteria
- [`antigravity-remote-freeze.md`](antigravity-remote-freeze.md) — Owner decision on Antigravity remote maintenance and the move to native mode
- [`superagent-patterns.md`](superagent-patterns.md) — Proposed global/workspace/project pattern profiles, Markdown contracts, evidence-based refinement, adoption and supervision boundaries
- [`examples/superagent-patterns/global.md`](examples/superagent-patterns/global.md) — Inactive example: owner-global pattern selection
- [`examples/superagent-patterns/observed-columbus.md`](examples/superagent-patterns/observed-columbus.md) — Inactive observed-pattern setup or learning template
- [`examples/superagent-patterns/observed-cowboy.md`](examples/superagent-patterns/observed-cowboy.md) — Inactive observed-pattern setup or learning template
- [`examples/superagent-patterns/learning-candidate-template.md`](examples/superagent-patterns/learning-candidate-template.md) — Inactive observed-pattern setup or learning template
- [`examples/superagent-patterns/patterns/scope-continuation.md`](examples/superagent-patterns/patterns/scope-continuation.md) — Inactive historical-usage pattern candidate or analysis
- [`examples/superagent-patterns/patterns/failure-recovery.md`](examples/superagent-patterns/patterns/failure-recovery.md) — Inactive historical-usage pattern candidate or analysis
- [`examples/superagent-patterns/patterns/review-follow-through.md`](examples/superagent-patterns/patterns/review-follow-through.md) — Inactive historical-usage pattern candidate or analysis
- [`examples/superagent-patterns/patterns/delivery-evidence.md`](examples/superagent-patterns/patterns/delivery-evidence.md) — Inactive historical-usage pattern candidate or analysis
- [`examples/superagent-patterns/patterns/dependency-handoff.md`](examples/superagent-patterns/patterns/dependency-handoff.md) — Inactive historical-usage pattern candidate or analysis
- [`examples/superagent-patterns/patterns/review-ready.md`](examples/superagent-patterns/patterns/review-ready.md) — Inactive historical-usage pattern candidate or analysis
- [`examples/superagent-patterns/patterns/resource-closeout.md`](examples/superagent-patterns/patterns/resource-closeout.md) — Inactive historical-usage pattern candidate or analysis
- [`examples/superagent-patterns/observed-global.md`](examples/superagent-patterns/observed-global.md) — Inactive historical-usage pattern candidate or analysis
- [`examples/superagent-patterns/observed-routing.md`](examples/superagent-patterns/observed-routing.md) — Inactive historical-usage pattern candidate or analysis
- [`examples/superagent-patterns/columbus.md`](examples/superagent-patterns/columbus.md) — Inactive example: Columbus workspace profile
- [`examples/superagent-patterns/cowboy.md`](examples/superagent-patterns/cowboy.md) — Inactive example: Matrix project procedure replacement
- [`examples/superagent-patterns/patterns/follow-through.md`](examples/superagent-patterns/patterns/follow-through.md) — Inactive example: generic authorized-delivery supervision
- [`examples/superagent-patterns/patterns/columbus-delivery.md`](examples/superagent-patterns/patterns/columbus-delivery.md) — Inactive example: Columbus and external-project delivery routing
- [`examples/superagent-patterns/patterns/cowboy-delivery.md`](examples/superagent-patterns/patterns/cowboy-delivery.md) — Inactive example: Matrix component release evidence
- [`context-rollover.md`](context-rollover.md) — Renewing an idle session's agent context after the Provider prompt cache expired: measured presets, digest preamble and on-demand history reads
- [`session-context.md`](session-context.md) — Multiple session links, staged fresh-agent selection, account isolation and first-send recovery
- [`session-fork.md`](session-fork.md) — Native ACP session fork from a whole conversation or a turn-final message, forked worktree state, admission and retries
- [`background-tasks.md`](background-tasks.md) — Background tasks: one compact row, inspector and bar for subagents and Calls; durable transcript anchors, terminal-state reconciliation, approval binding, diagnostics (Phase 1 implemented) and the later notification/native-work/capability phases
- [`automations.md`](automations.md) — Matrix Automations architecture & UX design: per-automation context directory with strict `automation.jsonc` (`cowboy.automation/v1`), human browser approval ceremony, zero-TOCTOU immutable staging, two-phase CoW state checkpoints, dual-Machine launch-ledger admission, rollback-safe Push v2, CLI/MCP, and Desktop (`SA`) / Mobile (Sessions rail + sheet) UX
- [`session-ab-experimentation.md`](session-ab-experimentation.md) — Session-level A/B experimentation, multi-version MCP rollout & observability: atomic enrollment, `OperatorHostOnly` policy floors, approval-bound proposals, transitive anti-self-promotion, instant safety fencing, closed-vocabulary telemetry ledger, `decision_rule_insitu_v1`, Matrix multi-surface delivery, Matrix MCP `v2_compact`, CLI/MCP, and Desktop/Mobile UI
- [`task-notifications.md`](task-notifications.md) — Task notifications: durable intents, retried per-installation Web Push delivery, presence deferral and per-account acknowledgement (background tasks Phase 2)
- [`call-capabilities.md`](call-capabilities.md) — Call capabilities: per-capability session policy, versioned identity and discovery state over the existing Calls lifecycle (background tasks Phase 4, first slice)
- [`subagents.md`](subagents.md) — ACP subagents: child-session routing, one bounded live row per subagent, attributed permission requests, stopping one subagent (Machine protocol 40), not-reporting rows, per-model usage, ACP bridge forwarding and adapter behavior
- [`tool-results.md`](tool-results.md) — Provider-independent MCP result retention, Matrix tool presentation and Desktop/Mobile inspection
- [`widget-apps.md`](widget-apps.md) — Retired executable-widget design route; current JSON rendering and historical compatibility pointers
- [`widget-apps-dom.md`](widget-apps-dom.md) — Retired full-DOM widget design route; frame-defense and historical evidence pointers
- [`widget-apps-mcp.md`](widget-apps-mcp.md) — Retired MCP Apps design route; signed metadata, retained compatibility and historical evidence pointers
- [`widgets.md`](widgets.md) — Matrix Widgets design (for review): agent-authored structured UI documents over Matrix MCP, anchored transcript rows, a MUI renderer with Mobile/Desktop behaviour per component, actions that become user messages, measured token budget and phases
- [`session-extension-plugins.md`](session-extension-plugins.md) — `memory_backend` (Zion) and `call_profile` (Review) Plugin kinds, Machine-private memory bindings and staged delivery to sessions
- [`machine-browser.md`](machine-browser.md) — Design: optional `machine_browser` Plugin, owner-operated Chromium on a Machine for account sign-in, core instance manager, stream channel, viewer and acceptance matrix
- [`mcp-bindings.md`](mcp-bindings.md) — Signed MCP installation, explicit session policy, epoch/CAS revocation and remaining relay integration
- [`mcp-plugin-authoring.md`](mcp-plugin-authoring.md) — Third-party MCP Plugin procedure: contract, sources, build/sign/publish, install and session grant
- [`managed-agent-calls.md`](managed-agent-calls.md) — Parent-scoped cross-Provider Calls implementation, CLI and desktop/mobile lifecycle UI, with production acceptance boundaries
- [`review-generation-binding.md`](review-generation-binding.md) — Binding of review preset selection, claim, re-pin, configuration, recovery and reuse to one Provider generation
- [`review-routing.md`](review-routing.md) — Review tiers (high, routine, verify), cost mode and project risk guidance that choose managed reviewer presets
- [`managed-native-capabilities.md`](managed-native-capabilities.md) — General Calls extension contract, on-demand image generation/editing, isolated native profiles, verified cross-machine artifacts and token costs
- [`requirements.md`](requirements.md) — Canonical CR and named-section pointer table; historical contract preserved in Git
- [`secure-connectivity-design.md`](secure-connectivity-design.md) — Option 1 security/reliability priorities and deferred Option 2 roadmap with unresolved PWA bootstrap questions
- [`plugin-spatiotemporal-design.md`](plugin-spatiotemporal-design.md) — Target architecture: fixed core, typed components and Plugin composition across Service/Machine; first read-only structural slice implemented
- [`plugin-composition-checker.md`](plugin-composition-checker.md) — Implemented core diagnostic, generated Rust/TS contracts, graph rules and remaining authority/recovery work
- [`plugin-installation-incarnations.md`](plugin-installation-incarnations.md) — Durable installation revisions, uninstall CAS, tombstones and reader-first rollout
- [`plugin-recovery-assessment.md`](plugin-recovery-assessment.md) — Read-only recovery assessment across Service evidence, Machine receipts and current installation tombstones
- [`plugin-execution-leases.md`](plugin-execution-leases.md) — Connection-bound, process-monotonic admission for journaled Plugin effects
- [`plugin-service-authorization.md`](plugin-service-authorization.md) — Current confirming-credential and Operator checks at Service effect boundaries
- [`agent-driven-plugin-release.md`](agent-driven-plugin-release.md) — Explicit host delegation, private Operator CLI, exact Plugin upgrades and durable postflight
- [`unattended-release-adoption.md`](unattended-release-adoption.md) — Controller-owned Catalog observation, bounded fallback and shutdown drain; unattended installation intent and host policy remain designs
- [`plugin-no-effect-resolution.md`](plugin-no-effect-resolution.md) — Independently confirmed, atomic resolution of proven pre-effect uninstall interruptions
- [`telemetry-binding-resolution.md`](telemetry-binding-resolution.md) — Independently authorized Service binding resolution, schema-two audit reader and closed production admission
- [`local-observability.md`](local-observability.md) — Host-local OTel storage, retention, bounded remote queries and AI diagnostic commands
- [`wait-cache-observability.md`](wait-cache-observability.md) — Source audit, per-attempt observations, receipt reconciliation and UTC rollups
- [`telemetry-machine-recovery.md`](telemetry-machine-recovery.md) — Independently authorized reopened Prepared closure, protocol 17, atomic Machine audit and retained Service fence
- [`core-security-client-boundary.md`](core-security-client-boundary.md) — Core-owned local authentication UI and typed native Passkey port; storage/SDK migration remains separate
- [`core-security-storage-bridge.md`](core-security-storage-bridge.md) — Typed core Passkey storage, atomic legacy import and independent ceremony lifetimes; ownership cutover remains separate

## Documents

### Architecture

- [`releases/agent-runtimes-2026-11-22.md`](releases/agent-runtimes-2026-11-22.md) — Claude Code 2.1.330 with ACP 0.109.1, Codex 0.171.0 with ACP 2.9.0 (version delta dropped), Grok 1.0.92, agy 1.5.14 (withdrawn, then re-admitted with a request barrier); component releases 3.137.0, 3.138.0 and 3.139.0
- [`releases/codex-0169-2026-11-18.md`](releases/codex-0169-2026-11-18.md) — Native Codex 0.169.1 (GPT-6.2) ahead of ACP 2.7.0 through the `native-codex-version` delta; component release 3.114.0 and 6.2 Recommended presets
- [`releases/codex-runtime-2026-11-17.md`](releases/codex-runtime-2026-11-17.md) — Codex 0.166.0 with ACP 2.7.0, rebased adapter patch, 0.169.0 retained until ACP declares it, and Codex remote acceptance

- [`claude-target-range-reads.md`](claude-target-range-reads.md) — Target-authoritative range reads, whole-file conflict stamps and safe bounded state cleanup
- [`remote-file-buffers.md`](remote-file-buffers.md) — Hash-checked splice writes from verified Device copies, with configurable exclusions and cleanup on both sides
- [`architecture/00-overview.md`](architecture/00-overview.md) — Current system topology and component map
- [`architecture/01-acp-transport.md`](architecture/01-acp-transport.md) — ACP session lifecycle, streaming, permissions, and cancellation
- [`claude-autonomous-activity.md`](claude-autonomous-activity.md) — Native execution state and loading feedback after a background task resumes Claude
- [`claude-refusals.md`](claude-refusals.md) — Classifier refusal evidence, local failure handling, and unverified upstream trigger
- [`architecture/02-core-hub.md`](architecture/02-core-hub.md) — Authoritative session state, ordering, queues, and fan-out
- [`architecture/03-supervisor.md`](architecture/03-supervisor.md) — Machine routing, detached-worker lifetime, and restart recovery
- [`architecture/04-providers.md`](architecture/04-providers.md) — Provider packages, launch generations, behavior, and compatibility fallback
- [`side-questions.md`](side-questions.md) — Side questions (BTW): surfaces, failure reasons and log, where they are not offered, and DeepSeek source release notes
- [`architecture/05-storage.md`](architecture/05-storage.md) — PostgreSQL/SQLite store, write-behind, pagination, and retention
- [`architecture/session-residency.md`](architecture/session-residency.md) — Canonical session residency requirements and historical phase/acceptance record
- [`persistence-admission.md`](persistence-admission.md) — Bounded FIFO admission, oversized/control reservations, shutdown drain and explicit loss limits
- [`architecture/06-server-api.md`](architecture/06-server-api.md) — REST, WebSocket, runtime SPA files, and session reload
- [`architecture/08-memory.md`](architecture/08-memory.md) — Canonical Zion integration and native-memory boundary pointers
- [`architecture/09-frontend.md`](architecture/09-frontend.md) — React state, durable draft delivery, transcript, composer, PWA, and native-shell contracts
- [`usage-refresh-http-errors.md`](usage-refresh-http-errors.md) — Session account-usage identity and actionable HTTP failures
- [`architecture/10-deploy-build.md`](architecture/10-deploy-build.md) — Pinned builds and component-scoped releases
- [`architecture/11-operations.md`](architecture/11-operations.md) — Capacity, store backup and cutover, observability, and incident policy
- [`architecture/12-rolling-updates.md`](architecture/12-rolling-updates.md) — Fencing, replay, draining, readiness, and rollback
- [`architecture/13-code-review.md`](architecture/13-code-review.md) — Session/project context defaults, inline repository navigation, and the stable Git, file, diff and language-intelligence API
- [`architecture/14-admin.md`](architecture/14-admin.md) — Admin console and product registration
- [`architecture/14-zed-code-provider.md`](architecture/14-zed-code-provider.md) — Isolated Zed code-provider integration
- [`architecture/15-multi-machine.md`](architecture/15-multi-machine.md) — Enrollment, outbound connectivity, placement, and Machine lifecycle
- [`architecture/16-product-auth.md`](architecture/16-product-auth.md) — Mandatory product login/device proof, self-host identity, and session-deadline enforcement
- [`architecture/17-authentication-plugins.md`](architecture/17-authentication-plugins.md) — Signed authentication packages, configurable login UI, and server-owned session policy
- [`architecture/18-auth-capacity-sso.md`](architecture/18-auth-capacity-sso.md) — Configurable client/session capacity, fair admission, SSO logout, and isolated automation
- [`architecture/19-code-review-engine.md`](architecture/19-code-review-engine.md) — Proposal: Code Review as a capability engine; implementations such as Zed stay internal and swappable
- [`architecture/20-agent-code-intelligence.md`](architecture/20-agent-code-intelligence.md) — Proposal: Code Review diagnostics and navigation for every agent through Matrix MCP, Mods and hooks
- [`../examples/authentication/README.md`](../examples/authentication/README.md) — Password, Passkey, Google, Apple, and Better Auth Authentication Provider examples
- [`../examples/editor-plugins/README.md`](../examples/editor-plugins/README.md) — Installable editor plugin example and packing command
- [`architecture/runtime-incident-ledger.md`](architecture/runtime-incident-ledger.md) — Runtime failure evidence and resolved invariants
- [`structural-refactor-plan-2026-11.md`](structural-refactor-plan-2026-11.md) — Measured structural baseline after five months of iteration, ranked decay risks, behaviour-preserving refactor slices with their guards, rejected options and quarterly health metrics
- [`composer-state-model.md`](composer-state-model.md) — Remaining `ComposerWorkspace` state, the focus and overlap constraints any new model must keep, and a staged surface reducer proposal
- [`compatibility-exits.md`](compatibility-exits.md) — Every legacy compatibility path with its exit condition, the check that proves it and whether removal is a Machine maintenance boundary; the Controller enforces Machine protocol 37 and broker protocol 5 while the wire crate minimums stay 1

### Core documents

- [`requirements.md`](requirements.md) — Canonical CR and named-section pointer table; historical contract preserved in Git
- [`device-transport-security.md`](device-transport-security.md) — Implemented mandatory HTTPS/device binding, proxy boundary and enrollment
- [`secure-connectivity-design.md`](secure-connectivity-design.md) — Current security baseline, acceptance priorities and WireGuard roadmap
- [`wireguard-transport.md`](wireguard-transport.md) — Deferred research: Rust implementations and native interoperability evidence
- [`browser-wireguard-transport.md`](browser-wireguard-transport.md) — Deferred research: browser WASM/WSS runtime evidence and unresolved application integration
- [`plugin-components.md`](plugin-components.md) — Plugin manifests, shared component ownership, and coordinated versioning
- [`product-sync-datasets.md`](product-sync-datasets.md) — Immutable Service/user browser datasets, version-fenced outboxes, explicit legacy recovery and Controller/Web rollout
- [`plugin-lifecycle-history.md`](plugin-lifecycle-history.md) — Bounded typed core install/uninstall history and independent resolution, with no replay authority
- [`plugin-session-deletion-journal.md`](plugin-session-deletion-journal.md) — Terminal Session records, component reader floor, bounded recovery and Workshop writer admission
- [`plugin-service-sites.md`](plugin-service-sites.md) — Core-established Service identity and final Site checks for finite installation, telemetry and recovery transports
- [`plugin-code-read-scopes.md`](plugin-code-read-scopes.md) — Session-scoped responses, connection-bound Zed operations, remaining buffer ownership gaps, bounded diff/file continuations and page ETags
- [`plugin-native-buffer-leases.md`](plugin-native-buffer-leases.md) — Prepared native buffer references and exact Machine runtime retention; HTTP/Web integration and production maintenance remain separate
- [`plugin-native-buffer-sync.md`](plugin-native-buffer-sync.md) — Installed private conditional synchronization; core authority and Review cutover remain separate
- [`plugin-buffer-sync-owners.md`](plugin-buffer-sync-owners.md) — Private adapter exclusive ownership, one-use synchronization and retained unknown fences; no core write grant
- [`plugin-process-cleanup.md`](plugin-process-cleanup.md) — Core-owned process-group signals without PATH helpers, exact worker mapping and permission-failure fences
- [`plugin-controller-buffer-owners.md`](plugin-controller-buffer-owners.md) — Product-owned Controller references, bounded admitted continuations and path-free original-owner cleanup; Review/native rollout remains separate
- [`plugin-owned-buffer-reads.md`](plugin-owned-buffer-reads.md) — Closed original-owner diagnostic/symbol observations; lower-bound versions are not positional authority, with separate native rollout
- [`plugin-buffer-client-owner.md`](plugin-buffer-client-owner.md) — Typed browser continuation owner, bounded transport and real StrictMode acceptance; ordinary Review cutover remains separate
- [`plugin-buffer-product-context.md`](plugin-buffer-product-context.md) — Core identity/session-end integration, irreversible owner fencing and final local-outbox drain; no Review or native-generation cutover
- [`plugin-spatiotemporal-design.md`](plugin-spatiotemporal-design.md) — Master target design for components, Plugins, Service/Machine scopes, authority, generations, state, effects, migration and acceptance gates
- [`history/module-cycle-edges-2026-11.md`](history/module-cycle-edges-2026-11.md) — Phase 5.1 inventory of the former 37-module base-crate cycle: edges classified type, constant or behavioural, the port or move for each behavioural group
- [`history/plugin-refactor-completion.md`](history/plugin-refactor-completion.md) — Current implementation, production-acceptance and independent-recovery exit checklist
- [`plugin-domain-executor-binding.md`](plugin-domain-executor-binding.md) — The rule for binding resolved results to domain executors as the telemetry code states it, an inventory of which domains have it, and why no generic mechanism is built
- [`plugin-state-lease-design.md`](plugin-state-lease-design.md) — Design (unimplemented, deliberately): the contract a state lease must satisfy, and the finding that no dataset has multiple holders so there is no consumer to build it for yet
- [`plugin-state-dataset-design.md`](plugin-state-dataset-design.md) — Design (unimplemented) for general state-dataset compatibility: inventory, advisory versus safety-critical rule, ten-point contract and factoring of the duplicated namespace and owner code
- [`machine-durable-state-diagnostics.md`](machine-durable-state-diagnostics.md) — Read-only content-free report of a Machine's deletion journal, incarnation and cleanup-continuation state: route, closed schema, limits
- [`machine-worker-pin-advance-runbook.md`](machine-worker-pin-advance-runbook.md) — What advancing the retained worker pin does to Workshop, when it is required, and the verified acceptance, build, conformance and activation steps
- [`plugin-session-incarnation-carriage.md`](plugin-session-incarnation-carriage.md) — Carrying the lineage to the Controller: implemented and tested on a local branch, held off main because the wire change blocks host-only Machine releases until the worker pin advances
- [`plugin-session-incarnation-writer.md`](plugin-session-incarnation-writer.md) — Incarnation writer source: mint before declaring, rotate before a reset's first effect, end after the deletion commit, floor-gated admission before any namespace opens
- [`plugin-session-incarnation-reader.md`](plugin-session-incarnation-reader.md) — Schema-1 incarnation namespace reader with the writer disabled: closed record, exclusive ownership and startup refusal
- [`plugin-session-incarnation-design.md`](plugin-session-incarnation-design.md) — Design (unimplemented) for a Machine-minted durable Session incarnation, its reader-first floor, carriage and acceptance evidence
- [`history/plugin-refactor-status-2026-10-05.md`](history/plugin-refactor-status-2026-10-05.md) — Dated per-exit status against production receipts, corrected historical Web recovery and the dependency order for durable Session incarnation
- [`plugin-session-worktree-containment.md`](plugin-session-worktree-containment.md) — Preparation refuses linked checkouts and escaping selections before mutating reused branches
- [`plugin-session-cleanup-root.md`](plugin-session-cleanup-root.md) — Terminal cleanup retains the original directory handle and retires after observed root replacement
- [`plugin-session-cleanup-markers.md`](plugin-session-cleanup-markers.md) — Directory-relative regular-file marker probes, FIFO refusal and 8 KiB tag bounds
- [`plugin-session-cleanup-continuation.md`](plugin-session-cleanup-continuation.md) — Advisory durable nomination of a deleted Session's original root so a restarted writer-admitted Machine finishes cleanup with a fresh scan
- [`plugin-session-cleanup-targets.md`](plugin-session-cleanup-targets.md) — Bounded retained target handles, replacement/marker refusal and Linux content anchoring
- [`desktop-efficiency-redesign.md`](desktop-efficiency-redesign.md) — Desktop information density and interaction contract
- [`desktop-code-review.md`](desktop-code-review.md) — Proposal: Desktop Code Review as a keyboard-first work-pane view (`␣V` group, read-only Vim buffer, CodeMirror split diff, MUI composition, device-local view state)
- [`ux-principles.md`](ux-principles.md) — Core efficiency contract: bottom controls on Mobile, visible keyboard commands on Desktop, state continuity and rendered acceptance
- [`ui-continuity.md`](ui-continuity.md) — Uninterrupted UI contract: always responsive, progressive and never blank, stable layout, no flicker, natural pace; loading timeline, motion timing and field signals
- [`specs/ui/design.md`](../specs/ui/design.md) — Matrix's part of the Columbus design standard: brand, default theme values, layouts, notice rules and the visual test
- [`design-primitives.md`](design-primitives.md) — Matrix-level vs Provider-level component architecture, design tokens, and standalone Storybook 11 CSF 4 workbench (`storybook/`)
- [`design-system-spec.md`](design-system-spec.md) — Normative Desktop typography, icon and geometry tokens, shared loading patterns, and UI layer guardrails
- [`explore-transcript-design.md`](explore-transcript-design.md) — Explore's read-only transcript projection
- [`mobile-spatial-presentation.md`](mobile-spatial-presentation.md) — Jank-free drawers, pager, transcript, CodeMirror, iPhone PWA status material, iPad standalone chrome, and iOS compositor contract
- [`offline-first-sync.md`](offline-first-sync.md) — Offline-first design: local replica boot, prioritized hydration, one sync status, outbox classes, conflict catalog and required server changes
- [`sessions-folders.md`](sessions-folders.md) — Sessions folders: atomic creation, inherited session/Zed defaults, searchable project tree, scoped batch deletion, CLI and keyboard UX
- [`undo-history.md`](undo-history.md) — 3 s notices, device-local Undo history with Can undo/Undone/Unavailable states, 24-hour TTL and entry points
- [`ios-simulator.md`](ios-simulator.md) — Local iOS Simulator bridge and verification workflow
- [`machine-plugin-membership.md`](machine-plugin-membership.md) — Service-side declaration of which Plugins a Machine runs, and why a declared Machine has no client lifecycle actions
- [`machine-component-convergence.md`](machine-component-convergence.md) — Continuous convergence of signed automatic Machine components: authority, drain, backoff and reported state
- [`machine-operations.md`](machine-operations.md) — Machine operations, including Provider installation and Service-auth replica convergence
- [`plugin-packages.md`](plugin-packages.md) — Package, typed UI, authentication/Transcript presentation, and release contract for independently released, Machine-scoped Provider packages
- [`provider-auth-sync-coordination.md`](provider-auth-sync-coordination.md) — Bounded same-generation reconciliation on one authenticated connection, cancellation and late-receipt fencing

### Plugin platform notes

- [`machine-plugin-operation-receipts.md`](machine-plugin-operation-receipts.md) — Machine-owned Plugin uninstall receipts
- [`plugin-browser-buffer-destinations.md`](plugin-browser-buffer-destinations.md) — Browser-owned navigation destinations
- [`plugin-browser-buffer-navigation.md`](plugin-browser-buffer-navigation.md) — Browser-owned navigation continuation
- [`plugin-browser-buffer-sync.md`](plugin-browser-buffer-sync.md) — Browser-owned Code synchronization
- [`plugin-buffer-cleanup-surface.md`](plugin-buffer-cleanup-surface.md) — Core Code cleanup in Settings
- [`plugin-code-connected-conformance.md`](plugin-code-connected-conformance.md) — Connected core Code buffer acceptance
- [`third-party.md`](third-party.md) — Third-party upstream pins and owned delta series: develop, review, upgrade (upstream first) and build
- [`plugin-code-read-authority.md`](plugin-code-read-authority.md) — Buffered Code read authority
- [`plugin-content-bound-reads.md`](plugin-content-bound-reads.md) — Reads conditional on displayed content
- [`plugin-continuation-finalization.md`](plugin-continuation-finalization.md) — Core Code continuation finalization
- [`plugin-generation-migration.md`](plugin-generation-migration.md) — Broken Plugin generation migration preparation
- [`plugin-install-connected-conformance.md`](plugin-install-connected-conformance.md) — Connected installation acceptance
- [`plugin-install-continuation.md`](plugin-install-continuation.md) — Core-owned install and upgrade attempts
- [`plugin-install-journal.md`](plugin-install-journal.md) — Durable core installation attempts
- [`plugin-local-root-identity.md`](plugin-local-root-identity.md) — Controller-owned identity for locally executed reads
- [`plugin-machine-buffer-navigation.md`](plugin-machine-buffer-navigation.md) — Machine-owned navigation continuation
- [`plugin-machine-buffer-sync.md`](plugin-machine-buffer-sync.md) — Machine-owned buffer synchronization
- [`plugin-machine-install-attempts.md`](plugin-machine-install-attempts.md) — Machine installation attempts
- [`plugin-machine-workspace-identity.md`](plugin-machine-workspace-identity.md) — Machine-owned Workspace root identity
- [`plugin-native-acquisition-budgets.md`](plugin-native-acquisition-budgets.md) — Private native acquisition lifetime budgets
- [`plugin-native-buffer-coordinates.md`](plugin-native-buffer-coordinates.md) — Native coordinates without replacing buffer owners
- [`plugin-native-close-confirmation.md`](plugin-native-close-confirmation.md) — Original-peer native close confirmation
- [`plugin-native-input-bounds.md`](plugin-native-input-bounds.md) — Private native input budgets
- [`plugin-native-navigation-budgets.md`](plugin-native-navigation-budgets.md) — Private whole-query navigation budgets
- [`plugin-native-open-once.md`](plugin-native-open-once.md) — Single-use native buffer acquisition
- [`plugin-native-reload-bounds.md`](plugin-native-reload-bounds.md) — Private native reload input bounds
- [`plugin-native-remote-edits.md`](plugin-native-remote-edits.md) — Private native remote-edit admission
- [`plugin-native-replacement-budgets.md`](plugin-native-replacement-budgets.md) — Private native sync/reload replacement budgets
- [`plugin-native-snapshot-lifetimes.md`](plugin-native-snapshot-lifetimes.md) — Private native text-snapshot lifetimes
- [`plugin-native-text-reads.md`](plugin-native-text-reads.md) — Complete text from an original native buffer
- [`plugin-operation-journal.md`](plugin-operation-journal.md) — Plugin uninstall: Service operation journal
- [`plugin-owned-navigation.md`](plugin-owned-navigation.md) — Owned native navigation candidate
- [`plugin-product-permission-lifetimes.md`](plugin-product-permission-lifetimes.md) — Core product permission lifetimes
- [`plugin-release-leases.md`](plugin-release-leases.md) — Core verified release observations
- [`plugin-review-owned-consumer.md`](plugin-review-owned-consumer.md) — Content-owned Review source consumer
- [`plugin-review-owned-destinations.md`](plugin-review-owned-destinations.md) — Review-owned navigation destination reader
- [`plugin-review-owned-diff.md`](plugin-review-owned-diff.md) — Content-owned working diff reads
- [`plugin-runtime-bindings.md`](plugin-runtime-bindings.md) — Connection-scoped runtime bindings
- [`plugin-service-buffer-navigation.md`](plugin-service-buffer-navigation.md) — Service-owned navigation continuation
- [`plugin-service-buffer-sync.md`](plugin-service-buffer-sync.md) — Service-owned buffer synchronization
- [`plugin-session-lifecycle-fence.md`](plugin-session-lifecycle-fence.md) — Machine Session declaration/deletion fence
- [`plugin-session-read-routes.md`](plugin-session-read-routes.md) — Session read routes
- [`plugin-session-root-observations.md`](plugin-session-root-observations.md) — Machine-owned Session filesystem observations
- [`plugin-session-snapshot-placement.md`](plugin-session-snapshot-placement.md) — Session launch declarations and worker snapshots
- [`plugin-sync-budget-outcomes.md`](plugin-sync-budget-outcomes.md) — Original-operation synchronization budget outcomes
- [`plugin-workspace-configuration-identity.md`](plugin-workspace-configuration-identity.md) — Workspace identity across accepted configuration changes
- [`plugin-workspace-read-scopes.md`](plugin-workspace-read-scopes.md) — Continuous Workspace read scopes

### Telemetry notes

- [`client-opentelemetry.md`](client-opentelemetry.md) — Client OpenTelemetry
- [`vela-ui-evals.md`](vela-ui-evals.md) — Read-only Vela UI performance plans and deterministic checks
- [`vela-server-evals.md`](vela-server-evals.md) — Server journal signals, local OTLP schema gaps and offline Vela replay
- [`frontend-performance-budgets.md`](frontend-performance-budgets.md) — Canonical frontend performance budget pointers and machine-readable PERF-CI inventory
- [`machine-telemetry-writer-preflight.md`](machine-telemetry-writer-preflight.md) — Machine telemetry writer-policy preflight
- [`resolved-telemetry-ports.md`](resolved-telemetry-ports.md) — Finite live telemetry resolution
- [`telemetry-background-policy.md`](telemetry-background-policy.md) — Explicit managed background export policy
- [`telemetry-background-startup-conformance.md`](telemetry-background-startup-conformance.md) — Managed background startup conformance
- [`telemetry-binding-journal.md`](telemetry-binding-journal.md) — Durable telemetry binding reader bridge
- [`telemetry-binding-surface.md`](telemetry-binding-surface.md) — Core telemetry binding confirmation
- [`telemetry-binding-transactions.md`](telemetry-binding-transactions.md) — Finite Machine telemetry binding transactions
- [`telemetry-binding-wire.md`](telemetry-binding-wire.md) — Finite cross-site telemetry binding protocol
- [`telemetry-connected-conformance.md`](telemetry-connected-conformance.md) — Connected immutable telemetry conformance
- [`telemetry-execution-leases.md`](telemetry-execution-leases.md) — Telemetry attempt ownership
- [`telemetry-machine-recovery-surface.md`](telemetry-machine-recovery-surface.md) — Core Machine recovery confirmation surface
- [`telemetry-managed-attempts.md`](telemetry-managed-attempts.md) — Managed telemetry: one bounded OTLP attempt
- [`telemetry-plugins.md`](telemetry-plugins.md) — Telemetry backends
- [`telemetry-policy-preflight.md`](telemetry-policy-preflight.md) — Telemetry startup policy preflight
- [`telemetry-reader-conformance.md`](telemetry-reader-conformance.md) — Populated telemetry reader conformance
- [`telemetry-recovery-audit-discovery.md`](telemetry-recovery-audit-discovery.md) — Durable Machine recovery audit discovery
- [`telemetry-resolution-surface.md`](telemetry-resolution-surface.md) — Core telemetry resolution confirmation
- [`telemetry-service-coordination.md`](telemetry-service-coordination.md) — Service telemetry binding coordination and reader floor
- [`telemetry-victoria-conformance.md`](telemetry-victoria-conformance.md) — Historical Victoria database conformance (retired harness)
- [`telemetry-writer-admission.md`](telemetry-writer-admission.md) — Per-target telemetry writer admission
- [`telemetry-writer-conformance.md`](telemetry-writer-conformance.md) — Immutable telemetry writer-policy conformance

### Product and runtime notes

- [`atomic-idb-outboxes.md`](atomic-idb-outboxes.md) — Atomic outbox and persistence lifetime pointers with historical release evidence
- [`branding-and-app-icons.md`](branding-and-app-icons.md) — Matrix brand and app icons
- [`catalog-reader-bridge.md`](catalog-reader-bridge.md) — Pre-cutover Catalog reader bridge
- [`claude-stream-recovery.md`](claude-stream-recovery.md) — Recovering after a partial Claude response
- [`codex-durable-resume.md`](codex-durable-resume.md) — Codex restore and durable media
- [`core-security-ownership.md`](core-security-ownership.md) — CoreSecurity namespace ownership
- [`core-web-plugin-host.md`](core-web-plugin-host.md) — Core-owned Web Plugin presentation
- [`native-projects.md`](native-projects.md) — Native projects and AI placement
- [`owned-component-scopes.md`](owned-component-scopes.md) — Canonical process-local resource ownership and state-sync consumer pointers
- [`owned-idb-connections.md`](owned-idb-connections.md) — Canonical IndexedDB connection lease and owner-disposal pointers
- [`pending-disclosure-performance.md`](pending-disclosure-performance.md) — Pending panel disclosure during live updates
- [`provider-credential-observation.md`](provider-credential-observation.md) — Provider credential observation
- [`provider-management-ownership.md`](provider-management-ownership.md) — Core-owned Provider sign-in and confirmation
- [`provider-ui-ownership.md`](provider-ui-ownership.md) — Provider UI authoring and core-owned execution
- [`remote-pr-review.md`](remote-pr-review.md) — Session remote pull request review
- [`transcript-streaming-turn-boundary.md`](transcript-streaming-turn-boundary.md) — Streaming carets belong to the current turn
- [`workspace-extensions.md`](workspace-extensions.md) — Workspace extensions

### Historical records

- [`history/pluginization-handoff.md`](history/pluginization-handoff.md) — Pluginization handoff ledger from the September core extraction (moved from the repository root; finished work)

### Release records

Release, acceptance and measurement records of a deployment belong to that
deployment's own repository. These dependency audits stay because the Codex
Plugin's guide links them.

- [`releases/agent-runtimes-2026-11-22.md`](releases/agent-runtimes-2026-11-22.md) — Claude Code, Codex, Grok and agy runtime upgrades
- [`releases/codex-0169-2026-11-18.md`](releases/codex-0169-2026-11-18.md) — Native Codex 0.169.1 and the GPT-6.2 presets
- [`releases/codex-runtime-2026-11-17.md`](releases/codex-runtime-2026-11-17.md) — Codex ACP 2.7.0 with native Codex 0.166.0

### Integrations

- [`cardea-operations.md`](cardea-operations.md) — Human-reviewed exact Plugin
  installation through the shared Cardea CLI/SDK and Matrix-owned authority
- [`cardea-device-login.md`](cardea-device-login.md) — Native Cardea broker login,
  silent credential renewal, independent device keys, and revocation boundaries
- [`product-cli.md`](product-cli.md) — One-year device login and the `session`,
  `api` and `send` commands that reach every Web UI capability from the CLI
- [`matrix-memory.md`](matrix-memory.md) — Explicit Zion enrollment, shared recall/capture, and native memory cutover

- [`usage-execution.md`](usage-execution.md) — Shared quota budgets, per-account cache and loading, durable Machine selection, and Provider retirement

- [`integrations/zed.md`](integrations/zed.md) — Optional stdio ACP bridge for Zed External Agents
- [`architecture/14-zed-code-provider.md`](architecture/14-zed-code-provider.md) — Optional isolated Zed-backed code-intelligence adapter

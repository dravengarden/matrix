# Phase 2 remaining execution plan

> **Historical Phase 2 implementation and remaining owner-gated acceptance tracker.** Current normative requirements: [req-cw7b09](../specs/domains/code-workspace/workspaces-and-artifacts.md#req-cw7b09-attested-colocated-in-place-mode-is-explicit), [req-a8k2pn](../specs/domains/accounts/provider-accounts-and-isolation.md#req-a8k2pn-per-account-machine-admission), [req-7n6f2k](../specs/domains/execution/worker-and-machine-lifecycle.md#req-7n6f2k-observed-serialized-account-admission-cannot-downgrade-silently), [req-2e2834](../specs/domains/execution/worker-and-machine-lifecycle.md#req-2e2834-native-background-activity-is-an-independent-retention-pin). The retained plan below records historical design/task evidence and outstanding acceptance work; historical defaults and task instructions are not a second normative contract. No new activation or acceptance is asserted.

Status: implemented, revision 4 (2026-12-05). All five tasks are integrated on `task/acp-upgrade-and-native-bg` at `f9d2c9c08` (merged with `origin/main`; foreground `check-compact` exit 0). See [Outcome](#outcome). Parent design: [phase2-antigravity-direct-tasks-acpv2-plan.md](phase2-antigravity-direct-tasks-acpv2-plan.md) (Rev 4 + §3.8 amendment). Reviews: round 1 `call-e39541f89ecce7c02c872274` (11 findings), round 2 `call-17a2a127054deda657e35c8c` (11 findings), round 3 `call-8b9afeeb651b01fca2177518` (6 findings), all Gemini 4 Neon Extra `needs-attention`; round 3 was the last allowed round and its findings were fixed without another review; dispositions are at the end. Where this plan and the parent disagree, the parent's safety rules win and the executor stops.

## Goal

Finish the Phase 2 work that the §3.8 single-account amendment allows locally, with `direct-native` still refused at launch, so that only owner-gated acceptance and the supervisor implementation remain:

- Colocated binding: Machine worktree preparation and attestation, Controller recovery and publication (§3.4).
- Serialized single-account admission in the Machine broker for every credential-owning operation (§3.8).
- Antigravity Provider enforcement for `direct-native` only: permission handling, plan-mode refusal, hook-configuration validation, deny set, child refusal, start-correlated pins (§3.3, §3.5, §3.6).
- ACP worker plumbing for direct-native pins and observed task rows (§3.6).
- A decision-ready design for the Linux `[R3-3]` supervisor (§3.2.2) with the host-privilege choice left to the owner.

## Non-goals

- **No behaviour change for Antigravity remote modes.** Owner decision 2026-12-05: `split-execution` and `managed-read-only` are frozen; nothing in this plan changes their tools, prompts, hooks or tests, and Studio accounts keep concurrent admission.
- Enabling `direct-native`, adding any `--provider-runtime-machine` value, changing Studio placement, concurrency or `agy` version.
- Capability-gated help/MCP demotion (§3.7.2): deferred to the owner's pending unified "Provider × run mode native capability" plan, designed and reviewed together with the `code` surface changes.
- Darwin Gates 2 and 4 (§4.2, §4.4): deferred. They change the tracked `plugin-sdk`/`provider-sdk` components and every plugin's closure while Gates 1 and 5 are blocked on accounts.
- Repeated `--provider-runtime-machine` validation (§3.7.1): deferred to the admission change that adds the first new value.
- Live canaries needing a dedicated or disposable account: P4 signed-in 1.5.22, A1–A5, Darwin Gates 1 and 5.
- Implementing the supervisor, a read-only plan-mode worker process, or Tier A/B separately confined children.
- Pushing, merging to `origin/main`, building releases, or activating anything on any host.

## Baseline

- Repository: Matrix (`harness-cli project path cowboy`), branch `task/acp-upgrade-and-native-bg`. `BASE` is the commit that adds this revision; the dispatcher passes its full SHA. `BASE` already merges `origin/main` `1f2ab4890`.
- Each executor works in its own Matrix worktree created from the SHA the dispatcher names, commits there and reports the SHA plus a per-decision followed/deviated list. The dispatcher integrates into `task/acp-upgrade-and-native-bg`.
- Parent §0.2 rules apply: foreground `nix develop -c just check-compact` (never a Matrix `background: true` command), start `nix develop -c just warm` in the background first, iterate with `just test-rust-filter` / `just test-postgres`, never ad-hoc `cargo test -p`.
- Line references below are approximate starting points as of `BASE`; the named symbol is authoritative.

## Global decisions

D1. **`direct-native` stays refused.** `launch.mjs` keeps refusing `--cowboy-execution-mode=direct-native`; no Controller path creates a `ColocatedPendingV1` outside tests; no signed `direct-native` profile is added to `plugins/antigravity/provider.json`; no production path marks an account serialized. New code is reached by tests that construct these states explicitly.

D2. **Protocol gating.** Each new Machine command/event or reply field gets a named `*_PROTOCOL_VERSION` constant in `components/wire/src/machine_protocol.rs` (template: protocol-56 `PurgeNativeConversation` and its gate test), with `MACHINE_PROTOCOL_VERSION` bumped to the highest new constant and the exhaustive `minimum_protocol` match in `components/wire/src/machine_command_protocol.rs` updated. New payload types live in submodules (`components/wire/src/machine_protocol/{colocated.rs,account_admission.rs}`); `machine_protocol.rs` gets only variants and re-exports. Machine-side dispatch is `components/machine/src/machine_cli.rs::handle_machine_command`; Controller-side exhaustive matches are `src/machine_control/{site.rs,reply.rs}`. The Controller never sends a gated command to a Machine below its version and reports typed `capability_unavailable` with no fallback.

D3. **Unknown means retained.** Uncertain spawn, exit, commit or transport results retain ownership, reservation or pin and are retried under the same operation/request ID. Nothing converts unknown into success, release or deletion.

D4. **Releases and maintenance boundary.** `components/registry.json` tracks Provider runtime packages and the Rust `plugin-sdk`/`provider-sdk` crates. Only t3 changes a tracked component (`components/provider-runtime/packages/antigravity-acp/**`); it appends exactly one release following parent §0.2.4 and commit `6ad67aaa2`. t1, t2, t4 must not edit `components/plugin-sdk/**`, `components/provider-sdk/**` or `plugins/**`; if one would need to, it stops. Changes under `components/wire/src` (already true since `2abafe832`) make `retained-worker-interface-compatible` false, so any future Machine release needs the full `.#matrix-machine-release` maintenance boundary; that is owner-gated.

D5. **Structure ratchet.** Never raise `tools/structure-baseline.json`. Before editing a file or function listed there, check its headroom with `nix develop -c just structure-check`; put new logic in a new submodule and add only call sites; when a capped function (for example `command_login.rs::handle`, `command_provider_auth.rs::handle`, `Broker::spawn_worker`, `handle_core_command`) needs a new branch, extract a helper first. Known capped files on the touched paths include `components/wire/src/machine_protocol.rs` (about 15 lines of headroom, shared by t1 and t2), `components/store/src/store.rs`, `components/store/src/store/sqlite.rs`, `components/machine/src/machine_broker.rs`, `components/machine/src/machine_cli.rs`, `src/core.rs`, `src/acp.rs`, `components/server/src/server.rs`.

D6. **Migrations.** Store schema changes add new forward migrations for PostgreSQL (`migrations/0113_*.sql`) and SQLite (`migrations/sqlite/0088_*.sql`) and register their checksums in `src/migration_policy.rs`. Never modify existing migrations (including `0112`/`0087`). Readers tolerate the column being NULL.

D7. **Errors and tests.** New refusals use typed snake_case codes listed per task, added to existing error enums. Store changes are tested on both backends (`just test-postgres` for PostgreSQL). Concurrency scenarios use deterministic harnesses (fake units, `tokio::time::pause`, injected clocks), never sleeps.

D8. **Docs.** Each task updates the docs it owns, adds new pages to `docs/INDEX.md`, and runs `nix develop -c just docs-index-check`. Tasks do not edit the parent plan or this plan.

## Tasks

### t1 — Colocated workspace preparation, attestation, recovery and publication (§3.4)

```text
id: t1
goal: A ColocatedPendingV1 row (created only by tests) is driven to a finalized ColocatedBindingV1 through a new
      gated Machine command that prepares and attests an isolated session worktree; the Controller resumes pending
      rows on Controller start and Machine reconnect, persists known failures race-free, publishes cwd + binding +
      Code incarnation atomically, makes queued dispatch wait, and refuses launch/revival of both phases.
owns: components/wire/src/machine_protocol.rs (variants only), components/wire/src/machine_protocol/colocated.rs (new),
      components/wire/src/machine_command_protocol.rs, components/wire/src/execution_environment/**,
      components/machine/src/colocated_workspace.rs (new), components/machine/src/lib.rs (pub mod only),
      components/machine/src/machine_cli.rs (handle_machine_command arm only),
      src/machine_control/colocated.rs (new), src/machine_control/{site.rs,reply.rs}, src/machine_control.rs (mod line),
      src/core/colocated_publication.rs (new) + call sites in src/core.rs,
      src/supervisor.rs and src/supervisor/session_lifecycle.rs (colocated interception before
        require_runtime_launch / require_native_readmission),
      components/server-runtime/src/server/colocated_preparation.rs (new),
      call sites in components/server-runtime/src/server.rs, components/server-runtime/src/server/{machine_connection.rs,
        session_trash.rs,session_api.rs,client_commands.rs,background_jobs/dispatch.rs},
      components/server/src/server.rs (startup registration call site),
      components/store/src/model.rs, components/store/src/store/{colocated_binding.rs,colocated_binding/tests.rs,
        session_metadata.rs}, components/store/src/store/colocated_recovery.rs (new; PG+SQLite queries),
      components/store/src/store.rs and store/sqlite.rs (forwarders only),
      components/store/src/session_workspace/colocated.rs (new) + components/store/src/session_workspace.rs
        (mod line, visibility, and the create-path helper extraction only),
      migrations/0113_session_colocated_failure.sql, migrations/sqlite/0088_session_colocated_failure.sql,
      src/migration_policy.rs, docs/execution-environments.md
depends_on: []
context: parent §3.4; components/wire/src/execution_environment/colocated.rs; components/store/src/store/colocated_binding.rs
      (+ tests: Finalized/Superseded/GenerationChanged/Trashed/Gone);
      components/store/src/session_workspace.rs `prepare` (~212), `reuse_existing` (~610-648), WorktreeRoots::for_source;
      machine_cli.rs ~2834-2860 (configured-workspace allowlist), handle_machine_command (~2552-2629);
      server-runtime machine_connection.rs spawn_machine_reconnect_sync (~1272); components/server/src/server.rs ~386
      (startup recovery registration); src/core.rs ~3498-3536 (CodeIncarnation publication);
      components/store/src/model.rs ~811-861 (require_runtime_launch → ExecutionBinding::for_runtime rejects colocated);
      src/supervisor.rs ~427,498,1048-1050 and src/supervisor/session_lifecycle.rs ~87 (launch/readmission entry points);
      session_trash.rs restore (~137-153); client_commands.rs retry_turn_command (~1477).
decided:
  - Wire: MachineCommand::PrepareColocatedWorkspace { request_id, pending: ColocatedPendingV1 };
    MachineEvent::ColocatedWorkspacePrepared { request_id, preparation_id, session_id, outcome } with
    outcome = Prepared { workspace: WorkspaceLocation, worktree_incarnation: String }
            | Refused { code } where code ∈ { workspace_not_configured, shared_root, foreign_worktree,
              cwd_overlaps_source, source_not_canonical, worktree_conflict, io_error }.
    Gate: COLOCATED_WORKSPACE_PROTOCOL_VERSION (D2).
  - Machine preparation runs entirely inside ONE new store entry point,
    session_workspace::colocated::prepare_colocated(...) (new module components/store/src/session_workspace/colocated.rs;
    session_workspace.rs gets only the `mod` line and, if needed, a pub(super) visibility change or an extracted
    helper per D5). It acquires the existing private per-session lock (`.locks/<session_id>`) once and holds it for
    steps 1-4; it never calls the public `prepare` (which takes the same lock) and never runs `reuse_existing`:
    1. Source must be a configured Machine workspace (workspace_not_configured) and
       canonicalize(pending.source_path) == pending.source_path exactly (source_not_canonical).
    2. If the destination <worktree root>/<session_id> exists: it must be a real directory, not a symlink;
       `git rev-parse --show-toplevel` must equal its canonical path and `--git-common-dir` must be the source repo
       (else foreign_worktree); resolve relative_path and apply the cwd_overlaps_source rule. Then: marker
       `<git-dir>/cowboy-colocated.json` with the same preparation_id → return the stored Prepared; another
       preparation_id → worktree_conflict; no marker → only if the current branch is cowboy/<session_id> and the
       tree is clean, write a marker and return Prepared, else worktree_conflict.
    3. Otherwise create a fresh worktree with the same internals prepare uses for creation (remote default-branch
       fetch, WorktreeRoots routing, cowboy/<session_id> branch) via a shared helper extracted from prepare's
       create path; a non-isolated result → shared_root; errors → io_error. Apply cwd_overlaps_source.
    4. Marker: atomic write (tmp + rename + dir fsync) of
       { "schema": 1, "session_id", "preparation_id", "worktree_incarnation" }; incarnation = 128-bit random hex.
       The lock is released only after the marker is durable.
  - Failure persistence: column sessions.colocated_failure (nullable JSON { preparation_id, code, at_ms }) via D6.
    set_colocated_failure runs under the same row lock as prepare_colocated_binding and only writes if the row's
    binding is still the pending record with that preparation_id. prepare_colocated_binding sets
    colocated_failure = NULL when it finalizes. Explicit Retry (client_commands::retry_turn_command, before
    prepare_session), Reload and Send clear the failure and invoke the driver with a fresh request_id.
  - Driver (server-runtime colocated_preparation.rs): read durable row → Finalized/Superseded: publish, done;
    Trashed: pause; Gone: drop; pending without failure: check Machine protocol (D2), send command, then
    Store::prepare_colocated_binding with the candidate. Refused or GenerationChanged → set_colocated_failure.
    Transport loss or uncertain commit → re-read the row before resending with the same request_id.
  - Recovery: Store query pending_colocated_sessions(machine_id: Option<&str>, after_session_id, limit = 32),
    keyset-paginated, both backends, excluding rows with colocated_failure, deleted rows and trashed rows; sessions in
    status Exited are included. Controller start (registered next to existing startup recovery) loops with
    machine_id = None and runs each row whose Machine is connected; spawn_machine_reconnect_sync loops for that Machine.
  - Launch/revival: intercept colocated bindings (either phase) at every launch/readmission entry point BEFORE
    require_runtime_launch / require_native_readmission and return colocated_admission_unavailable (D1).
    require_runtime_launch itself is unchanged. background_jobs/dispatch.rs leaves prompts queued while the binding
    is pending (no error).
  - Publication: one Hub publication carrying cwd, binding and a new CodeIncarnation, under the closure fence used by
    permanent deletion; it never calls require_runtime_launch.
  - Restore: inside session_trash::restore, after the store restore succeeds, tokio::spawn one task over
    restored.sessions (including folder-restored sessions) that awaits the Hub store barrier and then runs the
    driver for each colocated session. The function signature and its callers stay unchanged.
verify: nix develop -c just test-rust-filter colocated; nix develop -c just test-postgres;
        nix develop -c just structure-check; nix develop -c just docs-index-check;
        foreground nix develop -c just check-compact
stop_only_if: the Machine crate cannot depend on the store crate's session_workspace module (report the
              dependency edge).
executor: codex/sol-6-2-medium — owner choice.
```

### t2 — Serialized single-account admission (§3.8)

```text
id: t2
goal: For an account marked serialized on the Machine, every credential-owning operation of any mode for that
      (provider, account) — worker launch, usage, reset, login, logout — goes through one durable reservation;
      contention returns a typed busy inside that operation's real reply; logout and explicit owner stop are
      stop-and-confirm without lock inversion; reservations survive broker restart until whole-tree exit of the
      exact holder is confirmed; the holder is queryable and stoppable whatever its kind. Unmarked accounts (all of
      production today) keep current behaviour.
owns: components/machine/src/account_admission.rs (new) + account_admission/{policy.rs,store.rs,reconcile.rs,stop.rs,
        tests.rs} (new), components/machine/src/lib.rs (pub mod only),
      call sites (helpers extracted per D5) in components/machine/src/{machine_broker.rs,machine_cli.rs,
        machine_cli/command_login.rs,machine_cli/command_provider_auth.rs,machine_plugins/native_usage/named_native.rs,
        machine_broker/recycle.rs,machine_broker/account_unit.rs}
        and the native login/logout modules (native_login.rs, native_logout.rs),
      components/wire/src/machine_protocol/native_usage.rs, src/machine_control/native_reset.rs,
      components/store/src/store/serialized_requirements.rs (new; PG+SQLite), store.rs/sqlite.rs forwarders,
      migrations/0114_serialized_account_requirements.sql, migrations/sqlite/0089_serialized_account_requirements.sql,
      src/migration_policy.rs,
      components/wire/src/machine_protocol.rs (variants only), components/wire/src/machine_protocol/account_admission.rs
        (new), components/wire/src/machine_command_protocol.rs, components/wire/src/runtime_wire.rs (CommandAck error
        detail only),
      src/machine_control/{site.rs,reply.rs}, src/remote_runtime.rs, src/supervisor.rs (call sites),
      components/server-runtime/src/server/{machine_connection.rs,managed_calls/**,subagents/**} (busy surfacing and
        capability checks, call sites only), components/server-accounts/** except browser/**,
      docs/architecture/04-providers.md (Antigravity admission section)
depends_on: [t1]   (dispatcher passes the integration SHA described under Execution order)
context: parent §3.8 paragraphs 3–4; src/cgroup/containment.rs; systemd_exit::confirm_replaced_unit,
      TransientUnitGuard, DirectUsageUnitRecord, reconcile_direct_usage_unit; Machine auth store session-account-stops/
      (pattern for durable intent files); Broker::ensure_session (~2025) and session_lifecycle_gate;
      account_fence_gates (held across awaits in command_login.rs ~188); native_observation_guard (native_logout.rs ~15,
      named_native.rs ~137); account_quiesced_sessions, direct_worker_trees. Real replies: workers via
      CoreCommand::{EnsureSession,RecoverExecutionSession,ReadmitAccountSession} → runtime_wire::Frame::CommandAck;
      CollectNativeUsage / ConsumeNativeReset → MachineEvent::PluginHostResponse; BeginNativeLogin →
      MachineEvent::CommandResult / LoginState; NativeLogout → MachineEvent::NativeLogoutObserved.
decided:
  - Policy: per (provider, account_id). AdmissionPolicy::Serialized iff the Machine auth store contains
    `account-admissions/policy/<key>.json` { schema:1, provider, account_id, serialized: true }; otherwise Concurrent.
    key = sha256(provider "\0" account_id). No production writer creates policy files (D1); tests do. No provider-sdk
    or manifest change. MachineHello gains an additive `serialized_accounts: Vec<{provider, account_id}>` field
    (serde default empty) listing the policy files, read by the Controller latch below.
  - Coverage: every credential-owning entry point (worker launch in any execution mode, usage, reset, login, logout)
    calls admission. If the account is Serialized, it must acquire the reservation; if Concurrent, admission is a
    no-op. Competing managed calls, split sessions and Tier B starts on a serialized account therefore get busy.
  - Reservation file: `account-admissions/<key>.json`
    { schema:1, provider, account_id, operation_id, fence:u64 (monotonic per key, persisted), holder_kind:
      worker|usage|login|logout, session_id?, launch_id?, request_id?, boot_id, containment: ContainmentIdentity?,
      systemd_unit?, state: reserved|spawned|stopping }. Atomic write + dir fsync before spawn.
  - Locks: per-key admission fence is a short critical section that only reads/writes the reservation record. It is
    always acquired before session_lifecycle_gate, account_fence_gates, native_observation_guard, auth state and the
    launch journal, and it is never held across any await on those locks, a stop, or a wait. Stop-and-confirm:
    (a) under the fence set state=stopping and bump fence, release the fence; (b) stop the holder and confirm
    whole-tree exit (containment `populated 0` for direct children; systemd_exit confirmation for transient units;
    reconcile_direct_usage_unit for usage); (c) re-take the fence and release the record only if the fence still
    matches. A worker launch already holding session_lifecycle_gate must have reserved before taking it.
  - Busy: AccountBusy { provider, account_id, holder_kind, operation_id } is an additive field
    `#[serde(default, skip_serializing_if = "Option::is_none")] busy: Option<AccountBusy>` on the real replies:
    runtime_wire::Frame::CommandAck (workers), PluginHostResponse with started=false (usage/reset),
    CommandResult and LoginState (login), NativeLogoutObserved (logout); propagated through
    src/machine_control/reply.rs Reply::PluginHost and Reply::NativeLogout. Gate
    SERIALIZED_ACCOUNT_ADMISSION_PROTOCOL_VERSION (D2). Add "account_busy" to PRE_START_RESET_REFUSALS and to
    native_usage_error_code in components/wire/src/machine_protocol/native_usage.rs so a busy reset is classified as
    unsent (never a possibly-spent reset) and usage reports account_busy, not native_usage_unavailable. Usage never
    preempts. Waiters always resolve.
  - Worker replacement: in machine_broker/recycle.rs reset_session_inner (used by RecoverExecutionSession and
    reset-StopSession), before taking account_fence_gates, mark the session's own reservation as replacing (same
    operation, bumped fence); force_recycle_failed_start must confirm predecessor whole-tree exit; then advance the
    reservation to the replacement launch before ensure_session_in_lifecycle, which recognises a reservation already
    held by the same session+fence and does not report self-busy. ReadmitAccountSession (machine_broker/account_unit.rs)
    acquires admission the same way as EnsureSession.
  - Holder query and stop: MachineCommand::QueryAccountAdmission { request_id, provider, account_id } → holder view;
    MachineCommand::StopAccountAdmission { request_id, provider, account_id, operation_id } runs stop-and-confirm for
    any holder kind (worker: session stop; login: cancel + tree-exit confirmation; usage: reconcile_direct_usage_unit;
    logout: wait for its own confirmation). Explicit owner session stop and logout use the same routine.
  - Replacement worker inherits a reservation only after the predecessor's confirmed whole-tree exit.
  - Restart reconciliation: boot_id differs → release (proven reboot); exact holder confirmed exited → release;
    otherwise keep (D3) and retry confirmation in the background.
  - Fencing: every step compares the stored fence; a cancelled or stale operation cannot advance or spawn.
  - Controller latch: the Controller persists serialized requirements per (machine_id, provider, account_id) in a
    new Store table `serialized_account_requirements` (forward migrations 0114 PG / 0089 SQLite per D6, created after
    t1's 0113/0088; checksums registered). A row is inserted when a capable Machine's hello first reports the account
    as serialized (or by tests). Rows are removed only by an explicit Store call (no production caller in this plan).
    Whenever a latched Machine connects below SERIALIZED_ACCOUNT_ADMISSION_PROTOCOL_VERSION, or stops reporting a
    latched account as serialized, the Controller refuses sessions, managed calls, usage, reset, login and logout for
    that (machine, provider, account) with broker_capability_missing (checked in src/remote_runtime.rs,
    src/supervisor.rs, machine_connection.rs and server-accounts). Surface AccountBusy as retryable account_busy in
    sessions, managed calls and Tier B.
  - Deterministic scenarios: simultaneous claimants; cancel between reserve and spawn; broker restart in each state;
    unresolved exit; surviving background work; logout while pinned; reboot (boot_id change); a Concurrent account
    unaffected; worker launch vs logout on the same account without deadlock (lock-order test); replacement via
    reset_session_inner without self-busy; busy reset classified as unsent; Controller latch refusing after a
    Machine reconnects with an older protocol or without the account in serialized_accounts.
verify: nix develop -c just test-rust-filter account_admission; nix develop -c just test-rust-filter machine_broker;
        nix develop -c just structure-check; nix develop -c just docs-index-check;
        foreground nix develop -c just check-compact
stop_only_if: a holder kind has no whole-tree exit evidence on Linux (name it and the code path); a needed change
              would touch provider-sdk, plugin-sdk or plugins/** (D4).
executor: codex/sol-6-2-medium — owner choice. Concurrency-heavy: the dispatcher reviews this result closely.
```

### t3 — Antigravity Provider enforcement for direct-native only (§3.3, §3.5, §3.6, P1–P3)

```text
id: t3
goal: When the proxy runs in direct-native (constructed by tests; launch still refuses it): hooks never rewrite
      arguments and always route write/edit/run through an owner permission prompt; each permission request is
      answered at most once and only for the current mode generation; plan mode refuses mutating native tools with no
      prompt via a live, fail-closed mode file; any writable→plan switch is refused; hook configuration is validated
      before native tools are enabled; the orchestration/communication set is denied; children needing separate
      confinement are refused; a worker pin is announced before execution and never released by the proxy.
      split-execution and managed-read-only behaviour and tests are unchanged.
owns: components/provider-runtime/packages/antigravity-acp/** — new logic in new modules direct-native-policy.mjs,
        direct-native-mode-file.mjs, direct-native-pins.mjs (+ tests); call sites only in proxy.mjs, launch.mjs,
        hook.mjs, subagents.mjs,
      plugins/antigravity/relay/src/hook.rs (+ a new direct_native.rs module there; direct-native branch only),
      components/provider-runtime/{lock.json,package.json}, components/registry.json,
      components/worker-registry-input.json, plugins/*/plugin.json, plugins/*/provider.json (version bumps only),
      docs/antigravity-real-accounts-design.md (direct-native enforcement section)
depends_on: []
context: parent §3.3, §3.5, §3.6; docs/experiments/antigravity-1.5.22-native-preflight.md (P1 unparseable hook config
      fails open; P2 PreToolUse precedes the ACP permission request, overwrite executes while the permission shows the
      original, manage_task gets no permission request; P3 Stop executionNum is always 0, daemons run while fullyIdle,
      cancel/disconnect emit no Stop); hook.mjs ~99-116 and ~201-212, relay hook.rs ~54 and ~235-244 (stateless,
      stdin + env); launch.mjs ~1024 and ~1100-1143 (mode parsing, checkPolicy, agy-hook shim, env);
      proxy.mjs requestedMode (~826-840), beginModeSwitch, allows (~3543), auto-approve (~3587-3602),
      forwardAgentPermission/workerPermissions with stripStanding (~1243), cancelled reply shape (~2507-2511),
      session/load replay (~3828); subagents.mjs (Tier A creation); commit 6ad67aaa2 (release pattern).
decided:
  - Mode guard: every new rule is behind mode === "direct-native"; tests for other modes pass unmodified.
  - Live mode source for the stateless hooks: the proxy atomically writes `<private runtime dir>/direct-native-mode.json`
    { schema:1, mode: "writable"|"plan", generation } (tmp + rename) whenever the effective mode changes, before
    acknowledging it. Its path is passed to agy via env at spawn. Both hooks read it on every call; missing,
    unreadable or unparseable → treat as plan (fail closed). The proxy writes "plan" before agy starts and keeps it
    through startup, session/new, session/load, session/resume, beginModeReopen and beginModeSwitch. It writes
    "writable" only when hook validation has passed AND the session's effectiveMode is confirmed unrestricted
    (isUnrestrictedMode); it writes "plan" again before acknowledging any transition whose effectiveMode becomes
    plan, switching or undefined.
  - Hook evaluation in direct-native (both hook.mjs and the relay) is a fail-closed allowlist, in this order:
    malformed or oversized stdin, or missing toolCall.name → deny; the explicit rules below; otherwise allow only
    the read-only native set read_file, update_steps, ask_question, search_web and mcp_matrix_* tools;
    read_url_content and view_content_chunk keep the existing COWBOY_URL_FETCH_CONFINED + webUrlArguments check
    unchanged; every other tool (unknown or future) → deny unknown_tool_denied. proxy.mjs::allows mirrors the same
    set for direct-native.
  - Hook decisions in direct-native:
    write_file, edit_file, run_command → in writable: `force_ask` with no overwrite (so agy always sends an ACP
    permission request whose input is the executed input); in plan: deny plan_mode_refused.
    manage_task → excluded from the orchestration deny set; allow read actions only (the exact action names are
    taken from the agy 1.5.22 tool schema in the repo's preflight fixtures; if not determinable, deny all
    manage_task with manage_task_mutation_denied); mutating actions denied manage_task_mutation_denied; in plan all
    mutating actions denied plan_mode_refused.
    invoke_subagent, define_subagent, manage_subagents, send_message, swarm, run_workflow, schedule and every other
    tool in the remote-mode orchestration/browser deny lists except manage_task → deny builtin_orchestration_disabled.
    Never emit an argument overwrite.
  - Permissions: in direct-native the proxy never auto-approves native tools; each ACP session/request_permission is
    forwarded to the owner through forwardAgentPermission/workerPermissions with stripStanding: true (no
    allow_always). The proxy records { requestId, modeGeneration } and answers each request once; if modeGeneration
    changed before the owner answered, it replies { outcome: { outcome: "cancelled" } } and logs
    mode_generation_stale; duplicate answers are ignored.
  - Mode switches: gate on requestedMode(method, params) so both session/set_mode and session/set_config_option
    (configId "mode") are covered. writable→plan returns ACP error mode_switch_requires_confinement without
    beginModeSwitch and without bumping the generation. Accepted switches bump the generation, rewrite the mode file
    first, and cancel pending permission requests.
  - Hook validation (P1), after the agy-hook shim and env exist: parse the generated hooks.json, then run the hook
    under the real direct-native env (a) with the mode file absent on invoke_subagent → must deny
    builtin_orchestration_disabled, and (b) with a temporary plan mode file on write_file → must deny
    plan_mode_refused. Any failure → ACP startup error hook_configuration_invalid, exit 64. Other modes' checkPolicy
    unchanged.
  - Children: pure function childConfinement({write, mcp}) → {fs: writable|read_only_separate,
    mcp: full|read_only_filtered|disabled} per parent §3.5; in direct-native, subagents.mjs refuses any child needing
    read_only_separate with child_confinement_unavailable before creating work.
  - Pins: in direct-native emit ACP ext notification `_cowboy/direct_native_activity` { sessionId, state: "active" }
    (a) before forwarding each session/prompt, and (b) for quiet auto-resume: when an agy session/update with kind in
    { agent_message_chunk, agent_thought_chunk, tool_call, tool_call_update, plan } arrives while no session/prompt,
    session/load, session/resume or session/new is in flight for that session. Metadata kinds
    (available_commands_update, config_option_update, current_mode_update, session_info_update, usage_update) and
    replay during load/resume never pin. The proxy never emits a release; Stop callbacks do not affect pins.
  - Release: exactly one component release (D4).
verify: nix develop -c just provider-antigravity-check; nix develop -c just provider-runtime-scripts;
        nix develop -c just antigravity-remote-relay; nix develop -c just plugin-check;
        nix develop -c just structure-check; nix develop -c just docs-index-check;
        foreground nix develop -c just check-compact
stop_only_if: an existing non-direct-native test fails and the fix would change remote-mode behaviour.
executor: codex/sol-6-2-medium — owner choice.
```

### t4 — ACP worker plumbing for direct-native pins and observed rows (§3.6)

```text
id: t4
goal: The ACP worker turns `_cowboy/direct_native_activity` from a direct-native Antigravity session into an
      unsynchronized worker pin for that session that blocks hibernation until worker stop/reap, the pin reaches the
      Controller through both local and remote sinks, and stored DirectNativeObserved task rows are projected honestly.
owns: src/acp_direct_native.rs (new), src/acp_v1_connection.rs (notification registration),
      src/acp.rs (ClientState field + call sites only), src/acp_background_pins.rs, src/agent_sink.rs,
      src/worker/remote_sink.rs, components/server-runtime/src/server/session_tasks.rs,
      components/server-runtime/src/server/session_tasks/projection.rs, docs/background-tasks.md
depends_on: []   (the notification shape is fixed in t3's decisions; t4 tests send it directly)
context: parent §3.6; src/acp_v1_connection.rs ~38-46 (ClaudeSdkMessageNotification registration — Antigravity stays
      on ACP v1); src/acp.rs ClientState construction (~2775-2840, ~3159-3191) and Claude background_tasks_changed
      handling (~3590); src/provider/mod.rs LaunchSpec (~27-33); src/acp_background_pins.rs (~74-190);
      AgentSink::set_worker_background_pins (src/agent_sink.rs ~125) vs src/worker/remote_sink.rs ~571;
      components/wire/src/worker_task.rs Source::DirectNativeObserved; projection.rs ~231-252.
decided:
  - ClientState gains direct_native: bool, derived at construction from spec.id == "antigravity" and spec.args
    containing exactly `--cowboy-execution-mode=direct-native`. Notifications from other sessions are ignored and
    logged once per session.
  - On the notification, set that session's pin entry to unsynchronized (None) with source DirectNativeObserved.
    Only worker stop/reap clears it (owner "reconciliation" = stopping the session); no new endpoint.
  - Every AgentSink implementation forwards Option<u32> pins unchanged (fix the local sink dropping None).
  - t4 does not emit task rows. Projection for stored DirectNativeObserved rows: stop_capability "none",
    output_capability "none"; when settled without task-specific exit evidence, outcome_detail
    "ended (exit status unknown)" and reporting_freshness "unreported". Other sources unchanged.
  - Tests: notification pins; non-direct-native ignored; delayed old notification racing a new turn and hibernation
    admission keeps the pin; local and remote sinks both deliver None.
verify: nix develop -c just test-rust-filter background_pins; nix develop -c just test-rust-filter session_tasks;
        nix develop -c just test-rust-filter direct_native; nix develop -c just structure-check;
        nix develop -c just docs-index-check; foreground nix develop -c just check-compact
stop_only_if: spec.args is not available where ClientState is built (report the call path).
executor: codex/sol-6-2-medium — owner choice.
```

### t5 — Linux `[R3-3]` supervisor design (§3.2.2), docs only

```text
id: t5
goal: A design document that lets the owner choose the host-privilege mechanism and a reviewer approve the rest:
      separate identities, protected policy and credentials, role-appropriate workspace mounts, closed IPC/process
      boundaries, verified egress, the read-only plan-mode worker transition (§3.3) and separately confined Tier A/B
      children (§3.5), plus an evidence plan for A1/A2 marking what can be proven without a dedicated account.
owns: docs/antigravity-linux-supervisor-design.md (new), docs/INDEX.md (one link)
depends_on: []
context: parent §3.0–§3.5; docs/antigravity-real-accounts-design.md (~90-112: why same-user confinement failed on Workshop
      Landlock ABI 7 / Studio ABI 8; ~454-463: [R3-3]); docs/architecture/04-providers.md ~177 (retirement of
      cowboy-account-sandbox in 0.2.44); docs/host-isolation-design.md; src/cgroup/containment.rs;
      components/machine/src/background_commands/init.rs.
decided:
  - Do not pre-select a mechanism. Compare at least: (a) system-manager transient units started through a narrow
    privileged helper (polkit rule or dedicated root service) with fixed per-account users or DynamicUser;
    (b) unprivileged user namespaces (bubblewrap) plus a network namespace with a userspace egress proxy;
    (c) Option 2B-style mediation without native tools. For each, a table of which [R3-3] guarantees it meets on
    Workshop, Studio and Attic kernels (Landlock ABI, cgroup BPF egress, mount isolation, UID separation, signal and
    abstract-socket isolation), its cost, and the NixOS changes it needs.
  - End with an explicit "Owner decision required" section; recommend one option with reasons but do not treat it as
    chosen. List open questions instead of guessing.
verify: nix develop -c just docs-index-check
stop_only_if: never.
executor: codex/sol-6-2-medium — owner choice.
```

## Execution order and integration

1. Start t1, t3, t4 and t5 in parallel from `BASE`. Their `owns` sets are disjoint.
2. The dispatcher merges accepted results onto `task/acp-upgrade-and-native-bg` in the order t5, t3, t4, t1 and runs foreground `check-compact` on the result. That merged head is the integration SHA for t2.
3. Start t2 from that integration SHA. Merge it, rerun foreground `check-compact`, and update the parent plan's status.

## Still owner-gated after this plan

P4 signed-in `agy 1.5.22` evidence; A1–A5 canaries; Darwin Gates 1, 2, 4, 5; choosing and implementing the supervisor mechanism (after t5); read-only plan-mode worker and Tier A/B separately confined children (after the supervisor); a production writer for serialized-account policy; the unified Provider × run-mode capability plan (including §3.7.2); enabling `direct-native`; any runtime-machine flag; the Studio 1.5.22 upgrade; the full Machine maintenance release needed after `components/wire` changes; push/merge to `origin/main`, releases and activation.

## Review disposition

Round 1 (`call-e39541f89ecce7c02c872274`): all 11 findings were addressed in revision 2; round 2 found residual defects in #1, #2, #3, #5, #6, #7, #8 and #11, all covered by the round 2 items below.

Round 2 (`call-17a2a127054deda657e35c8c`):

| # | Severity | Disposition |
| --- | --- | --- |
| 1 | critical | Fixed. Policy is per (provider, account_id) from a Machine-local policy file; every credential-owning operation of any mode checks admission; unmarked accounts unchanged. |
| 2 | critical | Fixed. Proxy-owned atomic mode file read by both hooks, fail-closed to plan; startup probe uses invoke_subagent and a temporary plan file. |
| 3 | high | Fixed. requestedMode covers set_mode and set_config_option; no auto-approve; stripStanding; force_ask with no overwrite; stale answers use the ACP cancelled outcome; argsDigest dropped. |
| 4 | high | Fixed. Real reply types named; wire submodule, machine_command_protocol.rs, lib.rs, Controller and server-runtime call sites added to t2. |
| 5 | high | Fixed. Fence is a short critical section ordered before session_lifecycle_gate and native_observation_guard and never held across awaits or stops; StopAccountAdmission covers every holder kind. |
| 6 | high | Fixed. acp_v1_connection.rs, agent_sink.rs and remote_sink.rs added; ClientState derives direct_native from LaunchSpec args; reconciliation is session stop; t4 does not emit rows. |
| 7 | high | Fixed. Quiet auto-resume pins only on execution update kinds with no prompt/load/resume/new in flight. |
| 8 | high | Fixed. Restore spawns inside session_trash::restore over restored.sessions; Retry clears failure before prepare_session; interception before require_runtime_launch at every entry point; paths corrected. |
| 9 | high | Fixed. Existing destinations inspected before prepare; failure write guarded by preparation_id under the row lock and cleared on finalize; recovery query takes Option machine_id and excludes deleted/trashed rows. |
| 10 | medium | Fixed. manage_task excluded from the orchestration deny set; subagents.mjs added. |
| 11 | medium | Fixed. D5 lists real capped files and requires wire submodules; D6 adds 0113/0088 and checksum registration without folding. |

Round 3 (`call-8b9afeeb651b01fca2177518`; round-2 items #3, #5–#8, #10, #11 confirmed resolved):

| # | Severity | Disposition |
| --- | --- | --- |
| 1 | critical | Fixed. One locked store entry point `session_workspace::colocated::prepare_colocated` holds the per-session lock for steps 1-4 and never calls `prepare`/`reuse_existing`; existing destinations check symlink, toplevel, common-dir and cwd overlap. |
| 2 | critical | Fixed. Controller-side latch table `serialized_account_requirements` (0114/0089) fails closed when a latched Machine downgrades or stops reporting the account. |
| 3 | high | Fixed. Mode file stays plan until hook validation passed and effectiveMode is confirmed unrestricted; reverts to plan before any restricted/switching state is acknowledged. |
| 4 | high | Fixed. Direct-native hooks are a fail-closed allowlist with the existing URL-fetch confinement check; unknown tools denied; `allows` mirrors it. |
| 5 | high | Fixed. Additive `busy` field on every real reply; `account_busy` added to the reset pre-start refusals and usage error codes; files added to t2. |
| 6 | high | Fixed. `recycle.rs` and `account_unit.rs` owned by t2 with an explicit reservation handoff in `reset_session_inner`. |

## Outcome

| Task | Commits | Review |
| --- | --- | --- |
| t1 | `56048ac66`, fixes `243f0254a` | `call-5905920d36291d4c116d1536` (7 findings, all fixed) |
| t2 | `26f0032ef`, fixes `722e63684` | `call-1f173f5b8b6f79d9b585c33f` (10 findings, all fixed); confirmation `call-5a6c96f4349cc672da996ff4` approve |
| t3 | `1dea7195c`, fixes `b543d3b16` | `call-901d3823b0ee45f4e38455a7` (3 findings, all fixed) |
| t4 | `1caa3c89b` | none (routine) |
| t5 | `1de940a97` | owner decision pending |

Deviations recorded by executors: t1 adds a `colocated_request_id` column (0113/0088) so retry request IDs survive restarts; t2 extends ownership to the plugin process runner so serialized usage and reset collectors run under fail-closed containment (Concurrent accounts keep the legacy runner), and some late sidecar claims take the short record mutex under existing guards; t3 denies all `manage_task` calls in direct-native because the fixtures lack its action schema; t4 places the direct-native flag in the ACP activity state.

After merging `origin/main`, Machine protocol numbers are 64 (main's managed preflight), 65 background progress, 66 colocated workspaces, 67 serialized account admission; the merged component release is `3.189.0`.

# Antigravity Prompt Cache & Delegation Optimization Plan

**Date:** 2026-12-08
**Base commit:** `3c8f288ce2b7a70ec7b449e65e574070608ada07` (`origin/main`)
**Target repository:** `matrix` (`projects/matrix`)
**Design review:** Incorporated all 4 findings from Opus High design review (`call-nqfsas03`).

## 1. Background & Empirical Motivation

Clean 14-day Workshop telemetry (2026-11-25 through 2026-12-06, excluding the 2026-12-07/08 upstream Google `gemini-4-neon` backend cache-replica incident), 30-day `turn_cache_facts`, and all 117 local Workshop `agy` transcripts show three high-leverage local/architectural sources of avoidable uncached input tokens on Antigravity:

1. **Split-execution `native_resume` prefix invalidation (`projection.mjs`)**
   - Across the clean 14-day window, `native_resume` turns averaged **420k uncached tokens/turn** vs **169k/turn** for non-resume turns (`47.06M` uncached across 112 resume turns).
   - `proxy.mjs` invokes `runtime.projection(targetCwd)` on every `session/new`, `session/load`, and `session/resume` and sends the result as `_meta.antigravity.systemPrompt.append`.
   - `projection.mjs` embeds live `Git branch: ...` and up to 200 lines of live `Git status --short` directly into that static system prompt. Any file edit, stage, commit, or branch switch mutates the system prompt on the next resume (and between Round 1 and Round 2 of a continued managed review), causing 100% prefix cache invalidation even at 0.5–5 minute idle gaps.
2. **Delegated/spawned cold prefix bloat (`direct-native-runtime.mjs` + missing signed `executor_v1` profile)**
   - Step-1 cross-session prefix cache reuse across all 117 Workshop `agy` conversations is **0/117 (0%)**; optimization must focus on shortening the cold prefix and preserving single-thread prefix stability rather than cross-spawn prefix sharing.
   - Workshop direct-native step-1 cold prefix median is **29,259 tokens** (27k–33k on `origin=api` spawns, accounting for ~81% of total uncached tokens on short 2–4 step spawns).
   - `direct-native-runtime.mjs` unconditionally loads ambient local MCP configs (`~/.claude.json`, `~/.gemini/config/mcp_config.json`, `~/.gemini/antigravity-cli/mcp_config.json`, `<cwd>/.mcp.json`). On Workshop, `~/.claude.json` mounts `chrome-devtools-draven` (**30 tools, 24,608 bytes ≈ 6,152 tokens**) into every single Antigravity session, including unattended delegated executors that never drive Chrome.
   - Unlike Codex (which uses signed `runtime.delegation_profiles.executor_v1`), Antigravity delegations currently launch with the interactive profile: they run prompt-time Zion `memory_recall` (up to 6,000 chars + up to 5s latency on Turn 1) and inject interactive `callGuidance` (plus split-execution `ROOT_DELEGATION` / `ROUTING_TAIL`) instructing the executor on `calls.start`/`review.start`/`mcp_matrix_Subagent` (contradicting `EXECUTOR_CONTRACT_V3`).
3. **Antigravity `context_rollover` default idle threshold (`120m` vs observed 60m cliff)**
   - `components/store/src/context_rollover.rs` sets both `default_idle_minutes("antigravity")` and `recommended_idle_minutes("antigravity")` to `Some(120)`.
   - 30-day `turn_cache_facts` (human turns, `input >= 80k`, excluding rollover/compaction) show median uncached input stays flat at **83k** (`30–45m`, n=37) and **81k** (`45–60m`, n=24), then jumps **4.1×** to **333k** (`60–90m`, n=20) and **313k** (`90–120m`, n=21). Clean 14-day `1–2h` non-renewed turns burned `12.99M` uncached tokens (`351k/turn` vs `244k/turn` with renewal). Live Workshop `user_preferences` already overrides `idle_minutes.antigravity` to `60`.

## 2. Goals & Non-Goals

### Goals
1. **Keep split-execution resume prefixes byte-stable across worktree edits** by removing mutable `Git branch` and `Git status --short` from `buildProjection` while preserving `Git repository root`, workspace readiness probing, and byte-for-byte `READINESS_PROBE` parity with `READINESS_SCRIPT`.
2. **Adopt Matrix's existing signed `delegation_profiles.executor_v1` contract for Antigravity** (both colocated direct-native and split-execution) **without modifying `components/wire/src/` or `cowboy-provider-sdk`** (preserving `retained-worker-interface-compatible == true` so resident-only Machine releases build cleanly with zero worker pin advance):
   - Extend Controller/Machine delegation launch wiring to Antigravity, gate creation-time `delegation_launch` pinning on the connected runtime Machine's negotiated protocol (`>= DELEGATION_LAUNCH_PROTOCOL_VERSION`, 12) so older Machines (e.g. Attic/Studio) cleanly omit `delegation_launch` instead of pinning an unstartable launch, and allow colocated Antigravity in `worker_launch.rs::validate_delegation_launch`.
   - Under `--cowboy-delegation-profile=executor-v1` in `agy-proxy`:
     - Skip ambient `nativeLocalMcpServers` discovery in direct-native mode (eliminating `chrome-devtools-draven` ~6.1k tokens and unused stdio subprocess startup while keeping explicit `prepareMcpBindings`, `matrix` control-plane MCP, and configured `zion` MCP tools).
     - Disable prompt-time Zion `memory_recall` in both direct-native and split-execution modes (preserving `observe` when configured).
     - Replace interactive `callGuidance` with a concise unattended `EXECUTOR_ROLE_PROMPT`, and in split-execution mode omit `ROOT_DELEGATION` and `ROUTING_TAIL` (and keep `workflowsEnabled = false`) so the system prompt contains no instructions contradicting `EXECUTOR_CONTRACT_V3`.
     - Preserve `~/AGENTS.md`, distinct `~/.gemini/GEMINI.md`, and `nativeSkills` for host invariant parity.
3. **Update Antigravity's default and recommended `context_rollover` idle threshold from `120` to `60` minutes** across store logic, API/preferences tests, and docs.
4. **Complete plugin manifest & schema-3 component release closure** (bumping `cowboy.provider-runtime`, `cowboy-antigravity-acp`, `cowboy-antigravity-launch`, affected `agent_provider` plugins, appending the next component release to `components/registry.json`, regenerating `components/worker-registry-input.json`, and documenting the release in `docs/plugin-components.md`), passing both `nix develop -c just check-compact` (exit `0`) and `nix build --dry-run .#matrix-machine-host-release .#matrix-machine-writer-host-release`.

### Non-Goals
- **No `components/wire/src/`, `components/provider-sdk/`, or `cowboy-workers` pin changes**: the pinned retained worker (`2e66fa443`) already implements `DELEGATION_LAUNCH_PROTOCOL_VERSION = 12`, `DelegationLaunchSpec`, `prepare_delegation`, and `select_colocated_profile`. Avoiding wire changes preserves `retained-worker-interface-compatible` and avoids draining/replacing live Workshop workers.
- **No cross-spawn prefix-sharing target**: step-1 cross-session cache hit rate is empirically 0/117; do not add cross-session prompt canonicalization hacks.
- **No changes to interactive (non-delegated) Antigravity sessions' local MCP loading**: interactive sessions keep `nativeLocalMcpServers` (`chrome-devtools-draven`, etc.) unchanged.
- **No Antigravity per-run override fields on `sessions.delegate`**: Antigravity uses `{ "profile": "executor_v1" }` (`codex: None`) under the existing `DelegationLaunchSpec` struct; `memory_recall` and `web_search` on `sessions.delegate` remain Codex-only in this phase.
- **No changes to `direct-native-policy.mjs` tool allow/deny rules** or `auth_generation` home directory reuse.
- **No live Workshop/Studio deployment during task execution**: deployment happens only after all waves are integrated and verified on the integration branch.

## 3. Architecture & Decisions

### D1. Split-Execution Resume Prefix Stability (`projection.mjs`)
- In `components/provider-runtime/packages/antigravity-acp/projection.mjs` (`buildProjection`):
  - Keep `READINESS_PROBE` **byte-for-byte identical** to `READINESS_SCRIPT` in `src/worker_execution/ledger.rs` (checked by `facade.test.mjs` and required for cross-version worker ledger admission).
  - Keep `parseGit(output)` exported with its `{ top, branch, status }` return shape unchanged for backward compatibility.
  - In `buildProjection`'s `environment` array:
    - When `git.top` is present, emit **only** `Git repository root: ${git.top}`. Omit `Git branch: ...` and `Git status --short (...)` / `Git status: clean` / `[truncated]`.
    - When `git.top` is absent, keep `Git: state unavailable (the probe's output was incomplete)` (if `incomplete`) or `Git: not a repository`.
  - Trade-off accepted: agents in split-execution mode run `git status` / `git branch` on demand when they need live git state, matching `direct-native` Antigravity (which already omits git branch/status from `systemPrompt.append`). In exchange, `systemPrompt.append` stays byte-identical across worktree edits on `session/load`, `session/resume`, and continued managed reviews (`managed-read-only` Round 1 → Round 2), and dirty worktrees no longer bloat the cold prompt by up to 200 status lines.

### D2. Signed Antigravity `delegation_profiles.executor_v1` Profile & Runtime Behavior
- **Signed manifest (`plugins/antigravity/provider.json`)**:
  - Declare `runtime.delegation_profiles.executor_v1`:
    ```json
    "delegation_profiles": {
      "executor_v1": {
        "arguments": [
          "acp",
          "--cowboy-execution-mode=split-execution",
          "--disable-telemetry",
          "--cowboy-delegation-profile=executor-v1"
        ]
      }
    }
    ```
  - Why `--cowboy-execution-mode=split-execution` is kept in `executor_v1.arguments`:
    - `src/worker/execution_launch.rs::select_colocated_profile` requires exactly one `--cowboy-execution-mode` argument equal to `--cowboy-execution-mode=split-execution` and swaps it in-place to `COWBOY_ANTIGRAVITY_COLOCATED_ARGUMENT` (`--cowboy-execution-mode=direct-native`) for finalized colocated bindings.
    - Thus one signed `executor_v1` argument list cleanly serves both split-execution runtimes (`--cowboy-execution-mode=split-execution --cowboy-delegation-profile=executor-v1`) and colocated Workshop/Attic runtimes (`--cowboy-execution-mode=direct-native --cowboy-delegation-profile=executor-v1`).
- **Launcher guard (`components/provider-runtime/packages/antigravity-launch/launch.sh`)**:
  - For `acp` invocations, `launch.sh` already forwards `"$@"` verbatim to `agy-proxy` (checking `--cowboy-execution-mode=direct-native` to permit descriptorless colocated launch).
  - For non-`acp` invocations (`launch.sh:57-64`), extend the refusal pattern to `--cowboy-managed-profile*|--cowboy-execution-mode*|--cowboy-delegation-profile*` (exit `64`).
- **Proxy CLI validation & behavior (`components/provider-runtime/packages/antigravity-acp/launch.mjs`)**:
  - Add exported strict parser `delegationProfile(args)`:
    - Filters `args` matching `arg === "--cowboy-delegation-profile" || arg.startsWith("--cowboy-delegation-profile=")`.
    - `0` matches → `undefined`.
    - `1` match equal to `"--cowboy-delegation-profile=executor-v1"` → `"executor-v1"`.
    - Any other count or value → throws `Error` (caught by `runProxy` startup validation and refused with exit status `64`).
  - Reject combining `delegationProfile` with `mode === "managed-read-only"` or `launchManaged === true` at `runProxy` startup (status `64`).
  - Inside `connectedRuntime` (split-execution), reject combining `delegationProfile` with `managed`, `subagentPolicy`, `swarmPolicy`, or `workflowAgentPolicy`.
  - Define shared constant `EXECUTOR_ROLE_PROMPT`:
    `"You are an unattended Matrix delegation executor. Do not start reviews (matrix review / review.start / calls.start), do not delegate new tasks, never run hidden codex exec / codex review / claude -p, and never ask the human or start logins or approval flows. Follow the initial brief and report STATUS and EVIDENCE."`
  - **Direct-native `executor-v1`** (`components/provider-runtime/packages/antigravity-acp/direct-native-runtime.mjs`):
    - Pass `delegationProfile` into `prepareNativeExtensions(...)`.
    - When `delegationProfile === "executor-v1"`:
      1. Skip `nativeLocalMcpServers(realHome, cwd)` (`servers` starts empty `[]`), removing ambient desktop MCP servers such as `chrome-devtools-draven`.
      2. Keep `prepareMcpBindings(...)` (explicit folder/session MCP bindings inherited by delegation parity), keep `controlPlane` (`matrix`/`cowboy` MCP server), and keep `relay.server` (`zion` MCP tools when `extensions.memory.enable_tools === true`).
      3. Pass `disableRecall: true` to `nativeMemory(...)`: compute `const enableRecall = !disableRecall && memory.enable_recall === true;`, return `null` when `!relay || !(enableRecall || memory.observe)`, and pass `enableRecall` to `ZionClient.open`.
      4. In `<cowboy_extensions>` guidance: replace interactive `callGuidance(...)` with `EXECUTOR_ROLE_PROMPT`. If `controlPlane` is absent while `executor` is true, still emit `<cowboy_extensions>\n${EXECUTOR_ROLE_PROMPT}\n</cowboy_extensions>`.
    - Keep `nativeRuntime.projection()` (`~/AGENTS.md`, distinct `~/.gemini/GEMINI.md`, `nativeSkills`, `extensions.guidance`) intact so executors keep host invariants and repo/host skills.
  - **Split-execution `executor-v1`** (`projection.mjs` + `launch.mjs` + `memory.mjs`):
    - In `projection.mjs`: extend `routingText({ urlFetchConfined = false, workflowsEnabled = false, executor = false })` and `buildProjection(..., { ..., executor = false })` so when `executor === true`, `routingText` omits `ROOT_DELEGATION` (`mcp_matrix_Subagent` delegation instructions) and `ROUTING_TAIL` (`calls.start`/`review.start`/`queue.submit` with `notify:true`) and keeps `workflowsEnabled = false`. This text is static across restarts and eliminates prompt contradictions with `EXECUTOR_CONTRACT_V3` and `EXECUTOR_ROLE_PROMPT`.
    - In `memory.mjs::openMemory(connection, summary, { home, cwd, disableRecall = false })`: compute `const enableRecall = !disableRecall && memory.enable_recall === true;`, return `null` when `!(enableRecall || memory.observe)`, and pass `enableRecall` to `ZionClient.open`.
    - In `launch.mjs::connectedRuntime`: pass `disableRecall: executor` to `openMemory`, pass `executor` into `projecting` / `buildProjection`, force `workflowsEnabled = false` when `executor` is true, and pass `{ executor }` to `extensionGuidance(readyExtensions, { executor })` so interactive `callGuidance` is replaced by `EXECUTOR_ROLE_PROMPT` (and `<cowboy_extensions>` is still emitted even if `readyExtensions` has no extra tools/notes).

### D3. Rust Controller & Machine Delegation Wiring (Zero Wire/SDK Changes)
- **Zero `components/wire/src/` and zero `components/provider-sdk/` edits**:
  - `DelegationRuntimeProfile::ExecutorV1` and `RuntimeContract.delegation_profiles` already exist in `cowboy-provider-sdk 3.9.0`, and `plugins/antigravity/provider.json` already declares `"sdk_version": "3.9.0"`.
  - `DELEGATION_LAUNCH_PROTOCOL_VERSION = 12` and `PROTOCOL_VERSION = 12` stay untouched in `components/wire/src/runtime_wire.rs`. The retained worker binary (`cowboy-workers @ 2e66fa443`) already accepts `--delegation-launch` for `antigravity` (`codex: None`) and runs `select_colocated_profile`.
  - Because `components/wire/src/` is untouched, `flake.nix`'s `retained-worker-interface-compatible` stays `true`, and `.#matrix-machine-host-release` + `.#matrix-machine-writer-host-release` build cleanly without advancing `cowboy-workers` or replacing live Workshop workers.
- **Creation-time Machine protocol check (`src/remote_runtime.rs`, `components/server-runtime/src/server/session_api/delegation_creation.rs`)**:
  - Add `pub fn protocol(&self) -> u16 { self.shared.protocol.load(Ordering::Acquire) }` on `RemoteRuntime` (`src/remote_runtime.rs`).
  - In `apply_agent_creation_settings` (`delegation_creation.rs`), compute:
    ```rust
    let runtime_supports_delegation = state
        .runtime_router
        .runtime(&target.machine_id)
        .is_none_or(|runtime| {
            runtime.protocol() >= crate::runtime_wire::DELEGATION_LAUNCH_PROTOCOL_VERSION
        });
    ```
    and pass `runtime_supports_delegation` into `apply_pinned_agent_settings` / `SessionDelegationTask::pinned_setting(package, runtime_supports_delegation)`.
  - When `runtime_supports_delegation` is `false` (any connected Machine speaking runtime protocol `< 12`, such as Attic or Studio before their Machine upgrade), `pinned_setting` cleanly omits `delegation_launch` (the same fallback as a legacy plugin package without `delegation_profiles`), preventing creation from pinning an unstartable `delegation_launch` even if a newer plugin package is installed on that Machine.
  - When `runtime_supports_delegation` is `true`, `pinned_setting` keeps its existing exact catalog check: fail closed if the catalog package is missing, persist `delegation_launch` if `package.manifest.runtime.delegation_profiles.contains_key(&launch.profile)`, and omit `delegation_launch` on legacy packages without `delegation_profiles`.
- **Machine broker launch validation (`components/machine/src/machine_broker/worker_launch.rs`)**:
  - In `validate_delegation_launch`:
    - Permit `binding.is_colocated()` **only** when `session.provider == "antigravity"`.
    - Continue rejecting `session.system`, `binding.managed().is_some()`, `binding.automation_run().is_some()`, `session.subagent_policy.is_some()`, `session.swarm_policy.is_some()`, `session.workflow_agent_policy.is_some()`, and any colocated binding on non-Antigravity providers.
    - Keep `launch.codex` strictly gated to `session.provider == "codex"`, and keep the installed-package `delegation_launch_arguments(launch.profile)?` check unchanged.
- **Agent API & creation-time pinning (`components/server-agent-api/src/server/agent_api/control/delegate.rs`, `components/server-runtime/src/server/session_api/delegation_creation.rs`, `components/server-runtime/src/agent_api/control.rs`)**:
  - In `Delegate::launch(&self, provider: &str)`:
    - For `provider == "antigravity"`: reject if `self.memory_recall.is_some() || self.web_search.is_some()` (same error message: `"memory_recall and web_search are only valid for codex"`), then return `Ok(Some(DelegationLaunchSpec { profile: DelegationRuntimeProfile::ExecutorV1, codex: None }))`.
    - For `provider == "codex"` and other providers: unchanged.
  - In `SessionDelegationTask::matches`:
    - Allow `(provider == "codex" || provider == "antigravity" || self.launch.is_none())` and verify `self.launch.as_ref().is_none_or(|launch| provider == "codex" || launch.codex.is_none())`.
  - In `apply_agent_creation_settings`:
    - Load `package` from `state.provider_catalog.package(...)` whenever `target.provider == "codex" || task.as_ref().is_some_and(|task| task.launch.is_some())`.
  - Existing fail-closed reload & fleet auto-update guard (`session_api::ensure_delegation_profile_supported`) and worker launcher (`src/worker.rs::prepare_worker_launch`, `src/provider/mod.rs::prepare_delegation`) are already provider-agnostic and require no production edits; add targeted tests in `src/worker/execution_launch.rs` (T2) and `src/provider/mod.rs` (T4).
  - Update `sessions.delegate` help text in `components/server-runtime/src/agent_api/control.rs`.

### D4. Antigravity `context_rollover` Threshold (`120m` → `60m`)
- In `components/store/src/context_rollover.rs`:
  - Set `default_idle_minutes("antigravity") => Some(60)` and `recommended_idle_minutes("antigravity") => Some(60)`.
  - Update module doc comment and inline comment to reflect the measured 60m uncached-input cliff (`45–60m` median 81k → `60–90m` median 333k).
- Update assertions in:
  - `components/store/src/context_rollover/tests.rs` (default/recommended `60`; adjust explicit override test value from `60` to `90` so it tests a value distinct from the new default).
  - `components/server-runtime/src/server/cache_metrics_api.rs`
  - `components/server-runtime/src/server/preferences.rs`
- Update `docs/context-rollover.md` (`antigravity: 60 minutes`).

### D5. Component Release Closure & Safe Rollout Sequence
- Editing `components/provider-runtime/packages/{antigravity-acp,antigravity-launch}` changes the `cowboy.provider-runtime` source digest tracked by `tools/check-plugin-components.ts` and `components/registry.json`.
- Wave 2 (`T4`) performs the exact schema-3 closure against freshly integrated `origin/main` (matching prior commits `5965d5e2e` and `2d3ef8813`), computing the **next available** versions from the rebased `main` rather than hardcoding version numbers:
  1. Bump `cowboy-antigravity-acp` and `cowboy-antigravity-launch` patch versions by `+1` and refresh their exact `ownedNodeIntegrity` / `ownedArchiveIntegrity` SHA-256 hashes in `components/provider-runtime/lock.json` and `plugins/antigravity/provider.json`.
  2. Bump `cowboy.provider-runtime` (`components/provider-runtime/package.json`) patch version by `+1`.
  3. Bump the 7 `agent_provider` plugins that depend on `cowboy.provider-runtime` (`antigravity`, `claude-code`, `claude-deepseek`, `codex-deepseek`, `codex`, `deepseek-harness`, `grok`) by `+1` patch in both `plugin.json` and `provider.json` (and update their `cowboy.provider-runtime` dependency pin in `plugin.json`).
  4. Append the next minor component release (`3.<next>.0`) to `components/registry.json`, regenerate `components/worker-registry-input.json` (`bun tools/worker-registry-input.ts`), and document the release in `docs/plugin-components.md`.
- **Production rollout sequence (post-integration, outside task execution)**:
  1. Upgrade Workshop's resident-only `matrix-machine-writer-host-release` (no live worker drain/replacement, updates `worker_launch.rs:948` on Workshop — the only existing protocol-12 colocated Machine) and deploy `matrix-controller-release`. Because `antigravity` `0.2.85` has no `delegation_profiles`, existing Antigravity delegations continue running seamlessly during binary rollout, and Attic/Studio (currently `< protocol 12`) automatically omit `delegation_launch` via D3's runtime-protocol check.
  2. Publish and converge the new `antigravity` plugin release once Workshop's resident-only Machine release is active. (When Attic/Studio later upgrade their Machine binaries to `>= protocol 12`, they receive the `worker_launch.rs:948` fix simultaneously with protocol 12.)

---

## 4. Orthogonal Delegation Tasks

### Wave 1 (Parallel — strictly disjoint `owns` sets)

#### Task `T1`: `rollover-threshold`
- **Wave**: 1
- **Executor**: `codex/sol-6-2-medium` (bounded threshold, doc, and unit test update)
- **Depends on**: none
- **Goal**: Change Antigravity's `context_rollover` `default_idle_minutes` and `recommended_idle_minutes` from `Some(120)` to `Some(60)`, updating doc comments, `docs/context-rollover.md`, and affected Rust unit tests.
- **Owns**:
  - `components/store/src/context_rollover.rs`
  - `components/store/src/context_rollover/tests.rs`
  - `components/server-runtime/src/server/cache_metrics_api.rs`
  - `components/server-runtime/src/server/preferences.rs`
  - `docs/context-rollover.md`
- **Context**: Section 3 D4 of this plan; `components/store/src/context_rollover.rs:11-85`.
- **Decided**:
  - Both `default_idle_minutes("antigravity")` and `recommended_idle_minutes("antigravity")` return `Some(60)`.
  - In `components/store/src/context_rollover/tests.rs`, update the explicit-override test (currently setting `idle_minutes.antigravity = 60` against a `120` default) to set `90` so explicit owner overrides remain meaningfully tested against the new `60` default.
  - Keep `DEFAULT_MIN_CONTEXT_TOKENS` (`80_000`) and all other providers unchanged.
- **Verify**:
  - `nix develop -c just test-rust-filter context_rollover`
  - `nix develop -c just test-rust-filter cache_metrics`
  - `nix develop -c just test-rust-filter preferences`
  - `nix develop -c just check-compact` (must exit `0`)
- **Stop only if**: an unexpected test outside `owns` hardcodes `120` for Antigravity rollover and fails `check-compact`.

#### Task `T2`: `rust-delegation-wiring`
- **Wave**: 1
- **Executor**: `codex/sol-6-2-max` (cross-crate Machine broker, Controller runtime-protocol check, Agent API, creation pinning, and worker colocated swap tests)
- **Depends on**: none
- **Goal**: Enable signed `DelegationRuntimeProfile::ExecutorV1` launch for Antigravity delegations (both colocated direct-native and split-execution) without touching `components/wire/src/` or `components/provider-sdk/`, gating creation-time `delegation_launch` pinning on the connected Machine's negotiated runtime protocol (`>= DELEGATION_LAUNCH_PROTOCOL_VERSION`) and adding full unit test coverage.
- **Owns**:
  - `src/remote_runtime.rs`
  - `components/machine/src/machine_broker/worker_launch.rs`
  - `components/server-agent-api/src/server/agent_api/control/delegate.rs`
  - `components/server-runtime/src/server/session_api/delegation_creation.rs`
  - `components/server-runtime/src/agent_api/control.rs`
  - `src/worker/execution_launch.rs`
- **Context**: Section 3 D3 of this plan; existing Codex delegation wiring in `3b5e5af05` and `1e0119b26`; `flake.nix:1147-1160` (`retained-worker-interface-compatible`); `tools/structure-baseline.json` line limits.
- **Decided**:
  - Do **NOT** modify `components/wire/src/`, `components/provider-sdk/`, `Cargo.toml`, `Cargo.lock`, or `plugins/antigravity/provider.json` (in-memory tests construct `ProviderPackage` from `plugins/antigravity/provider.json` and insert `DelegationRuntimeProfile::ExecutorV1` into `manifest.runtime.delegation_profiles`, matching `delegation_creation.rs:332` and `worker_launch.rs:1017`).
  - Add `pub fn protocol(&self) -> u16` on `RemoteRuntime` in `src/remote_runtime.rs` returning `self.shared.protocol.load(Ordering::Acquire)`.
  - In `worker_launch.rs::validate_delegation_launch`: accept `binding.is_colocated()` iff `session.provider == "antigravity"`, and reject `session.subagent_policy.is_some() || session.swarm_policy.is_some() || session.workflow_agent_policy.is_some()` alongside `session.system`, `binding.managed().is_some()`, and `binding.automation_run().is_some()`.
  - In `Delegate::launch("antigravity")` (`delegate.rs`): return `Ok(Some(DelegationLaunchSpec { profile: DelegationRuntimeProfile::ExecutorV1, codex: None }))` and continue rejecting `memory_recall` / `web_search` on non-Codex providers.
  - In `SessionDelegationTask::matches` (`delegation_creation.rs`): accept `"codex"` and `"antigravity"` with a `launch`, enforcing `launch.codex.is_none()` when `provider != "codex"`.
  - In `apply_agent_creation_settings` & `pinned_setting` (`delegation_creation.rs`):
    - Load `package` from `state.provider_catalog` whenever `target.provider == "codex" || task.as_ref().is_some_and(|t| t.launch.is_some())`.
    - Check `runtime_supports_delegation = state.runtime_router.runtime(&target.machine_id).is_none_or(|rt| rt.protocol() >= crate::runtime_wire::DELEGATION_LAUNCH_PROTOCOL_VERSION)`. When `false`, omit `delegation_launch` in `pinned_setting` (identical to a legacy package without `delegation_profiles`) so Machines speaking `< 12` never get an unstartable pinned `delegation_launch`.
  - Update `sessions.delegate` help text in `components/server-runtime/src/agent_api/control.rs`.
  - Add unit tests in `worker_launch.rs` (colocated Antigravity accepted with declared profile, rejected without profile, rejected for colocated non-Antigravity, rejected with child policies), `delegate.rs` (Antigravity `executor_v1` launch + `memory_recall`/`web_search` rejection), `delegation_creation.rs` (Antigravity supported package vs legacy package vs connected Machine protocol `< 12` vs `>= 12`), and `src/worker/execution_launch.rs` (proving `select_colocated_profile` swaps `--cowboy-execution-mode=split-execution` → `--cowboy-execution-mode=direct-native` while preserving `--cowboy-delegation-profile=executor-v1`).
- **Verify**:
  - `nix develop -c just test-rust-filter delegation`
  - `nix develop -c just test-rust-filter colocated`
  - `nix develop -c just check-compact` (must exit `0`)
  - `nix build --dry-run .#matrix-machine-host-release .#matrix-machine-writer-host-release` (proves `retained-worker-interface-compatible` remains `true`)
- **Stop only if**: an unexpected crate boundary or test outside `owns` blocks `check-compact`.

#### Task `T3`: `agy-runtime-cache-and-executor`
- **Wave**: 1
- **Executor**: `codex/sol-6-2-max` (touches split-execution projection, direct-native runtime, memory recall, proxy launch validation, launcher script, and Node test suites)
- **Depends on**: none
- **Goal**: Implement split-execution resume prefix stability in `projection.mjs` and full `--cowboy-delegation-profile=executor-v1` support across `antigravity-launch/launch.sh` and `antigravity-acp/{projection.mjs,launch.mjs,direct-native-runtime.mjs,memory.mjs}` with thorough unit tests and Biome formatting.
- **Owns**:
  - `components/provider-runtime/packages/antigravity-launch/launch.sh`
  - `components/provider-runtime/packages/antigravity-acp/projection.mjs`
  - `components/provider-runtime/packages/antigravity-acp/launch.mjs`
  - `components/provider-runtime/packages/antigravity-acp/direct-native-runtime.mjs`
  - `components/provider-runtime/packages/antigravity-acp/memory.mjs`
  - `components/provider-runtime/packages/antigravity-acp/facade.test.mjs`
  - `components/provider-runtime/packages/antigravity-acp/facade-forgotten.test.mjs`
  - `components/provider-runtime/packages/antigravity-acp/launch.test.mjs`
  - `components/provider-runtime/packages/antigravity-acp/direct-native-launch.test.mjs`
  - `components/provider-runtime/packages/antigravity-acp/direct-native.test.mjs`
  - `components/provider-runtime/packages/antigravity-acp/extensions.test.mjs`
- **Context**: Section 3 D1 and D2 of this plan; `plugins/codex/runtime/launch.mjs:164-170` for exact `EXECUTOR_ROLE_PROMPT` wording; `components/provider-runtime/packages/antigravity-acp/README.md`.
- **Decided**:
  - Do NOT edit `plugins/antigravity/provider.json`, `components/provider-runtime/lock.json`, `components/provider-runtime/package.json`, or `components/registry.json` (those belong strictly to Wave 2 `T4`).
  - Keep `READINESS_PROBE` byte-for-byte identical to `READINESS_SCRIPT` in `src/worker_execution/ledger.rs`.
  - In `projection.mjs::buildProjection`:
    - Emit `Git repository root: ${git.top}` when in a git repo and omit `Git branch:` and `Git status --short` / `Git status: clean` / `[truncated]`. Add a test proving byte-identical projection across branch/status mutations with the same `fence`.
    - Add `executor = false` option to `routingText` and `buildProjection`: when `executor === true`, omit `ROOT_DELEGATION` (`mcp_matrix_Subagent`) and `ROUTING_TAIL` (`calls.start` / `review.start` / `queue.submit` with `notify:true`) and force `workflowsEnabled = false`. Add a test asserting the split-execution executor projection does NOT contain `calls.start`, `review.start`, or `mcp_matrix_Subagent`.
  - Export `DELEGATION_PROFILE_FLAG = "--cowboy-delegation-profile=executor-v1"`, `EXECUTOR_ROLE_PROMPT`, and `delegationProfile(args)` in `launch.mjs` (strictly rejecting duplicate or unknown values and combinations with `managed-read-only` / `managed-profile` / `subagentPolicy` / `swarmPolicy` / `workflowAgentPolicy`).
  - In `direct-native-runtime.mjs::prepareNativeExtensions`: under `executor-v1`, skip `nativeLocalMcpServers(realHome, cwd)`, keep `prepareMcpBindings` + `controlPlane` + `zion` MCP tools (when `enable_tools === true`), pass `disableRecall: true` to `nativeMemory`, and replace `callGuidance` with `EXECUTOR_ROLE_PROMPT` (also emitting `<cowboy_extensions>\n${EXECUTOR_ROLE_PROMPT}\n</cowboy_extensions>` if `controlPlane` is absent). Keep `~/AGENTS.md`, distinct `~/.gemini/GEMINI.md`, and `nativeSkills` in `nativeRuntime.projection()`.
  - In `launch.mjs` + `memory.mjs` (split-execution): under `executor-v1`, pass `disableRecall: true` to `openMemory`, pass `executor: true` to `buildProjection` (forcing `workflowsEnabled = false`), and replace `callGuidance` with `EXECUTOR_ROLE_PROMPT` in `extensionGuidance`.
  - In `antigravity-launch/launch.sh`: reject `--cowboy-delegation-profile*` for non-`acp` invocations with exit `64` and add a test in `launch.test.mjs` exercising `launch.sh` directly.
- **Verify**:
  - `nix develop -c just provider-antigravity-check` (runs all `antigravity-acp/*.test.mjs` + Biome formatting check; must exit `0`).
  - Note: do NOT run `just check-compact` as a pass gate inside `T3`, because `T3` intentionally leaves `lock.json` / `provider.json` integrity pins and `components/registry.json` release closure for Wave 2 `T4`.
- **Stop only if**: an existing `antigravity-acp` test outside `owns` (e.g. `skills.test.mjs` or `proxy.test.mjs`) fails because of the projection or `extensionGuidance` changes.

### Wave 2 (After Wave 1 is merged onto the integration branch)

#### Task `T4`: `antigravity-manifest-and-closure`
- **Wave**: 2
- **Executor**: `codex/sol-6-2-medium` (mechanical manifest update, integrity pin refresh, schema-3 component release closure, and full verification)
- **Depends on**: `T1`, `T2`, `T3`
- **Goal**: Declare `runtime.delegation_profiles.executor_v1` in `plugins/antigravity/provider.json`, bump `cowboy-antigravity-acp` and `cowboy-antigravity-launch` with refreshed integrity pins, record the next component release in `components/registry.json` (bumping `cowboy.provider-runtime` and its 7 dependent `agent_provider` plugins relative to the freshly rebased `origin/main`), add manifest contract tests, and pass both `just check-compact` and the retained-worker host release dry-run.
- **Owns**:
  - `plugins/antigravity/provider.json`
  - `plugins/antigravity/plugin.json`
  - `plugins/claude-code/plugin.json`
  - `plugins/claude-code/provider.json`
  - `plugins/claude-deepseek/plugin.json`
  - `plugins/claude-deepseek/provider.json`
  - `plugins/codex-deepseek/plugin.json`
  - `plugins/codex-deepseek/provider.json`
  - `plugins/codex/plugin.json`
  - `plugins/codex/provider.json`
  - `plugins/deepseek-harness/plugin.json`
  - `plugins/deepseek-harness/provider.json`
  - `plugins/grok/plugin.json`
  - `plugins/grok/provider.json`
  - `components/provider-runtime/lock.json`
  - `components/provider-runtime/package.json`
  - `components/provider-runtime/packages/antigravity-acp/package.json`
  - `components/provider-runtime/packages/antigravity-acp/package-lock.json`
  - `components/registry.json`
  - `components/worker-registry-input.json`
  - `docs/plugin-components.md`
  - `src/provider/mod.rs`
  - `components/provider-runtime/packages/antigravity-acp/direct-native-launch.test.mjs`
- **Context**: Section 3 D2 and D5 of this plan; reference commits `5965d5e2e` (provider-runtime-only release closure) and `2d3ef8813` (docs + registry update); `components/provider-runtime/owned-sources.ts` and `tools/check-plugin-components.ts`.
- **Decided**:
  - Compute the next available patch/release versions from the freshly integrated `origin/main` (do not hardcode `3.209.0`, `1.3.77`, or `0.2.86` if `main` has advanced).
  - Add `runtime.delegation_profiles.executor_v1` to `plugins/antigravity/provider.json` with exact arguments `["acp", "--cowboy-execution-mode=split-execution", "--disable-telemetry", "--cowboy-delegation-profile=executor-v1"]`.
  - Add a manifest test in `direct-native-launch.test.mjs` verifying `plugins/antigravity/provider.json` declares `runtime.delegation_profiles.executor_v1` with the exact arguments and colocated alternate env, and a Rust test in `src/provider/mod.rs` verifying `plugins/antigravity/provider.json` resolves `DelegationRuntimeProfile::ExecutorV1` cleanly.
  - Bump `cowboy-antigravity-acp` and `cowboy-antigravity-launch` patch versions by `+1` and compute their exact SHA-256 integrity hashes via `ownedNodeIntegrity` / `ownedArchiveIntegrity` (AFTER all edits in `antigravity-acp/` and `antigravity-launch/` are finished).
  - Bump `cowboy.provider-runtime` (`components/provider-runtime/package.json`) and all 7 dependent `agent_provider` plugins (`antigravity`, `claude-code`, `claude-deepseek`, `codex-deepseek`, `codex`, `deepseek-harness`, `grok`) by `+1` patch, append the next component release to `components/registry.json` preserving all existing history, regenerate `components/worker-registry-input.json` via `bun tools/worker-registry-input.ts`, and document the release in `docs/plugin-components.md`.
- **Verify**:
  - `nix develop -c bun components/provider-runtime/check.ts`
  - `nix develop -c bun tools/check-plugin-components.ts`
  - `nix develop -c just check-compact` (must exit `0`)
  - `nix build --dry-run .#matrix-machine-host-release .#matrix-machine-writer-host-release` (must exit `0`, confirming `retained-worker-interface-compatible` stays `true`)
- **Stop only if**: `just check-compact` reports a failure in code owned by Wave 1 tasks (`T1`/`T2`/`T3`) that cannot be fixed within `T4`'s owned files.

## 5. Verification & Acceptance Criteria

1. All 4 tasks (`T1`–`T4`) integrated cleanly onto the integration branch (`codex/agy-cache-opt`) on top of latest `origin/main`.
2. `nix develop -c just check-compact` exits `0` on the final integrated commit.
3. `nix build --dry-run .#matrix-machine-host-release .#matrix-machine-writer-host-release` exits `0` (proving zero wire/SDK drift against the retained `cowboy-workers` pin).
4. Targeted checks confirm:
   - Split-execution `buildProjection` output is byte-identical across git branch and `git status --short` changes for the same session `fence`, and omits `calls.start`, `review.start`, and `mcp_matrix_Subagent` when `executor === true`.
   - Antigravity `executor-v1` direct-native launch omits ambient `~/.claude.json` / `~/.gemini/.../mcp_config.json` / `<cwd>/.mcp.json` servers, disables prompt-time `memory_recall`, and replaces `callGuidance` with `EXECUTOR_ROLE_PROMPT` while retaining explicit MCP bindings, `matrix` MCP, `zion` MCP tools, `~/AGENTS.md`, and `nativeSkills`.
   - Colocated Antigravity delegation passes `validate_delegation_launch`, `select_colocated_profile`, legacy-package omission, and connected Machine `< protocol 12` omission cleanly.
   - `default_idle_minutes("antigravity") == Some(60)` and `recommended_idle_minutes("antigravity") == Some(60)`.

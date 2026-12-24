# Antigravity Direct-Native Parity Plan (2026-12-06)

Decision-complete implementation plan for closing the remaining Antigravity
colocated `direct-native` gaps on Linux Machines (`workshop`, `attic`).

## Scope and Non-Goals

- **In scope**:
  - `t1`: Development environment forwarding, `realHome` cache/tool fallbacks,
    read-only staging of global `~/.gemini/config/{agents,rules,plugins}` into
    session `HOME/.gemini/config/`, and symlink-safe entrypoint check in
    `direct-native-memory-mcp.mjs`.
  - `t2`: Native tool card normalization in `presentDirectNativeToolCall`,
    releasing `_cowboy/direct_native_activity` pin to `"idle"` once tracked
    handles settle, and selecting `"auto"` (falling back to `"default"`) in
    `prepareDirectNativeModeSwitch` for the virtual full-access mode option.
  - `t3`: End-to-end colocated `colocated_v1` support for Cowboy-managed native
    MCP bindings (`mcp_bindings.rs`, `mcp_bindings/defaults.rs`,
    `mcp_bindings/launch.rs`, `delegate.rs`, `native_mcp`, `worker_launch.rs`,
    and worker launch/freeze validation).
  - `t4` (Wave 2, after Wave 1 integration): Writable-mode deny-list policy in
    `direct-native-policy.mjs` and `plugins/antigravity/relay/src/direct_native.rs`
    (blocking only headless browser tools and invalid `read_url_content` URLs in
    writable mode while preserving the strict read-only allowlist in plan mode).
  - Wave 3 (planner-owned): Bump `provider-runtime` and the 7 pinning plugins,
    publish to catalog, deploy Workshop Controller/Machine, converge Workshop, enable
    Attic `direct-native`, and configure Studio egress routing in the overlay network.
- **Explicit non-goals**:
  - `session/fork`: `agy 1.5.22` ACP `initialize` advertises
    `sessionCapabilities: { resume, close, load, list, additionalDirectories }`
    without `fork`.
  - Replacing Cowboy `sessions.delegate` with `agy` custom agents: cross-session
    / cross-provider / isolated-worktree delegation stays in `sessions.delegate`,
    while `~/.gemini/config/agents/*.md` is exposed read-only for in-session
    `invoke_subagent` / `run_workflow`.
  - `macos-aarch64` named-native usage unlock (deferred to a separate follow-up).

---

## Wave 1 (Parallel, Orthogonal)

### Task `t1` — Environment, Custom-Agent Staging, and Symlink-Safe Memory MCP Bridge

- **Executor**: `codex/sol-6-2-medium`
- **Owned files**:
  - `components/provider-runtime/packages/antigravity-acp/direct-native-runtime.mjs`
  - `components/provider-runtime/packages/antigravity-acp/direct-native-memory-mcp.mjs`
  - `components/provider-runtime/packages/antigravity-acp/direct-native-launch.test.mjs`
  - `components/provider-runtime/packages/antigravity-acp/launch.mjs`
- **Decisions & requirements**:
  1. **Development environment forwarding** (`nativeDevelopmentEnvironment` in
     `direct-native-runtime.mjs`):
     - Add these host environment variables to the forwarded list when present as
       strings: `GOPROXY`, `GOPRIVATE`, `NPM_CONFIG_REGISTRY`,
       `COLUMBUS_WORKTREE_ROOT`, `LASSO_WORKTREE_ROOT`,
       `LASSO_SESSION_WORKTREE_ROOT`, `SCCACHE_DIR`, `SCCACHE_CACHE_SIZE`,
       `VITEST_MAX_WORKERS`, `VITEST_MAX_FORKS`, `VITEST_MAX_THREADS`,
       `COWBOY_AUTH_STATE_DIR`, `DOCKER_CONFIG`, `CLOUDSDK_CONFIG`,
       `WRANGLER_HOME`.
     - If `environment.COWBOY_MACHINE_EXECUTION_ENV` is a valid JSON object of
       string values, merge its entries into `closed` only when the key is not
       already set in `closed`, matches `/^[A-Za-z_][A-Za-z0-9_]*$/`, and is not
       a reserved Cowboy/runtime/session control variable (`HOME`, `PATH`,
       `COWBOY_CALL_CONTEXT`, `COWBOY_SESSION_EXTENSIONS`,
       `COWBOY_HOOK_PROFILE`, `COWBOY_DIRECT_NATIVE_MODE_FILE`,
       `COWBOY_DIRECT_NATIVE_MCP_SERVERS`, `COWBOY_EXECUTION_DESCRIPTOR`,
       `COWBOY_LAUNCH_GATE`, `COWBOY_ANTIGRAVITY_COLOCATED_ARGUMENT`,
       `AGY_CLI_DISABLE_AUTO_UPDATE`, `DBUS_SESSION_BUS_ADDRESS`). Ignore
       malformed JSON silently without failing startup.
     - Add `realHome` directory fallbacks (only when `closed[name] === undefined`
       and the path exists under `realHome`):
       - `GOPATH`: `go`
       - `GOMODCACHE`: `go/pkg/mod`
       - `NPM_CONFIG_CACHE`: `.npm`
       - `COWBOY_AUTH_STATE_DIR`: `.local/state/cowboy-auth`
       - `DOCKER_CONFIG`: `.docker`
       - `CLOUDSDK_CONFIG`: `.config/gcloud`
  2. **Stage global `agy` customizations into session `HOME/.gemini/config/`**:
     - Export a helper (e.g. `stageNativeGeminiConfig(home, realHome)`) in
       `direct-native-runtime.mjs` and call it during `direct-native` startup in
       `launch.mjs` (when `realHome && realHome !== home`).
     - For each subdirectory name in `["agents", "rules", "plugins"]`:
       - Target path: `join(home, ".gemini", "config", name)`.
       - Source path: `join(realHome, ".gemini", "config", name)`.
       - Never touch `settings.json`, `hooks.json`, `mcp_config.json`, or any
         auth/OAuth files.
       - If the source exists as a directory (following symlinks via `statSync`),
         ensure `join(home, ".gemini", "config")` exists, replace any existing
         symlink at target (never remove a real non-symlink directory), and
         create a symlink `target -> source`.
       - If the source does not exist and `lstatSync(target)` is a symlink,
         remove the stale symlink so deleted host directories do not leave
         dangling links.
  3. **Symlink-safe entrypoint in `direct-native-memory-mcp.mjs`**:
     - Resolve `realpathSync(process.argv[1])` vs `realpathSync(fileURLToPath(import.meta.url))`
       (with fallback to direct `pathToFileURL` comparison if `realpathSync`
       throws) so launching the bridge through a symlinked active plugin path
       runs `runMemoryMcp()` instead of exiting `0` silently.
  4. **Unit tests**:
     - Add tests in `direct-native-launch.test.mjs` covering: new forwarded env
       vars, `COWBOY_MACHINE_EXECUTION_ENV` merging + reserved-key exclusion,
       new `realHome` fallbacks, `stageNativeGeminiConfig` creating/updating/cleaning
       symlinks without touching `settings.json`/`hooks.json`, and invoking
       `direct-native-memory-mcp.mjs` through a symlinked path.
- **Verification**:
  - `nix develop -c just provider-antigravity-check`

---

### Task `t2` — Tool Card Presentation, Activity Pin Release, and Auto Mode Mapping

- **Executor**: `codex/sol-6-2-medium`
- **Owned files**:
  - `components/provider-runtime/packages/antigravity-acp/presentation.mjs`
  - `components/provider-runtime/packages/antigravity-acp/presentation.test.mjs`
  - `components/provider-runtime/packages/antigravity-acp/direct-native-pins.mjs`
  - `components/provider-runtime/packages/antigravity-acp/direct-native-modes.mjs`
  - `components/provider-runtime/packages/antigravity-acp/direct-native.test.mjs`
  - `components/provider-runtime/packages/antigravity-acp/proxy.mjs`
- **Decisions & requirements**:
  1. **Normalize native tool cards in `presentDirectNativeToolCall`**
     (`presentation.mjs`):
     - Keep existing MCP (`mcp_<server>_<tool>`), web (`search_web`,
       `read_url_content`, `view_content_chunk`), and `run_command` handling.
     - Normalize `agy` native tools without mutating `rawInput` semantics or
       overwriting already-supplied `locations` / `content` diffs:
       - File read/inspect (`read_file`, `view_file_outline`, `view_code_item`):
         `kind: "read"`, clean title using path (`Read <path>`, `Outline <path>`,
         `Inspect <path>`), and populate `locations: [{ path, ...(line ? { line } : {}) }]`
         from `Path`/`path` and `StartLine`/`start_line` when `locations` is absent.
       - File write/edit (`write_file`, `edit_file`, `replace_file_content`,
         `multi_replace_file_content`): `kind: "edit"`, clean title (`Write <path>`,
         `Edit <path>`), populate `locations` from `Path`/`TargetFile`/`path`,
         and synthesize ACP `diff` content blocks when `content` has no diff yet
         (`write_file`: `oldText: null, newText: Content`; `edit_file`: `Target`/`Replacement`
         or `Edits` array).
       - Search/list (`grep_search`, `find_by_name`, `list_dir`): `kind: "search"`,
         concise title including query/pattern/directory.
       - Orchestration/background (`invoke_subagent`, `define_subagent`,
         `manage_subagents`, `send_message`, `swarm`, `post_message`,
         `read_board`, `swarm_wait`, `run_workflow`, `schedule`, `manage_task`,
         `generate_image`): concise human-readable titles from their primary
         arguments (`Role`/`TypeName`/`action`/`Description`/`Prompt` summary,
         truncated cleanly) when `agy` sends a generic `Run <tool>` title.
  2. **Release `_cowboy/direct_native_activity` pin when tracked handles settle**
     (`direct-native-pins.mjs` & `proxy.mjs`):
     - Track active direct-native background tool calls across turns on the proxy
       (keyed by `${sessionId}\0${toolCallId}` with bounded size `MAX_OPEN_TOOLS`,
       plus an `indeterminatePin` boolean for un-trackable persistent activity
       such as `run_command` with `IsDaemon: true`, `schedule`, `swarm` `action: "add"`,
       `run_workflow` async, overflow, or out-of-turn unsolicited updates).
     - Trackable background calls (`run_command` non-daemon, `invoke_subagent`,
       etc.) that remain open past prompt settlement pin activity (`state: "active"`),
       and when the last tracked open handle transitions to a terminal status
       (`completed`/`failed`/`cancelled`) — and `indeterminatePin` is false and
       no turn is active — automatically call `releaseDirectNativeActivity(proxy, owner)`
       (`state: "idle"`).
     - Also release on explicit terminal cleanup calls when `swarm` receives a
       completed `kill` / `manage_subagents` receives `kill_all` if no other
       indeterminate sources (like daemon commands or schedules) are recorded;
       keep a separate bitmask/set of indeterminate pin reasons (`daemon`,
       `schedule`, `swarm`, `workflow`, `overflow`, `unsolicited`) so releasing
       one source does not drop another active source, and `session/close` still
       clears everything.
  3. **Prefer underlying `agy` `"auto"` mode for virtual full-access mode**
     (`direct-native-modes.mjs`):
     - Add a helper `preferredNativeWritableMode(proxy)` that returns `"auto"`
       when `"auto"` is in `proxy.directNativeAvailableModes` (or when
       `proxy.directNativeAvailableModes` is unset, since `NATIVE_MODES` includes
       `"auto"`), and falls back to `"default"` otherwise.
     - In `prepareDirectNativeModeSwitch`, when switching into virtual
       `BYPASS_PERMISSIONS` from a non-unrestricted mode (or when current native
       mode is `"default"`/`"accept-edits"` and `"auto"` is available), forward
       `"auto"` (or `"default"` fallback) to `agy` instead of hardcoding `"default"`,
       while still supporting local selection when already on `"auto"` (or
       `"default"`/`"accept-edits"` when `"auto"` is not offered).
  4. **Unit tests**:
     - Add comprehensive tests in `presentation.test.mjs` and `direct-native.test.mjs`
       covering all three changes.
- **Verification**:
  - `nix develop -c just provider-antigravity-check`

---

### Task `t3` — End-to-End Colocated `colocated_v1` Support for Cowboy MCP Bindings

- **Executor**: `codex/sol-6-2-max`
- **Owned files**:
  - `components/server-runtime/src/server/mcp_bindings.rs`
  - `components/server-runtime/src/server/mcp_bindings/tests.rs`
  - `components/server-runtime/src/server/mcp_bindings/launch.rs`
  - `components/server-runtime/src/server/mcp_bindings/launch/tests.rs`
  - `components/server-runtime/src/server/mcp_bindings/defaults.rs`
  - `components/server-agent-api/src/server/agent_api/control/delegate.rs`
  - `components/server-agent-api/src/server/agent_api/control_tests.rs`
  - `src/machine_control/native_mcp.rs`
  - `src/machine_control/native_mcp/plan.rs`
  - `src/machine_control/native_mcp/session.rs`
  - `src/machine_control/native_mcp/session/tests.rs`
  - `src/machine_control/native_mcp/tests.rs`
  - `src/worker/execution_launch.rs`
  - `src/worker/mcp_launch.rs`
  - `components/machine/src/machine_cli.rs`
  - `components/machine/src/machine_cli/connection_extensions.rs`
  - `components/machine/src/machine_cli/connection_extensions/tests/native.rs`
  - `components/machine/src/machine_broker/worker_launch.rs`
- **Decisions & requirements**:
  1. **Placement & defaults (`mcp_bindings.rs`, `mcp_bindings/defaults.rs`)**:
     - In `Placement::from_meta`, accept finalized `colocated_v1` bindings
       fail-closed using the same contract as `memory_relay.rs` and
       `superagent/scope.rs`: `binding.is_colocated()` -> decode `binding.colocated()`,
       verify `colocated.accepts_launch(&meta.provider, &meta.id, &meta.provider_account_id, &meta.cwd)`
       and `colocated.pending.machine_id == meta.machine_id`, and return
       `(colocated.pending.machine_id, colocated.workspace.id)`. Reject
       `colocated_pending_v1` or invalid colocated records as `"invalid_execution_binding"`.
     - In `defaults::execution_machine`, accept `binding.colocated_pending()`
       (`pending.machine_id` when `pending.validate().is_ok()`) and finalized
       `binding.colocated()` (`colocated.pending.machine_id` when
       `colocated.accepts_launch(...)`) alongside `binding.preparation()`.
  2. **Delegation runtime selection (`delegate.rs`)**:
     - On line 275 (`if requires_bound_execution && runtime == target`), allow
       `runtime == target` when `colocated` is true and the provider supports
       colocated direct-native execution (`provider == "antigravity"`), while
       keeping the existing refusal for non-colocated targets or providers that
       still require split execution.
  3. **Colocated native MCP preparation without an execution keeper
     (`native_mcp.rs`, `native_mcp/plan.rs`, `native_mcp/session.rs`,
     `mcp_bindings/launch.rs`, `machine_cli.rs`, `connection_extensions.rs`)**:
     - Keep split-execution (`profile.execution_machine != profile.runtime_machine`)
       wire responses 100% unchanged (`{ handle, path, descriptor }`).
     - On the Machine (`connection_extensions.rs` + `machine_cli.rs`), pass the
       Machine's verified local `cowboy` CLI path (`Option<PathBuf>`, resolved
       from `execution_config.agent_cli.command` if configured, else canonical
       sibling `cowboy` alongside `worker_command` if present and absolute) into
       `McpLink`. When handling `TransportRequest::PrepareNative { profile }`
       for a colocated profile (`profile.execution_machine == profile.runtime_machine`),
       attach `"command": cli_path` to the JSON response (fail with an error if
       no valid absolute local `cowboy` CLI path exists).
     - In `src/machine_control/native_mcp.rs`, accept `#[serde(default)] command: Option<String>`
       on `Prepared` and expose `command(&self) -> Option<&str>` on
       `NativeMcpPreparation`.
     - In `src/machine_control/native_mcp/session.rs`, generalize
       `NativeMcpSessionPreparation` to hold either a split `BindingV1` (using
       existing `prepare_session_native_mcp`) or a finalized `ColocatedBindingV1`
       (new `prepare_colocated_session_native_mcp(connection, colocated, profiles)`
       that validates `colocated.validate()`, checks every profile matches
       `service_id`, `session_id`, `runtime_machine == colocated.pending.machine_id`,
       `execution_machine == colocated.pending.machine_id`, and
       `workspace_id == colocated.workspace.id`, calls `prepare_native_mcp` for
       each profile, verifies every receipt reported the exact same valid
       absolute `command` string, and constructs `NativeLaunchPlan`).
     - Expose `is_current_colocated(&self, control, &ColocatedBindingV1) -> bool`
       and update `mcp_bindings/launch.rs` (`Entry::current` and
       `Launches::prepare_context`) to dispatch on `binding.is_colocated()`.
  4. **Broker and worker admission (`worker_launch.rs`, `execution_launch.rs`,
     `mcp_launch.rs`)**:
     - In `components/machine/src/machine_broker/worker_launch.rs` (`colocated_launch`,
       line 370) and `src/worker/execution_launch.rs` (`select_colocated_profile`,
       line 85): remove the `mcp_plan.is_none()` restriction so a finalized
       `colocated_v1` launch may carry `mcp_plan` (still enforcing `system == false`,
       `native_fork.is_none()`, and no child policy).
     - In `src/worker/mcp_launch.rs` (`freeze`, lines 36-43): accept finalized
       `colocated_v1` bindings (`binding.colocated().is_some_and(|c| c.accepts_launch(&args.provider, &args.session_id, &args.provider_account_id, &args.cwd.display().to_string()))`)
       alongside non-managed split `BindingV1`.
  5. **Tests**:
     - Add focused unit tests in `mcp_bindings/tests.rs`,
       `mcp_bindings/launch/tests.rs`, `control_tests.rs`,
       `native_mcp/session/tests.rs`, `connection_extensions/tests/native.rs`,
       `worker_launch.rs`, `execution_launch.rs`, and `mcp_launch.rs` covering
       both finalized `colocated_v1` acceptance and fail-closed rejection of
       `colocated_pending_v1` / mismatched machine/cwd/account/command.
- **Verification**:
  - `nix develop -c cargo test -p cowboy-server-runtime mcp_bindings`
  - `nix develop -c cargo test -p cowboy-server-agent-api`
  - `nix develop -c cargo test -p cowboy-machine native`
  - `nix develop -c cargo test --lib native_mcp`
  - `nix develop -c cargo test --lib colocated`
  - `nix develop -c cargo test --lib mcp_launch`

---

## Wave 2 (After Wave 1 Integration)

### Task `t4` — Writable-Mode Explicit Deny-List Policy for Direct-Native

- **Executor**: `claude-code/opus-high`
- **Owned files**:
  - `components/provider-runtime/packages/antigravity-acp/direct-native-policy.mjs`
  - `components/provider-runtime/packages/antigravity-acp/direct-native.test.mjs`
  - `plugins/antigravity/relay/src/direct_native.rs`
  - `plugins/antigravity/relay/testdata/direct-native-policy.json`
- **Decisions & requirements**:
  1. Keep `direct-native-policy.mjs` and `plugins/antigravity/relay/src/direct_native.rs`
     strictly identical against `plugins/antigravity/relay/testdata/direct-native-policy.json`.
  2. **Plan mode (`writable == false`)**: preserve the exact strict read-only
     allowlist + read-only sub-action checks (`manage_task`, `manage_subagents`,
     `swarm`, `invoke_subagent`) + public-host `read_url_content` check +
     `READ_ONLY_MCP` / `force_ask` for admitted MCP + `unknown_tool_denied` for
     unknown tools.
  3. **Writable mode (`writable == true`)**: switch from closed static allowlist
     to explicit deny-list:
     - Still deny `ORCHESTRATION` / `BROWSER_TOOLS` (`execute_url`,
       `browser_subagent`, `open_browser_url`, `capture_browser_screenshot`) with
       `builtin_orchestration_disabled`.
     - Still validate `read_url_content` with `web_url_arguments` (`URL_DENIAL_REASON`
       on invalid/non-HTTP(S) URLs).
     - Still deny missing/empty/malformed tool names (`name` not matching valid
       identifier syntax, e.g. empty or containing whitespace/control chars) with
       `unknown_tool_denied`.
     - Allow all other valid tool names in writable mode (including newly added
       `agy` built-ins like `download_url`, `read_terminal`, `command_status`,
       `send_command_input`, `replace_file_content`, `multi_replace_file_content`,
       and plugin-provided tools).
  4. Update `plugins/antigravity/relay/testdata/direct-native-policy.json` and
     `direct-native.test.mjs` to lock in both writable-mode newly-allowed tools
     and plan-mode fail-closed rejections.
- **Verification**:
  - `nix develop -c just provider-antigravity-check`
  - `nix develop -c cargo test --manifest-path plugins/antigravity/relay/Cargo.toml`

---

## Wave 3 (Planner-Owned Integration, Release, Deployment & Rollout)

1. Integrate Wave 1 (`t1`, `t2`, `t3`) and Wave 2 (`t4`) into Cowboy worktree and
   run combined verification (`provider-antigravity-check`, relay cargo tests,
   `cowboy-server-runtime`, `cowboy-server-agent-api`, `cowboy-machine`, root
   `cowboy` tests, `just docs-index-check`).
2. Bump `provider-runtime` component release and all 7 pinning plugins (`antigravity`
   to `0.2.77` + closure via `bun tools/check-plugin-components.ts --print-closure`),
   regenerate `worker-registry-input.ts`, build and publish to `/var/lib/cowboy/plugins/catalog`,
   verify `just provider-release-coverage /var/lib/cowboy/plugins/catalog`.
3. Batch-deploy Workshop Cowboy Controller (and Workshop Cowboy Machine for `t3`'s
   colocated MCP binding support) once after all delegated sessions finish;
   converge Workshop `antigravity 0.2.77` and run live E2E smoke test.
4. Enable Attic `direct-native` (`--provider-runtime-machine antigravity=attic`
   in Columbus + `"antigravity"` & `"matrix"` on Attic) and configure the overlay network
   Studio egress routing for `daily-cloudcode-pa.googleapis.com`.

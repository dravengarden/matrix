# Antigravity Native Mid-Turn Steering & Direct-Native Parity Fixes (2026-12-06)

Status: planned (2026-12-06). Base Cowboy commit: `9418033a2bfccf1876262c4d054cdc61d22d5856` (`origin/main` `50c3be364` + protocol-70 non-Git plan).

## Goal

1. Wire `agy 1.5.22 acp`'s native mid-turn steering (sending a second concurrent `session/prompt` while a turn is active, which transfers turn ownership without cancelling in-flight tools) into Cowboy's standard `_session/steering` contract across both `direct-native` and `split-execution` sessions.
2. Fix three verified `direct-native` parity gaps discovered during the `agy 1.5.22` audit:
   - Stop advertising `cowboy.dev/wrapUpSteering` in `direct-native` mode (where `facade` is a stub and `WRAP_UP_NOTE` is never attached).
   - Read `update.rawInput ?? update.args` in `direct-native` provenance, presentation, and `update_steps` plan projection (live `agy 1.5.22` emits tool arguments under `args`).
   - Polish `direct-native` tool cards: use `kind: "read"` (not `"search"`) for local workspace search tools (`grep_search`, `find_by_name`, `list_dir`) matching `TOOLS.SearchFiles`, add clean `NATIVE_ACTIVITY` titles for `ask_question`, `claim_next`, `list_resources`, `read_resource`, and suppress the redundant raw `update_steps` tool card once its live `plan` update is projected (matching `UpdatePlan` in `split-execution`).

## Live Probe Evidence (`agy 1.5.22 acp`, 2026-12-06)

When `agy 1.5.22 acp` has an active `session/prompt` (`A1`, e.g. with an in-progress `run_command` tool) and receives a second `session/prompt` (`A2`) on the same `sessionId`:
1. In-flight tools continue running undisturbed to completion.
2. `agy` immediately returns `{"result": {"stopReason": "end_turn", "usage": U1}}` for `A1`.
3. `A2` becomes the active RPC for the running turn; the model reads the steering prompt after the current step finishes and streams its reply under the same session.
4. When the steered turn ends, `agy` returns `{"result": {"stopReason": "end_turn", "usage": U2}}` for `A2`.

## Non-goals

- Do **not** advertise `next_checkpoint` (`priority: "next"`) for Antigravity; `agy acp` only supports immediate (`"now"`) steering.
- Do **not** touch `plugins/antigravity/provider.json`, `components/registry.json`, `worker-registry-input.json`, `components/provider-sdk/**`, or `components/plugin-sdk/**` in `t2a` or `t2b` (plugin version bump to `0.2.79`, catalog digest update, worker pin advance, and deployments are handled in the planner-owned release step).
- Do **not** modify `t1`'s owned files (`execution_environment/colocated.rs`, `machine_protocol/colocated.rs`, `session_workspace/colocated.rs`, etc.) in `t2a`.

## Decisions

### D1. `antigravity-acp` Native Steering Bridge (`t2a` — `proxy.mjs`)

- **Constants**:
  - `export const NATIVE_STEERING_CAPABILITY_KEY = "cowboy.dev/nativeSteering";`
  - Add `"_session/steering"` to `RUNTIME_REQUESTS` in `components/provider-runtime/packages/antigravity-acp/proxy.mjs`.
- **`initialize` metadata**:
  - Continue stripping any upstream `steering`, `WRAP_UP_CAPABILITY_KEY`, and `NATIVE_STEERING_CAPABILITY_KEY` from both `result.agentCapabilities._meta` and `result._meta`.
  - When `!runtime.managed`:
    - Stamp `meta.steering = { supported: true, idleBehavior: "promptRequired", priorities: ["now"] }`.
    - Stamp `meta[NATIVE_STEERING_CAPABILITY_KEY] = { v: 1, adapter: "cowboy-antigravity-acp" }`.
    - Stamp `meta[WRAP_UP_CAPABILITY_KEY] = { v: 1, adapter: "cowboy-antigravity-acp" }` **only when `!this.directNative`** (preserving rollback compatibility for pre-unlock Controllers on `split-execution`, while removing the dead wrap-up advertisement on `direct-native`).
  - When `runtime.managed`: stamp none of these keys.
- **Handling `_session/steering` (dispatched synchronously ahead of `this.queue`, matching `session/cancel` and `cowboy/wrapUpHint` so it is never stalled behind queued requests)**:
  - Validate preconditions; on any failure immediately reply `{ jsonrpc: "2.0", id, result: { outcome: "promptRequired" } }` without writing to `agy`:
    1. `!this.closing && this.managed === false`
    2. `typeof sessionId === "string" && sessionId.length > 0 && !this.subagents.owns(sessionId)`
    3. `params?._meta?.steering?.priority !== "next"` (only `"now"` or omitted is accepted)
    4. `Array.isArray(params?.prompt) && params.prompt.length > 0`
    5. An active root `turn = this.turns.get(sessionId)` exists (prompts still in `reservedTurns` and not yet written to `agy` return `promptRequired` so steering never overtakes the initial prompt)
    6. `!turn.cancelled && !turn.compacting && !turn.structured && !turn.closed && turn.violation === undefined && turn.uncertain === undefined`
    7. `turn.pendingSteer === undefined` (serialize one handoff in flight per turn) and `turn.activeAgyId !== undefined` with `oldRecord = this.pending.get(turn.activeAgyId)` present and `!oldRecord.finalized`.
  - **Handoff sequence**:
    1. Allocate `steerAgyId = "cowboy-steer-" + randomUUID()`.
    2. Store `steerRecord = { ...oldRecord, replyId: oldRecord.replyId ?? oldAgyId, steerFrom: oldAgyId, steerClientId: id }` in `this.pending.set(steerAgyId, steerRecord)`.
    3. Mark `oldRecord.supersededBy = steerAgyId` and `turn.pendingSteer = { clientSteerId: id, oldAgyId, newAgyId: steerAgyId }`.
    4. Write `{ jsonrpc: "2.0", id: steerAgyId, method: "session/prompt", params: { sessionId, prompt: params.prompt } }` to `agy` (no `_meta` forwarded).
  - **When `agy` replies to `oldAgyId` while `record.supersededBy === turn?.pendingSteer?.newAgyId`**:
    - Handle at the top of the `session/prompt` reply path in `fromAgent` **before** `this.settling`, `startAttemptCleanup`, `subagents.finish`, `evidence.settle`, or `this.turns.delete`.
    - Push `message.result?.usage` (if defined) into `turn.attemptUsage.push(message.result.usage)` so final turn usage reconciles through the existing `attemptUsage` pipeline.
    - Transfer `turn.activeAgyId = steerAgyId`, clear `turn.pendingSteer = undefined`, clear `steerRecord.steerFrom = undefined` and `steerRecord.steerClientId = undefined`.
    - Reply to the Cowboy worker's `_session/steering` request (`clientSteerId`) with `{ jsonrpc: "2.0", id: clientSteerId, result: { outcome: "injected" } }` (or `"promptRequired"` if `turn.cancelled` became true before handoff settled).
    - Do **not** end Cowboy's original `replyId` turn yet; `steerRecord` now owns `replyId` and will finish Cowboy's turn when `agy` replies to `steerAgyId`.
  - **When `agy` replies to `steerAgyId` before `oldAgyId` replies** (e.g. `agy` returned a JSON-RPC error rejecting the steering prompt):
    - Clear `turn.pendingSteer = undefined` and `delete oldRecord.supersededBy` (`oldAgyId` keeps owning `replyId` and `turn.activeAgyId`).
    - Reply to `clientSteerId` with `{ jsonrpc: "2.0", id: clientSteerId, result: { outcome: "promptRequired" } }` and do **not** settle or end Cowboy's original turn.
  - **Tracking `turn.activeAgyId` across all prompt sends**:
    - Set `turn.activeAgyId = id` when dispatching the initial `session/prompt`, and update `turn.activeAgyId` on `correct()` and `autoContinueStepFailure()` as well as on steer handoff.
  - **Cancellation, error & forced exit safety**:
    - On `session/cancel` / `_cowboy/cancelTurn` or `onAgentClose` / `shutdown`: if `turn.pendingSteer` is still unresolved, reply `{ outcome: "promptRequired" }` (or JSON-RPC error on unexpected process exit) to `clientSteerId` and clear `turn.pendingSteer` so the worker's 25 s `_session/steering` RPC never hangs.
    - Guarantee `endPrompt` answers `replyId` at most once across all handoff/cancel races.

### D2. `direct-native` `args` fallback & Tool Card Polish (`t2a` — `direct-native-policy.mjs`, `presentation.mjs`, `proxy.mjs`)

- Add a helper `toolCallInput(update)` returning `update.rawInput` if it is a plain object, else `update.args` if it is a plain object, else `undefined`.
- Use `toolCallInput(update)` in:
  - `direct-native-policy.mjs` (`directNativeToolProvenance`: inherit prior `rawInput` only when neither `rawInput` nor `args` is present on a `tool_call_update` with matching name).
  - `presentation.mjs` (`presentDirectNativeToolCall` and `presentNativeBuiltIn`).
  - `proxy.mjs` (`update_steps` live plan projection around line 1772).
- In `presentation.mjs`:
  - Change `NATIVE_SEARCH` (`grep_search`, `find_by_name`, `list_dir`) `kind` from `"search"` to `"read"` (matching `TOOLS.SearchFiles`, since Cowboy Web renders `kind: "search"` as Web Search).
  - Add `ask_question: "Ask question"`, `claim_next: "Claim next"`, `list_resources: "List resources"`, `read_resource: "Read resource"`, and `update_steps: "Update plan"` to `NATIVE_ACTIVITY`.
- In `proxy.mjs` (`presentUpdate`, `directNative` branch):
  - When `name === "update_steps"` and `planUpdate(input, { native: true })` produces a valid `plan` update, emit the `plan` update and return `undefined` (suppressing the duplicate raw `Run update_steps` tool card, matching `UpdatePlan` suppression in `split-execution`). If `update_steps` has no valid `steps` array (e.g. a non-terminal update without input or an error), format it with `presentDirectNativeToolCall` instead of dropping an error.

### D3. Cowboy Rust Version-Gated Unclamping of Antigravity Native Steering (`t2b` — Wave 2, after `t1` integrates)

- In `components/wire/src/wrap_up.rs`:
  - Add `pub const NATIVE_STEERING_CAPABILITY_KEY: &str = "cowboy.dev/nativeSteering";`
  - Add `pub const ANTIGRAVITY_NATIVE_STEERING_MIN_PROVIDER_VERSION: &str = "0.2.79";`
  - Add `pub fn clamp_delivery_capabilities_for_provider_version(provider: Option<&str>, provider_version: Option<&str>, supports_current_turn: &mut bool, next_checkpoint: &mut bool)`:
    - If `provider.is_none()`: set both `supports_current_turn = false` and `next_checkpoint = false`.
    - If `provider.is_some_and(is_antigravity_provider)`: ALWAYS set `next_checkpoint = false`; set `supports_current_turn = false` unless `provider_version.is_some_and(|v| semver_at_least(v, ANTIGRAVITY_NATIVE_STEERING_MIN_PROVIDER_VERSION))`.
  - Keep `clamp_delivery_capabilities_for_provider(provider, ...)` delegating with `provider_version = None` for any caller that has no version (fail-closed!).
- In `src/acp_wrap_up.rs` (`initialize_capabilities_update`):
  - Accept `launch_native_steering_eligible: bool` (true when `provider == "antigravity"` and `semver_at_least(version, ANTIGRAVITY_NATIVE_STEERING_MIN_PROVIDER_VERSION)` with non-empty digest).
  - For `antigravity`: permit `supports_current_turn = true` **only when** `!managed_read_only && launch_native_steering_eligible` AND `initialize_meta` carries BOTH valid `steering` (`supported: true, idleBehavior: "promptRequired"`) AND `cowboy.dev/nativeSteering == { v: 1, adapter: "cowboy-antigravity-acp" }`. Always keep `next_checkpoint = false`.
  - When `supports_current_turn == true`, keep `handshake_wrap_up` accurately reflecting `initialize_meta[WRAP_UP_STEERING_CAPABILITY_KEY]` (false on `direct-native`; true on `split-execution` while Web UI automatically prefers `steer` whenever `supports_current_turn` is true).
- Update the version-aware clamp at all runtime hops:
  - `src/worker.rs` (`apply_effective_wrap_up`, passing `snapshot.launch.as_ref().map(|l| l.provider_version.as_str())`)
  - `components/machine/src/machine_broker/account_unit.rs` (`apply_wrap_up_projection`, passing `snapshot.launch.as_ref().map(|l| l.provider_version.as_str())`)
  - `src/remote_runtime/wrap_up.rs` (`sanitize_snapshot`, `record_raw_event`, `recompute_all`, `clamp_capabilities`, passing `worker.launch.as_ref().map(|l| l.provider_version.as_str())` / Hub session's `provider_version`).
- Update & expand Rust tests across `components/wire/src/wrap_up.rs`, `src/acp_wrap_up.rs`, `src/worker.rs`, `components/machine/src/machine_broker/wrap_up.rs`, and `src/remote_runtime/wrap_up.rs` to verify:
  - Antigravity `< 0.2.79` (or missing version / missing `cowboy.dev/nativeSteering` tag) remains fail-closed (`supports_current_turn = false`, `next_checkpoint = false`).
  - Antigravity `>= 0.2.79` with verified `cowboy.dev/nativeSteering` gets `supports_current_turn = true` and `next_checkpoint = false` end-to-end across Worker → Machine Broker → Controller.

## Tasks

```text
id: t2a
goal: Implement native mid-turn steering bridge (_session/steering -> concurrent session/prompt handoff), direct-native args fallback, wrapUpSteering direct-native cleanup, and tool-card polish in antigravity-acp.
owns:
  - components/provider-runtime/packages/antigravity-acp/proxy.mjs
  - components/provider-runtime/packages/antigravity-acp/presentation.mjs
  - components/provider-runtime/packages/antigravity-acp/direct-native-policy.mjs
  - components/provider-runtime/packages/antigravity-acp/proxy.test.mjs
  - components/provider-runtime/packages/antigravity-acp/direct-native.test.mjs
  - components/provider-runtime/packages/antigravity-acp/presentation.test.mjs
  - components/provider-runtime/packages/antigravity-acp/wrap-up.test.mjs
depends_on: []
context:
  - docs/antigravity-native-steering-and-parity-2026-12-06.md (D1, D2)
  - components/provider-runtime/packages/antigravity-acp/proxy.mjs
  - components/provider-runtime/packages/antigravity-acp/presentation.mjs
  - components/provider-runtime/packages/antigravity-acp/direct-native-policy.mjs
decided:
  - Follow D1 and D2 verbatim.
  - Do not touch plugins/**, components/registry.json, worker-registry-input.json, or any Rust files.
  - Do not push, build releases, or deploy.
verify:
  - nix develop -c just provider-antigravity-check
  - nix develop -c just docs-index-check
stop_only_if:
  - A file outside `owns` must be modified to satisfy D1/D2 or pass `just provider-antigravity-check`.
  - An existing test outside owned files fails because of an unexpected dependency.
executor: codex/sol-6-2-max — subtle state-machine handoff inside proxy.mjs (turn lifecycle, usage accumulation, cancellation/error races).
```

```text
id: t2b
goal: Version-gate unclamping of supports_current_turn for verified Antigravity >= 0.2.79 native steering across wire, worker, machine broker, and controller.
owns:
  - components/wire/src/wrap_up.rs
  - src/acp_wrap_up.rs
  - src/worker.rs
  - components/machine/src/machine_broker/account_unit.rs
  - components/machine/src/machine_broker/wrap_up.rs
  - src/remote_runtime/wrap_up.rs
  - src/remote_runtime/snapshot.rs
depends_on: [t1, t2a]
context:
  - docs/antigravity-native-steering-and-parity-2026-12-06.md (D3)
decided:
  - Follow D3 verbatim.
  - Do not touch plugins/**, components/registry.json, or worker-registry-input.json.
verify:
  - nix develop -c just test-rust-filter wrap_up
  - nix develop -c just check-compact   # must exit 0 (exit 75 = wait and retry)
stop_only_if:
  - A file outside `owns` must be modified to compile or pass `just check-compact`.
executor: codex/sol-6-2-medium — clear, bounded Rust version-gate plumbing with complete spec.
```

## Post-Wave Planner Steps (Not Delegated)

1. Verify `t1` and `t2a`, integrate both into the integration worktree, then dispatch `t2b`.
2. After `t2b` completes, integrate and run a cross-vendor code review (Antigravity or Claude Opus).
3. Request owner approval for the single combined maintenance release: bump `cowboy-antigravity-acp` + `plugins/antigravity/provider.json` (`0.2.79`), advance the accepted worker pin once (covering both `t1` protocol-70 non-Git workspaces and `t2b` native steering), release & activate Controller + Machine + Workers + Plugin on Workshop and Attic, and switch Open Design's Antigravity profile in Columbus to Workshop `direct-native`.

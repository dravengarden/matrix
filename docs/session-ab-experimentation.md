# Session-Level A/B Experimentation, Multi-Version MCP Rollout & Observability

Matrix provides a first-class, controller-owned, session-level experimentation
control plane for evaluating changes to Matrix MCP profiles, Matrix MCP
surfaces, prompts, prompt-cache policies, and third-party MCP plugins under
live workloads with strict statistical and security guarantees.

For cross-project design decisions spanning `cowboy`, `matrix`, and
`blitz-mcp`, see `docs/design/cowboy-session-ab-experimentation.md` in Columbus
and the `cowboy-experiments` agent skill.

---

## Architecture & core invariants

1. **Atomic session-creation enrollment**:
   - Assignment occurs strictly inside the session-creation transaction before
     publication (`components/store/src/store/experiments/queries.rs`, wired
     from `registration.rs` and `portable/release.rs`).
   - Cohort bucketing uses deterministic SHA-256 over
     `(experiment_id, revision, seed, session_id, session_created_at_ms)` into
     `0..10_000` basis points.
   - At most one running experiment per `(owner_user_id, layer)` and at most
     one effective arm per `(session_id, session_created_at_ms, layer)`.
   - Multi-endpoint readiness is verified across **all** arms *before* hashing;
     if any arm lacks a ready endpoint, the session is recorded as
     `ineligible` (`assigned_unexposed`) so treatment-only readiness failures
     cannot bias cohort ratios (preventing false SRM).
   - Once assigned, a session's arm is **immutable** for its incarnation
     (survives worker restarts, hibernation, and resume).
   - Lineage matrix:
     - System sessions and managed child calls are always excluded.
     - Forks obey `targeting.fork_policy` (`baseline_unassigned` default, or
       `inherit_non_randomized` recorded with `assignment_source = fork_inherited`
       and excluded from randomized inference).
     - Continuations obey `targeting.continuation_policy`
       (`baseline_unassigned` default, or `fresh_enroll`).
     - Creation-time debug pins (`POST /api/experiments/{id}/debug-session`)
       record `assignment_source = debug_pin` and are excluded from randomized
       inference.

2. **Launch-descriptor immutability, mixed-generation wire compatibility & multi-surface delivery**:
   - Session extensions (`SessionExtensions.experiment`, boxed on
     `components/wire/src/runtime_wire.rs`), `memory_relay::Identity.surface_id`,
     and `memory_relay::Request` `/mcp/direct` are gated by Machine protocol 62
     (`EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION` in
     `components/wire/src/experiment_wire.rs`, re-exported by
     `machine_protocol.rs`):
     - Pre-62 runtime Machines never receive `SessionExtensions.experiment`
       (whose parent struct uses `#[serde(deny_unknown_fields)]`): baseline-equivalent
       overrides (`v1_current` with canonical default catalog digest and baseline
       semver `<= 0.1.0` shim floor, `legacy_hybrid` `/mcp`) are omitted cleanly on
       the wire, while non-baseline overrides fail closed with
       `"Machine runtime upgrade required for session experiment overrides"`.
       Execution recovery, Clear, and native session migration validate durable and
       Hub overrides before side effects. Operator recovery pauses the original
       worker after persisting the intent, then rechecks authority and any admitted
       runtime connection. Recovery dispatch pins the target connection and, for
       non-baseline overrides, the runtime connection in one registry lock. The
       binding commit uses a durable compare-and-swap. Per-connection send gates
       enforce the protocol floor when launching the replacement. Clear acquires
       the session's widget write ordering lock before preflight and rechecks the
       admitted runtime connection before fencing and enqueueing.
     - Protocol-62+ Machine brokers (`account_unit.rs::sanitize_snapshot_for_controller`
       and `strip_experiment_for_controller_protocol`) strip
       `SessionExtensions.experiment` from outbound `Welcome`, catch-up, live, and
       crashed-drain departing `Frame::Snapshot` copies (including launch-less
       snapshots) sent to rolled-back `< 62` Controllers while preserving the broker's
       own incumbent `experiment` declaration across legacy redeclarations
       (`preserve_incumbent_extensions`).
     - Pre-62 memory home Machines never receive `Identity.surface_id` or
       `/mcp/direct` (`MachineCommand::minimum_protocol()` + `memory_relay.rs`):
       `memory_relay.rs` resolves safety-fence and assignment state in one atomic
       store query (`effective_session_experiment_admission`), requires exact
       closed-vocabulary `(surface_id, mcp_path)` targets on assigned rows, omits
       `surface_id` only for verified `legacy_hybrid` on `/mcp`, allows verified
       unassigned `/mcp` through unchanged, refuses retired Blitz requests, and returns non-cacheable
       HTTP `403` for all admission, safety-fence, target-validation, surface-binding,
       and home-upgrade refusals so the runtime Machine never serves
       `cached_outage_fallback`. Upgraded protocol-62+ Machines accept `MemoryRelay` /
       `MemoryRelayReply` down to protocol 41 via
       `MachineCommand::minimum_receive_protocol()` so reverse-order Machine-first
       upgrades remain wire-compatible with pre-62 Controllers.
     - Pre-hash enrollment readiness (`registration.rs` + `experiments/queries.rs`)
       verifies endpoint readiness and per-arm delivery compatibility before hashing
       (zero SRM bias): new memory experiments require session `memory_tools` enabled,
       an active Zion plugin on the runtime Machine, a configured memory home
       Machine, runtime protocol 62+ and home protocol 71+ (`direct_v2`);
       legacy arms are unavailable for new enrollment. Baseline `cowboy_mcp:v1_current`
       (including weaker `<= 0.1.0` semver shim floors) stays eligible across mixed
       generations, while non-baseline `cowboy_mcp` arms (`v2_compact`, custom
       `features`, or stricter `> 0.1.0` `min_shim_version`) remain fail-closed until
       target launch-context delivery (for Antigravity / execution-bound sessions)
       and launch-CLI shim attestation are verified.
     - Native and portable session registration install enrolled experiment overrides
       into `Hub` strictly before session publication, and Controller startup
       (`startup_restore.rs`) hydrates active current-incarnation
       `session_experiment_assignments` back into `Hub::session_experiment_overrides`
       so worker restarts after a Controller restart retain immutable launch descriptors.
   - **`cowboy_mcp` layer**: selects `v1_current` or `v2_compact` (launch
     descriptor carries `profile`, `catalog_digest`, `min_shim_version`)
     implemented across `src/agent_mcp.rs`,
     `components/server-agent-api/src/server/agent_api/experiments_runtime.rs`,
     and `result_window.rs`.
   - **`matrix_mcp` layer**: Zion 0.5 exposes only `direct_v2` (`/mcp`, four
     memory tools). Retained `legacy_hybrid` and `direct_v1` assignments keep
     their historical identifiers for recovery and mixed-generation wire
     delivery; their paths normalize to `/mcp` before reaching Zion.
     Retired `blitz_lean` assignments are refused, not remapped to a different
     tool inventory. The loopback relay serves no legacy direct HTTP alias,
     and only canonical discovery answers enter its cache.

3. **Operator-owned host floors (`OperatorHostOnly`)**:
   - All `experiments.*` keys in `matrix-service.toml` (`src/config/schema.rs`,
     `src/config/experiments_spec.rs`) are classified as `OperatorHostOnly`.
   - Agent/MCP calls via `configuration.service_set` (including `null` resets)
     fail closed with `operator_only_setting`. Only host-side
     `matrix config apply --scope service` can change them.

   ```toml
   [experiments]
   enabled = true
   max_active_experiments = 8
   ai_control_policy = "draft_and_pause" # or "read_only"
   facts_retention_days = 90
   hard_min_sessions_per_arm = 20
   hard_min_days = 3
   hard_srm_alpha = "0.001"
   ```

4. **Approval-bound transitions & transitive anti-self-promotion**:
   - Live traffic activations (`start`, `resume`, `conclude`,
     `clear_safety_fence`) require a durable `experiment_proposals` record
     committed atomically by an explicit human operator (`POST /api/experiments/proposals/{id}/approve`
     or `cowboy experiments approve`).
   - AI callers on Matrix MCP (`control.*` `experiments.*` operations in
     `components/server-agent-api/src/server/agent_api/control/experiments_control.rs`)
     are governed by `experiments.ai_control_policy`:
     - `read_only`: read operations only.
     - `draft_and_pause`: may create/update drafts, submit proposals, create
       `debug_pin` sessions (subject to `tools_widening` approval), and pause
       running experiments — never approve proposals or promote traffic.
   - **Transitive anti-self-promotion**: any AI caller whose session or any
     ancestor/descendant in its transitive session lineage is enrolled in the
     target experiment's layer is denied write/propose mutations with
     `self_promotion_denied` (failing closed if lineage cannot be verified).

5. **Instant safety fencing & rolling guardrails**:
   - A confirmed safety breach (either operator `fence` or detected by
     `run_guardrail_watcher` in `experiments_api.rs`) immediately transitions
     the experiment to `halted_safety` (`safety_fenced = 1`), marks all active
     assignments `fenced`, and overrides sample floors, SRM, and ordinary
     pause.
   - Rolling operational guardrails (`evaluate_operational_guardrail_window`)
     enforce minimum distinct sessions and call counts per arm plus an absolute
     p95 latency delta floor before auto-pausing after consecutive failing
     windows.

6. **Closed-vocabulary telemetry & `decision_rule_insitu_v1`**:
   - Durable tables (`migrations/sqlite/0083_experiments.sql` and
     `migrations/0108_experiments.sql`) store strictly sanitized
     closed-vocabulary facts (`ExperimentMcpCallFact::sanitized`) deduplicated
     on `(session_id, session_created_at_ms, producer_kind, event_id)`. No raw
     prompts, arguments, responses, paths, or secrets are ever stored or
     exported to local OTel (`src/logs/wait_cache.rs`).
   - Metrics are pre-aggregated strictly at `(session_id, session_created_at_ms)`
     grain before joining turns (`turn_cache_facts`) and MCP call facts,
     eliminating fact multiplication.
   - Live decisions run `decision_rule_insitu_v1`
     (`components/store/src/store/experiments/stats.rs`), verified against all
     20 canonical vectors in `insitu_v1_vectors.json` (synced with `blitz-mcp`):
     cohort-stratified Pearson chi-square SRM, 2,000-resample session-cluster
     bootstrap ratio-of-means and mean-difference CIs, exact Clopper-Pearson
     rare-event bounds, and planned-cell / horizon / coverage gates.

---

## Surfaces & operations

### HTTP API (`components/server-runtime/src/server/experiments_api.rs`)
- `GET /api/experiments`, `POST /api/experiments`
- `GET /api/experiments/{id}`, `PATCH /api/experiments/{id}`
- `GET /api/experiments/{id}/metrics`, `GET /api/experiments/{id}/assignments`
- `POST /api/experiments/{id}/pause`, `POST /api/experiments/{id}/fence`,
  `POST /api/experiments/{id}/clear-fence`, `POST /api/experiments/{id}/conclude`,
  `POST /api/experiments/{id}/debug-session`
- `GET /api/experiments/proposals`, `POST /api/experiments/proposals/{id}/approve`,
  `POST /api/experiments/proposals/{id}/reject`
- `GET /api/sessions/{id}/experiments`

### CLI (`cowboy experiments`)
- `cowboy experiments apply --file <spec.toml|json>` — declarative draft upsert
- `cowboy experiments list [--state ...] [--layer ...]`
- `cowboy experiments show <id>`
- `cowboy experiments report <id> [--mode preregistered|exploratory] [--provider ...]`
- `cowboy experiments approve <proposal_id> --reason "..."`
- `cowboy experiments reject <proposal_id> --reason "..."`
- `cowboy experiments pause <id> --reason "..."`
- `cowboy experiments fence <id> --reason "..."`
- `cowboy experiments clear-fence <id> --reason "..."`
- `cowboy experiments conclude <id> [--winner <arm>] --reason "..."`

### Matrix MCP (`control.*` `experiments.*`)
Registered in `components/server-runtime/src/agent_api/control.rs` and covered
by `contracts/agent-api-coverage.json` (invoke reads via `matrix.control.read`
and writes via `matrix_execute({action: "control.apply", operation, arguments: {name, input}})`):
- Reads: `experiments.list`, `experiments.read`, `experiments.metrics`,
  `experiments.assignments`, `experiments.proposals`,
  `experiments.session_assignments`
- Writes (`draft_and_pause` only): `experiments.create`,
  `experiments.update_draft`, `experiments.propose_transition`,
  `experiments.pause`, `experiments.create_debug_session`

### Web UI (Desktop & Mobile)
- **Desktop**: Control Center tab **Experiments** (shortcut `8`) —
  `web/src/ExperimentsPanel.tsx`, `web/src/ExperimentsDetailView.tsx`,
  `web/src/experimentsApi.ts`.
- **Mobile**: Settings → **Experiments** (`MobileSettingsRoutesView.tsx`).
- **Session Info**: Read-only `Experiment (<layer>)` badge in
  `web/src/composerSheet/SessionInfoSection.tsx` (hidden when unassigned).

---

## Extending for future experiments

When iterating on this framework (adding a new experiment layer, profile,
surface, or metric):

1. **New profile/surface in an existing layer (`cowboy_mcp` or `matrix_mcp`)**:
   - Register the profile/surface in `components/store/src/store/experiments/types.rs`
     (`is_valid_cowboy_mcp_profile`, `matrix_surface_to_path`,
     `matrix_surface_allowed_tools`, `arm_capability_key`, `resolved_target_for_arm`).
   - Wire launch-descriptor handling in `session_extensions.rs` and the owning
     runtime (`agent_mcp.rs` or `memory_relay.rs`).
   - Add readiness probe coverage before opening live traffic so missing
     endpoints mark sessions `ineligible` prior to hashing.
2. **Activating `prompt`, `cache_policy`, or `mcp_plugin` layers**:
   - The typed override structs (`PromptOverride`, `CachePolicyOverride`,
     `McpPluginOverride`) already exist in `types.rs` and are validated by
     `ExperimentSpec::validate`.
   - Extend `ExperimentExtensionOverrides` in `components/wire/src/experiment_wire.rs`
     with optional `#[serde(default, skip_serializing_if = "Option::is_none")]`
     fields (keeping `SessionExtensions.experiment` boxed).
   - Map assignments in `src/core/experiments.rs::apply_session_experiment_assignments`
     and enforce fail-closed safety-fence checks at the layer's dispatch point.
3. **New closed-vocabulary metrics**:
   - Keep `ExperimentMcpCallFact::sanitized` strictly closed-vocabulary (never
     log free-form strings).
   - Pre-aggregate at `(session_id, session_created_at_ms)` grain in
     `queries.rs` + `queries_metrics.rs`.
   - If modifying `decision_rule_insitu_v1`, update `blitz-mcp` reference
     evaluator + vectors first, sync `insitu_v1_vectors.json`, and verify
     `all_twenty_decision_rule_insitu_v1_spec_vectors_pass`.

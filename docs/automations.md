# Matrix Automations

Status: **Design finalized (Draft v4, post 3-round Codex Astra Max review); Step 0 & Phase 1A implementation in progress.**

Review trail (Codex Astra Max, `design: true`, `risk: "high"`, base `ce289058a4c7d1a22fb6c2c6d5d18926c85be1ce`):
- Round 1 (`call-68bc8a5aed241cfc3ff48dc8`): 35 findings (3 critical, 21 high, 11 medium) — addressed in Draft v2.
- Round 2 (`call-f6fc7097ac813a0480bfbcf1`): 34 findings (3 critical, 22 high, 9 medium) — addressed in Draft v3.
- Round 3 (`call-e0d862476278a107ddae3aae`): 31 findings (2 critical, 24 high, 5 medium) — all 31 addressed in Draft v4 below (post-Round-3; no 4th review round run).

Owner decisions incorporated:
- Feature name: **Automations**.
- Authoring contract (v1): per-automation context directory with strict declarative **`automation.jsonc`** (`cowboy.automation/v1` JSON IR) + explicit `check` / `stage` / `apply` + human browser approval; preserves a clean path to layer an optional TS DSL compiler (`defineAutomation(...) -> JSON`) in Phase 3 without changing Matrix core.
- Separate-product **Desktop** and **Mobile** UX.
- **Pragmatic Phase 1A baseline**:
  - **Workshop topology**: Keep Workshop's existing single-user (`operator`) deployment without splitting NixOS system accounts; explicitly opt into colocated `trusted_unattended` via host startup flag `--allow-colocated-trusted-unattended` with permanent UI disclosure.
  - **Phasing**: Ship Step 0 (reader floor) and Phase 1A MVP first (`automation.jsonc` + browser approval ceremony + SQL scheduler/fences/recovery + `read_only_offline` & `trusted_unattended` + `Continue in Session` + CLI/MCP + Desktop `SA` & Mobile Rail/Inbox); defer `cowboy-automation-sandbox.service` system preflight helper, `interactive_approval`, `allow_calls` subtree delegation, and live `Take Over` to Phase 1B.

---

## 1. Scope, Non-Goals, and Disambiguation

- **Goals**: Matrix-owned recurring and on-demand autonomous tasks across enrolled Machines and unattended-eligible Providers (`codex`, `claude-code`), with deterministic 0-token preflight gating, immutable verified execution inputs, two-phase CoW state checkpoints, dual-Machine launch-ledger admission, structured outcome triage (`quiet` / `completed` / `needs_attention` / `failed`), Web Push notifications, and interactive handoff.
- **Non-Goals (v1)**:
  - No TypeScript durable workflow runtime; no live filesystem watcher auto-activating edits.
  - **No Antigravity**: [the Antigravity admission contract](../specs/domains/accounts/provider-account-admission-and-acceptance.md#req-9d9b13-antigravity-work-remains-owner-scoped-and-bounded-by-admission) excludes Antigravity from unattended background jobs and auto-continue loops; fail closed at `check`, `stage`, `apply`, dispatch, and child-call delegation.
  - **No cross-account rotation or fallback** ([stable account identity](../specs/domains/accounts/provider-account-admission-and-acceptance.md#req-wnx0qs-stable-account-identity-is-independent-of-placement)).
  - No generic event/webhook triggers in v1 (Phase 3).
- **Disambiguation**:
  - `src/scheduler.rs` (`ScheduleWakeup` / `ArmDraft`): unchanged.
  - External Intake / Triggers (`external_intake.rs`, `session_triggers.rs`, `TriggerSessions.tsx`): unchanged. Never reuse External Intake's launcher (which selects the first active user and leaves `provider_account_id` unset). Automation runs live under **Automations**, excluded from human folders and Triggers.
  - Managed Calls (`docs/managed-agent-calls.md`): unchanged; read-only Automations define a parentless `automation_run` launch contract.
  - API Automation Credentials (`principal_class: "automation"`, `product_auth_api/login.rs`): unrelated auth tokens; Product Automations never mint or use them.

---

## 2. Identity, Host Wiring, Immutable Closure & Two-Phase Checkpoints

### 2.1 Identity & Storage Wiring (No Paths in `matrix-device.toml`)
- **Identity**: Opaque PK `id = auto_<ulid>`, owned by `owner_user_id`, with owner-local `UNIQUE(owner_user_id, slug)` (`^[a-z0-9][a-z0-9-]{0,62}$`).
- **Host Wiring (`docs/configuration.md`)**: Derived from Device `--state-dir` (`MATRIX_MACHINE_STATE_DIR`) + optional CLI/env host wiring `--automations-root` / `COWBOY_MACHINE_AUTOMATIONS_ROOT` (never stored in `matrix-device.toml`):
  - Optional managed drafts: `<automations_root>/<owner_user_id>/<automation_id>/` (or validated relative subdir inside an enrolled workspace).
  - Protected immutable staging root (owned by `cowboy-machine` core user / dedicated non-execution UID, never writable by execution or preflight UID): `<state-dir>/automations-staged/<automation_id>/<revision_id>/` (`0550`/`0440`, bind-mounted `MS_RDONLY | MS_NOSUID | MS_NODEV`).
  - Versioned state root: `<state-dir>/automations-state/<automation_id>/{versions/v<n>/, current -> versions/v<n>, staging/<run_id>/}` (per-automation cap: 64 MiB, 1,000 files).

### 2.2 Root-Anchored Capture & Zero-TOCTOU Execution
1. **Capture (`InspectAutomationDir`)**:
   - Verifies current owner & workspace authorization (`src/core/product_permissions.rs`) before reading any byte.
   - Anchors resolution at the enrolled workspace or managed root FD using Linux `openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_XDEV)` (or FD-by-FD `openat(O_NOFOLLOW | O_NONBLOCK)` with explicit `statx(STATX_MNT_ID)` mount-ID verification at every step — refusing hosts that support neither; no unsafe device-ID-only fallback).
   - Enforces `O_NONBLOCK`, `S_ISREG`, `nlink == 1` (rejecting symlinks, hard links, FIFOs, sockets, devices, mount crossings, `\0` NUL bytes) on all code paths. Caps: `automation.jsonc <= 64 KiB`, `prompt.file <= 128 KiB`, non-`state/` tree `<= 64 files` and `<= 512 KiB`.
2. **Immutable Revision Bundle & Enrollment Fingerprints**:
   - `automation_revisions` stores the complete reviewable context bundle (config + prompt + all scripts `<= 512 KiB`) plus resolved routing pinned to cryptographic Machine enrollment fingerprints: `(execution_machine_id, execution_machine_fingerprint, runtime_machine_id, runtime_machine_fingerprint, workspace_id, workspace_canonical_path, pinned_runtime_id, pinned_exec_sha256)`. Re-enrolling a Machine ID with a new key invalidates dispatch until human re-approval.
3. **Immutable Materialization & Pinned Interpreter Closure**:
   - Target Machine materializes approved bytes into `<state-dir>/automations-staged/<automation_id>/<revision_id>/` (atomic write + fsync + rename), verifies every file SHA-256, and mounts it read-only at `/run/cowboy-automation/context` (also serving Agent helpers when `preflight.enabled == false`).
   - `preflight` specifies `{ runtime: "<operator_pinned_id>", script: "scripts/preflight.ts", args: [...] }` (no `$PATH`, no workspace script paths). Machine opens the pinned runtime binary once (`O_RDONLY | O_CLOEXEC`), verifies SHA-256 on that open FD against `pinned_exec_sha256`, and invokes `fexecve(fd, ...)` with a closed allowlisted `envp`, trusted runtime config disabling auto-install and workspace preloads, and bundled dependencies inside `/run/cowboy-automation/context`.

### 2.3 Two-Phase CoW State Checkpoints & Crash Authorship
1. Before run start, target Machine initializes `staging/<run_id>/` as a complete CoW copy/reflink of `current` (`versions/v<base>`), recording `(base_state_version, base_digest)`.
2. After quiescing all writers (`cgroup.freeze` + confirmed process exit), target Machine walks from the `staging/<run_id>/` root FD via `openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_XDEV)` + `O_NONBLOCK`, admitting only bounded directories and singly-linked regular files (`S_ISREG && nlink == 1`), hashing the exact bytes streamed into `versions/v<base+1>/`.
3. If `staging_digest == base_digest` (including unchanged `quiet` runs), no new version is published (`unchanged(base_state_version)`).
4. Before renaming `current`, target Machine writes and fsyncs `.cowboy-checkpoint.json` (`{ automation_id, run_id, base_state_version, state_version: base+1, successor_digest }`) inside `versions/v<base+1>/`, verifies CAS on `base_state_version`, atomically swaps the `current` symlink (`symlink` + `rename` + dir `fsync`), and returns an idempotent `CommitStateCheckpoint` receipt before Controller CASes `settling -> terminal`, releases the primary-run slot, or emits notifications.
5. Crash recovery inspects `current/.cowboy-checkpoint.json`: if `run_id` matches, commit already won (fence cancellation and settle idempotently). Dispositions: `committed(v, digest)` | `unchanged(base_v)` | `discarded(base_v)` | `never_staged(base_v)`.

---

## 3. Declarative `automation.jsonc` (`cowboy.automation/v1`), Closed Matrix & Schedule Math

Parsed in Rust by stripping JSONC comments while preserving line/column coordinates, deserializing with `#[serde(deny_unknown_fields)]`, and validating against Service limits, the closed profile matrix, and runtime/target capability matrices with zero code execution.

```jsonc
{
  "schema": "cowboy.automation/v1",
  "slug": "provider-upgrade-audit",
  "title": "Weekly Provider Upgrade & Cache Audit",
  "description": "Audits upstream Provider releases and cache-miss telemetry.",
  "trigger": {
    "kind": "cron",
    "expr": "0 9 * * 1",
    "timezone": "Asia/Shanghai",
    "jitter_seconds": 60,
    "misfire": { "policy": "run_once_within", "window": "2h" },
    "overlap": "skip"
  },
  "target": {
    "machine": "workshop",
    "workspace": { "mode": "read_only_snapshot", "project": "cowboy", "branch": "main" }
  },
  "agent": {
    "provider": "codex",
    "account": null,
    "preset": "sol-6-2-medium",
    "skills": [],
    "execution_profile": "read_only_offline",
    "read_confinement": "strict_inputs",
    "cowboy_read_scopes": [],
    "allow_calls": false,
    "session_mode": "fresh_isolated",
    "timeout": "15m",
    "approval_timeout": null,
    "quota_policy": { "defer_above_used_percent": 80, "max_defer": "12h", "on_stale": "defer" }
  },
  "prompt": {
    "file": "PROMPT.md",
    "include_last_run_summary": true,
    "memory_topic": null
  },
  "preflight": {
    "enabled": true,
    "runtime": "bun",
    "script": "scripts/preflight.ts",
    "args": [],
    "cwd": "context_dir",
    "network": "enabled",
    "timeout": "2m",
    "quiet_exit_code": 10
  },
  "outcome": {
    "default_on_unparsed": "needs_attention",
    "notify_on": ["needs_attention", "failed"],
    "retention": { "quiet_ttl": "3d", "completed_ttl": "7d", "attention_ttl": "14d", "failed_ttl": "14d" }
  }
}
```

### 3.1 Closed Profile × Workspace × Access Matrix (Enforced at `check`, `stage`, and `dispatch`)
Every unlisted combination is rejected. `read_only_snapshot` is read-only at both mount and executor across all profiles. `preflight.cwd == "workspace"` is rejected when `workspace.mode == "context_only"`.

| `execution_profile` | Allowed `workspace.mode` | `read_confinement` | Preflight WS Mount | Agent WS Access | Cleanup Ownership | Extra Restrictions |
|---|---|---|---|---|---|---|
| `read_only_offline` | `context_only`, `read_only_snapshot` | `strict_inputs` (or `host_wide_acknowledged`) | None / RO | None / RO | Run-owned | `skills=[]`, `cowboy_read_scopes=[]`, `allow_calls=false`, `approval_timeout=null`, `memory_topic=null` |
| `interactive_approval` (P1B) | `context_only`, `read_only_snapshot`, `isolated_worktree` | `host_wide_acknowledged` (or `strict_inputs` if signed) | None / RO / RO (or approved RW) | None / RO / human-approved RW | Run-owned | `approval_timeout` required (`1m..1h`) |
| `trusted_unattended` | `context_only`, `read_only_snapshot`, `isolated_worktree`, `project_checkout` | `host_wide_acknowledged` only (`strict_inputs` rejected) | None / RO / RW / RW | None / RO / RW / RW | Run-owned except `project_checkout` = `shared_checkout` (never deleted/reset) | Non-colocated placement (or host startup flag `--allow-colocated-trusted-unattended`); mandatory re-approval on every digest change; `approval_timeout=null` |
| `workspace_write_unattended` (P2) | `context_only`, `isolated_worktree` | Sandbox-confined worktree + state | None / RW | None / sandbox RW | Run-owned | Signed `automation_workspace_write_v1` |

### 3.2 Schedule Anchor, Neutral Cursor Advancement, DST & Misfire
- Persist `schedule_anchor_ms`, nominal `next_slot_ms`, jittered `next_due_at_ms`, and `last_scheduled_slot_ms`.
- Jitter is deterministic from `SHA-256(automation_id || next_slot_ms)` and clamped strictly below `min(3600, min_interval_s - 1, cadence_s / 2 - 1)` so later slots cannot overtake earlier slots.
- Under `interval_anchor == "after_completion"`:
  - A scheduled run reaching terminal `quiet`/`completed`/`needs_attention`/`failed` sets `schedule_anchor_ms = finished_at_ms`.
  - A neutral scheduled outcome (`skipped_overlap`, `skipped_misfire`, `deferred_expired`, `cancelled`) advances `last_scheduled_slot_ms` atomically and sets `schedule_anchor_ms = max(schedule_anchor_ms, now_ms)` so the schedule never strands or re-picks a consumed slot.
  - Manual `run_now` does not alter `schedule_anchor_ms`; a queued scheduled follow-up advances the anchor on termination.
- Misfire compares `now_ms > next_due_at_ms + misfire.window` (never declaring missed between `next_slot_ms` and `next_due_at_ms`) and retains the latest single slot within `misfire.window`.
- Spring-forward DST gap coalesces all skipped slots and any colliding real post-gap slot at the same UTC instant into one slot; fall-back fold fires once on the first (pre-transition) UTC occurrence; backward clock steps never re-fire `<= last_scheduled_slot_ms`.

---

## 4. Security, Approval Boundary, Isolation & Launch Contract

### 4.1 Approval Authority & Single-Use Action-Bound Challenges
- Requires `product_auth_enabled == true` (refuses auth-disabled synthetic `Person`).
- Default policy refuses `trusted_unattended` whenever either `execution_machine` or `runtime_machine` shares an OS account / administrative trust boundary with the Controller (`colocated_trusted_unattended_refused`). Host startup flag `--allow-colocated-trusted-unattended` is the sole colocation exception (never TOML/MCP/UI), displaying a permanent UI disclosure.
- All privileged mutations (`approve`, `reject`, `apply --approve`, `resume` after `circuit_open`, `archive`) require an authenticated browser session (`owner_user_id`) + fresh step-up verification consuming a single-use challenge bound to `(challenge_id, owner_user_id, action, operation_id, automation_id, expected_revision_id?, expected_definition_digest?, expected_context_tree_digest?, expected_runtime_state, expected_pause_epoch, expires_at_ms)` inside the same turn of the automation's actor as the mutation.

### 4.2 Provisioned System Preflight Sandbox (Phase 1B)
- Because deployed `cowboy-machine` runs under per-user systemd, isolated preflight is provisioned via a narrowly authorized NixOS system helper service (`cowboy-automation-sandbox.service`) over a private root-owned Unix socket: dedicated unprivileged UID/GID inside `cowboy-background.slice/cowboy-auto-pf-<run_id>.service`, allowlisted `pivot_root` minimal rootfs, `CLONE_NEWPID|IPC|UTS|NS|NET`, `close_fds_except`, `PR_SET_NO_NEW_PRIVS`, `CapBnd=0`, seccomp blocking `AF_UNIX` connects outside private `/tmp`, private `CLONE_NEWNET` egress proxy/veth when `network == "enabled"`, and identity-accurate self-probe testing a Unix socket in the workspace. Hosts without the helper refuse isolated preflight cleanly.

### 4.3 Raw-Object Trusted Workspace Preparation
- Materialize `read_only_snapshot` directly from raw Git objects under Machine-owned isolated Git config (`GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL=/dev/null`, `-c core.attributesfile=/dev/null`, zero hooks/filters/process filters/lazy fetches), exporting regular files only (zero symlinks, FIFOs, or Unix sockets).

### 4.4 Signed Profiles, Parentless `automation_run` Binding, Delivery Fence & Child Calls
- **Downgrade-Safe Manifest Extension (Step 0)**: Add optional `automation_profiles` map to `RuntimeContract` in `cowboy-provider-sdk` (omitted when empty to preserve historical package fingerprints; leaves closed `managed_profiles` intact). Gate publication on active, recovery, and cold rollback readers plus `matrix config check` against every retained rollback binary.
- **Parentless Binding (`ExecutionBinding.phase = "automation_run"`, Step 0)**: Decoded by `ExecutionBinding::automation_run(&self)` while `decode()` and `managed_child()` fail closed on it so predecessor Controllers/brokers never grant ordinary Agent API access. Persist the full binding, `prepared_commit_sha`, `provider_generation_digest`, and `target_executor_digest` on `automation_runs` before preflight and verify exact equality at worker handoff.
- **Runner-Authenticated Delivery**: Controller-issued opaque `runner_delivery_token` bound to `(run_id, command_id, turn_id, worker_epoch, prompt_content_sha256)` checked across HTTP/WS/MCP/drafts/retries/`ScheduleWakeup`/supervisor and consumed atomically at native ACP handoff (disabling ACP implicit error retries and refusing current-turn steering).
- **Closed `automation_run` Grant Matrix**: Default-deny at `coordinator.rs`, every nested `matrix_read` op/resource, action dispatcher, receipt lookup, and MCP relay; inherited extension MCP suppressed; revalidated on every op. Baseline (MCP profiles): `matrix_status`, `automations.report_outcome` (own `run_id`+`turn_id`), `matrix_receipt(domain="automations")` (own `run_id`). `cowboy_read_scopes`: `"session"` -> own `session.{info,usage,events,history}`; `"models"` -> `api.help("models")`; `"usage"` -> own pinned `accounts.usage`; `"machines"` -> own execution/runtime summary. Phase 1B `allow_calls` constrains `root`/`sessions`/`child_session_id`, propagates `unattended_origin=true` (blocking Antigravity) & parent `read_confinement`, and preregisters all descendants in `automation_run_descendants` requiring confirmed cleanup on every terminal path.

---

## 5. Durable State, Admission, Fencing, Recovery & Bounds

### 5.1 The Automation Pack
- Every automation is one actor, `automation:<id>`, of the `automation` Pack (`contracts/actor-sdk-v1/automation/`). It holds the automation, its revisions, open approvals, stop fences, runs and operation receipts. `automation:index` names them all; `automation-body:<id>` holds the long text of one revision or run. Every rule about one automation's own state is in the Pack.
- `server/automations/ledger.rs` is the only caller. It checks what the Pack cannot see: grants, the runs of other automations, and the owner's quotas. One Controller lock makes these decisions one at a time. It is always taken before the Store and never held while a prompt or a network call is sent.
- An automation keeps its newest 100 ended runs (those nobody has seen are dropped last) and 100 receipts. An older run can still be read by its ID. The text of one revision is at most 1,000,000 bytes as JSON.
- A host offers Automations only if its Home runs the Pack (`pack_runtime.components`). Without it, lists are empty and every other call answers `503`.
- **Rows of earlier releases** (`automations` and its child tables) are not read or imported any more; only their IDs are compared at start. If one of them has no actor, automations do not open: nothing runs, nothing is changed, and each request says why (`automations_not_moved`). The rest of the Controller starts normally. A release that still imports can move them. To go back to an earlier release, remove the component first; that release continues with the old rows and does not know later changes.
- **After a restore** of the ledger from a backup, the start pauses every active automation before anything runs. Runs that waited are settled as `skipped` ("Not run: restored from a backup"), and runs that may still live are stopped. The owner gets one notice for all, and each automation shows `pause_reason: "restored from a backup"` until he resumes it. Automations made later run normally. If nobody could observe the ledger file at start, it counts as restored at every start.
- `automation_notification_prefs`, `web_push_subscriptions` and `web_push_subscription_capabilities` stay in SQL, because they belong to a browser and not to an automation.

### 5.2 Agents
- A revision carries a copy of the Agent it may run as, so nothing in the Agent tables can change what was approved. If the grant is narrower than the Agent, a private Agent revision with the same content is saved too.
- Editing an Agent restages its automations: the revisions are committed first and the Agent after them. If the Controller stops in between, the approved revision keeps running. The pending one can never be approved, and the next start or edit sets `restage_reason` for the owner.

### 5.3 Schedule, Capacity, Outcome Precedence & Artifacts
- **Schedule**: the actor asks for a wake at its next slot or retry. The wake only tells the Controller's scheduler to look. After downtime a missed slot runs at most once, and only if `misfire` asks for that (§3.2).
- **Start of a run**: the prompt is an effect that is tried once (`automation.start_run`). It waits behind the other prompts of the host and checks every gate again before it sends. What it would send is only in memory, so a restart never sends it later. An uncertain send is never repeated.
- **Capacity**: the ledger counts the runs of other automations under its lock and states them in the input; the Pack adds its own and decides.
- **4-Point Owner Reauthorization**: Re-evaluate active user, non-Viewer role, workspace authority, and runtime-local account admission at (1) capture/inspect, (2) workspace prep, (3) preflight dispatch, and (4) prompt handoff & child admission.
- **Overlap & Quota**: An automation has at most one run in a primary state (`admitted`, `deferred_quota`, `deferred_capacity`, `preflight_running`, `session_starting`, `running`, `awaiting_input`, `stopping`, `settling`) and at most one `queued_followup`. Every fresh blocking quota window wins unconditionally over `on_stale`; `on_stale` applies only when no fresh window blocks, with positive bounded backoff (`max(60s, exp<=15m)`) preserving `defer_expires_at_ms`.
- **Exhaustive Outcome Precedence & Bounds**:
  - Preflight outputs exclusively via bounded result FD (`<= 16 KiB` before decode; stdout/stderr `<= 64 KiB` each; `PreflightResultV1` closed schema). Any containment/runner error, timeout, OOM, signal, unconfirmed cleanup, non-zero exit != `quiet_exit_code`, overflow, malformed/truncated JSON, or `quiet_exit_code` with `{"changed": true}` maps deterministically to `failed`. Clean `quiet_exit_code` with empty FD or `{"changed": false}`, or clean exit `0` with `{"changed": false}`, maps to `quiet`. Clean exit `0` with empty FD or `{"changed": true}` proceeds to Agent turn.
  - Agent turn crash/timeout/refusal/unconfirmed stop -> `failed`. Clean `EndTurn` with valid `AutomationOutcomeV1` (`<= 16 KiB` raw bytes checked before JSON decode, `usage_json <= 4 KiB`, `error_detail <= 1 KiB`, `headline <= 140 chars`, `summary_md <= 8 KiB`, `artifacts <= 16`, `label <= 120 chars`, `target <= 1024 bytes`, depth `<= 8`, rejecting `\0`) -> reported outcome; malformed/oversized -> `failed` (`malformed_outcome_payload`); absent -> `outcome.default_on_unparsed` (`unstructured = true`).
- **Artifacts & Storage Budgets**: Quiesced nonblocking `openat2` streaming copy from `/run/cowboy-automation/artifacts/` enforcing `<= 4 MiB/file` and `<= 16 MiB/run` during streaming; owner+run-authorized downloads; clean `https://` allowlist for URLs. Per-owner and host-wide storage/inode budgets enforced in SQL/Device with GC preserving `current`, active, approved, and recovery-pinned objects.

---

## 6. Push v2, CLI, MCP, Desktop & Mobile UX, and Phased Rollout

- **Push v2 Rollback Safety (Step 0 + Phase 1A)**: Ship rollback-compatible SW decoder (`web/public/sw.js` accepting both `version: 1` session pushes and `version: 2` `destinationKind: "automation_run"` -> `/?automation=<id>&run=<runId>`) before enabling server v2 delivery; bind each push effect to `(endpoint, subscription_generation)` and recheck owner, generation, preferences, `seen_at_ms IS NULL`, and expiry on every retry; broadcast WS `automation_run_seen` on `Mark Seen`.
- **CLI (`cowboy automation ...`, `--format json`)**: `init`, `schema`, `check`, `diff`, `stage`, `list`, `show`, `runs`, `pause`, `run-now`, plus browser-ceremony-gated `apply --approve`, `approve`, `reject`, `resume` (after `circuit_open`), `archive`.
- **Matrix MCP (zero resident bytes)**: `matrix_read({help: "automations"})`, `automations.{list,get,runs,run_detail,triage}`; ordinary same-Machine `matrix_execute`: `check`, `stage` (`pending_approval`), `pause`, `run_now` (rate-limited, same Machine), `mark_seen`; `automation_run` grant: closed §4.4 matrix only.
- **Desktop & Mobile UX**:
  - **Desktop**: Sessions rail header unread badge + Sessions-group chord **`SA`** (`workspaceShortcuts.ts`, preserving `A` for Attach) + `Mod+Shift+P` Command Palette -> 3-pane Vim view (Roster | Run Timeline / Global Triage | Inspector with CAS Approve/Reject, full script diff, `Continue in Session`).
  - **Mobile**: 2-page pager (`Agent <-> Review`) untouched; one stable >= 44px row mounted in the moving Sessions rail (`mobileSpatialDrawer.ts`, not the peek), badge updates deferred during `holdStorePresentation`, drawer settles before opening full-screen sheet (Inbox + Automations with Edit-with-Agent via Phase 1A `automations.stage`).
- **Rollout Sequence**:
  - **Step 0 (Reader Floor)**: `cowboy-provider-sdk` additive `automation_profiles`, `ExecutionBinding` `phase = "automation_run"` reader & rejection floor, `Hub` exclusive prompt gate for `automation_run`, rollback-safe SW v2 decoder.
  - **Phase 1A (Core MVP)**: Migrations `0107`/`sqlite/0082` + `migration_policy.rs` + `copy.rs`, behavioral `[automations]` TOML (`enabled = false`), JSONC parser/validator/cron/capture + CLI, Controller scheduler + single-use browser approval ceremony + `read_only_offline`/`trusted_unattended` + HTTP/MCP + Desktop/Mobile UI.
  - **Phase 1B**: NixOS `cowboy-automation-sandbox.service`, `interactive_approval`, `allow_calls` subtree delegation, Machine-serialized `Take Over`.
  - **Phase 2**: `workspace_write_unattended`, `rolling_window`.
  - **Phase 3**: Optional `@cowboy/automation-sdk` TS DSL compiling to `cowboy.automation/v1` JSON IR + event triggers.

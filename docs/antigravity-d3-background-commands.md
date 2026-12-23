# Antigravity D3 Background Commands & Orchestrator Support (Stage 1 Design — Revision 9)

Status: **Design (Revision 9 — Ready for Implementation)** — Controller-owned Target Machine background commands + M2 `agy` Orchestrator safety, hardened across all review rounds (`cowboy-background.slice` true sibling with `MemoryHigh=infinity` & `56G + 20G = 76G` Workshop hard-limit budget in `critical-resources.nix`, synchronous `<= 5 s` `Start` admission confirmation, finite-limit `FragmentPath` self-probe, SHA-256 `Namespace` dir, core `cgroup.freeze`/`cgroup.kill` on child `task/`, PG-only `FOR SHARE`, `pass.rs:126`/`revocation.rs:54`/`completion.rs` revocation gates, capability-gated `background` schema, and `git+ssh` rev-to-rev `executorDigest` check).

## 1. Context & Architectural Ownership

Matrix's Antigravity parity roadmap (`docs/antigravity-parity-round-2.md` §D3) requires complete, uncompromised cross-turn background command execution on the Target Machine, plus safe support for `agy 1.5.20`'s native dual-model Orchestrator models (`gemini-pro-orchestrator-neon`, `gemini-pro-orchestrator`, `gemini-pro-orchestrator-argon`).

Earlier drafts (Revisions 1–3) placed cross-turn state inside the ephemeral Studio runtime worker and `execution_host` keeper over a new `Runtime 11` wire protocol. Revisions 4–9 move ownership cleanly onto Matrix's existing authority boundaries:

- **Controller** is the single durable source of truth (`background_commands` + `background_command_notices` tables in PostgreSQL/SQLite), reusing Matrix's authenticated `matrix_execute` / `matrix_read` / `matrix_receipt` Agent API gateway and `managed_call_notices`-parity durable notice delivery state machine.
- **Target Machine** (`cowboy-machine`) runs a standalone `background_commands::Manager` over an additive `Machine 57` command/event family — completely independent of `execution_host` keeper, `execution.sock`, Studio worker state, and `Runtime` protocol (`Runtime` remains at `10`).
- **Antigravity Facade (`antigravity-acp`)** stays thin: foreground `RunCommand` stays 100% unchanged on turn-scoped `execution_host` `process/start`; background `RunCommand({ background: true })`, `RunCommand({ command_id: "bg-..." })`, and `StopCommand({ command_id: "bg-..." })` route through the session's existing authenticated `cowboy` MCP (`matrix_execute`) after `proxy.mjs` exact-payload Plan-mode authorization (and `background` is advertised on `RunCommand` only when Controller reports `commands` support).
- **Lifetime, resource-isolation & process-tree contracts (explicit)**:
  1. **True sibling `cowboy-background.slice` (NOT nested under `cowboy-agents.slice`, NEVER inside `cowboy-machine.service`)**: every background job runs inside its own transient systemd user service (`cowboy-bg-<command_id>.service`) placed in **`cowboy-background.slice`** (a true sibling of `cowboy-agents.slice` under `cowboy.slice`, because systemd derives slice hierarchy from `-`). Following Workshop's established policy (`columbus/machines/workshop/nixos/services/cowboy/default.nix:411-426`), both slice and units set **`MemoryHigh=infinity`** (no `MemoryHigh` reclaim throttling) and hard **`MemoryMax=20G`**, **`MemorySwapMax=2G`**, **`TasksMax=4096`** (slice) / **`2048`** (unit), **`OOMPolicy=kill`**, **`CPUWeight=50`**. Background usage stays completely outside `cowboy-agents.slice` headroom (`machine_cli/host_resources.rs:53-55, 104`), cannot OOM-kill `cowboy-machine`, and **survives `cowboy-machine` upgrades and restarts**.
  2. **Self-contained per-job supervisor (`matrix-machine --bg-runner`)**: runs as the transient unit's main process, launches the contained job inside a delegated child **`task/`** sub-cgroup (using core `cgroup.freeze` / `cgroup.kill` without writing `subtree_control` on the unit root), independently enforces hard `deadline_ms` TTL, streams bounded `256 KiB` head+tail output to `output/<id>.out`, and atomically writes `results/<id>.json` (`schema: 1`) on exit.
  3. **Top-level shell exit terminates the job tree**: inside the job's PID namespace, a minimal Rust PID-1 init supervises `[shell, "-c", command]` as PID 2; when the top-level shell exits, PID 1 reports the exact exit code over a status pipe and exits, causing the kernel to `SIGKILL` remaining descendants (`cmd &`). Commands meant to stay alive must keep their top-level shell waiting (e.g., `cargo test`, `nix build`, `cmd1 & cmd2 & wait`).

---

## 2. Scope & Non-Goals

### In Scope (Stage 1)

1. **M1 — D3 Cross-Turn Target Background Commands**:
   - Cross-turn background shell commands on the session's authoritative Target Machine in sibling `cowboy-background.slice` transient units (`MemoryHigh=infinity`, hard `MemoryMax=20G`), with Target-enforced hard TTL expiry, bounded persistent output (`256 KiB` head+tail), and cooperative defense-in-depth containment (`unshare(CLONE_NEWUSER | CLONE_NEWNS | CLONE_NEWCGROUP | CLONE_NEWPID)` + minimal PID-1 init + fresh `/proc` + disk-backed per-job `/tmp` + shared host `/tmp/cowboy-gate-slots` bind mount + read-only masks over Matrix Machine state and control sockets).
   - **Fast synchronous Start confirmation (`<= 5 s`) + single durable completion delivery path**: `commands.start` waits synchronously on the control lane ONLY for Target Machine's spawn acknowledgement (`<= 5 s`, never waiting for command completion!). Pre-spawn refusals return immediately to the caller without stranding a `starting` row; timeout returns `UncertainEffect` while the detached task + 30 s online Reconcile settle any late outcome (converting any post-return refusal into `failed` + `enqueued` notice). Once running, Target Machine ALWAYS emits `BackgroundCommandTerminal` on exit and Controller ALWAYS commits terminal + `background_command_notices(state = 'enqueued')`.
   - SHA-256 hashed `Namespace`-scoped owner-bound Target Machine state (`state_dir/bg-commands/<sha256_namespace>/`), staged-temp + `renameat2(RENAME_NOREPLACE)` atomic claims with 7-day GC, single-writer manifest/result separation (`schema: 1`), retryable startup self-probe verifying real `cowboy-background.slice` `FragmentPath` and finite limits, full 30 s online Reconcile (ALL `running` rows) + 10 m `include_all_manifests: true` sweep, and split control/wait Machine concurrency lanes.
   - Atomic revocation & account-control serialization across `provider_account_registries` (`UPDATE ... SET revision = revision`), `provider_account_controls` (`FOR SHARE` on PostgreSQL; implicit write lock on SQLite), `pass.rs:126`, `server-accounts/.../revocation.rs:54`, and `store/.../revocation/completion.rs:13-64`; Clear CAS against `session_widget_clears.generation` under `order_session_clear` in `session_metadata.rs:269`; async local/bound Close confirmation; `NOT EXISTS` session-purge guard + PostgreSQL rollback compatibility.
2. **M2 — `agy` Orchestrator Safety & Gating**:
   - Conservative account-wide (`None`) quota-group attribution for `orchestrator` models in `components/store/src/account_controls.rs` (`quota_group`, line 261) and `components/provider-runtime/packages/antigravity-acp/subagents.mjs`.
   - Turn-bound 429 refusal scoping (`TurnEnd` carries the turn's dispatched model rather than re-reading a post-switch converged session model).
   - Static derivation of `agy` build from the session's pinned Antigravity Provider release manifest (`plugins/antigravity/provider.json:289-294`) with zero-outage legacy handling + plugin-first rollout + account+build-scoped acceptance gate.

### Non-Goals (Deferred to Subsequent Stages)

- Foreground turn-scoped `RunCommand` (`background !== true`, non-`bg-` command IDs) remains unchanged on `execution_host`.
- Stage 2 (Complete Subagents), Stage 3 (Matrix-hosted Swarm), and Stage 4 (Target-hosted `run_workflow`) belong to separate follow-up branches.

---

## 3. M1 Architecture: End-to-End Call Flow

```text
agy (Studio sandbox)
  └─ mcp_matrix_RunCommand({ command, background: true, timeout_seconds })
       │  (`background` advertised only when Controller reports `commands` capability)
       ▼
antigravity-acp/proxy.mjs
  └─ Validate & freeze canonical payload (strict boolean `background`, enforce subagent facade policy)
  └─ Plan-mode / permission approval against exact frozen payload (`RunCommand` always requires approval in plan mode)
       │
       ▼
antigravity-acp/facade.mjs
  └─ Refuse managed calls & child subagents (`session.parent !== undefined` refused in RunCommand & matrix_execute("commands.*"))
  └─ Re-check `assertAuthorizedBeforeEffect`
  └─ Route via existing authenticated `cowboy` MCP (`extensions.call("matrix_execute", ...)`)
       │  action: "commands.start" | "commands.read" | "commands.stop"
       │  operation: "bg-start-<uuid>" (idempotent)
       ▼
Controller Agent API (`components/server-agent-api/src/server/agent_api/actions.rs`)
  └─ Verify ordinary unmanaged root session, not fenced by `ClearedWorkers`,
     `PermissionBehavior` + confirmed `current_mode_update` gate,
     per-session/owner budgets, target Machine protocol >= 57 & `background_commands_ready == true`
  └─ Single atomic SQL tx:
     ├─ Lock `provider_account_registries` (`UPDATE ... SET revision = revision WHERE owner_user_id = $1`, matching `native_admission.rs:378`)
     │  and verify `account.enabled && !account.revoking`
     ├─ For governed Antigravity accounts: lock `provider_account_controls` (`FOR SHARE` on PostgreSQL;
     │  SQLite already holds the DB write lock from the preceding UPDATE) and verify not stopped/suspended/blocked
     ├─ Capture `clear_generation` from `session_widget_clears.generation`
     └─ Commit `background_commands(state='starting')` BEFORE Machine dispatch
  └─ Detached task dispatches `Start` on control lane; caller awaits Target spawn ack up to 5 s:
     ├─ Target acks `Running`: commit `running`, return `{ command_id, status: "running", deadline_ms }`
     ├─ Target refuses pre-spawn (`invalid_cwd`, `workspace_mismatch`, capacity, tombstone): commit `failed`, return error synchronously
     └─ Timeout / disconnect (`> 5 s`): return `UncertainEffect` (detached task + 30 s online Reconcile settle any late ack or refusal -> `failed` + `enqueued` notice)
       │
       ▼  Machine 57 (`MachineCommand::BackgroundCommand`, split 16-permit control lane / 16-permit wait lane)
Target Machine (`components/machine/src/background_commands/`, SHA-256 `Namespace`)
  └─ Enforce Machine-wide concurrent cap (`MAX_CONCURRENT_PER_MACHINE = 8`, configurable)
  └─ Resolve authoritative `workspace_root` from Machine's own `execution_manager` binding ledger
     (or verified leaf session workspace under `worktree_roots` for local sessions)
  └─ Acquire per-command_id lock + staged-temp + `renameat2(RENAME_NOREPLACE)` claim (`claims/<id>.claim` = "started")
  └─ Validate canonical `cwd` within authoritative `workspace_root`
  └─ Write & fsync `manifests/<id>.json` (`schema: 1`, owned exclusively by Manager)
  └─ Launch transient unit `cowboy-bg-<id>.service` in sibling `cowboy-background.slice`
     (`Delegate=yes`, `KillMode=control-group`, `OOMPolicy=kill`, `MemoryHigh=infinity`, `MemoryMax=20G`, `MemorySwapMax=2G`, `TasksMax=2048`, `CPUWeight=50`)
     running `matrix-machine --bg-runner`:
     ├─ Returns `StartResponse::Running` synchronously upon verified pre-exec gate (< 5 s)
     ├─ Enforces independent hard `deadline_ms` TTL & streams bounded 256 KiB output to `output/<id>.out`
     ├─ Bind-mounts per-job disk scratch dir onto `/tmp` (`TMPDIR=/tmp`, NO `XDG_RUNTIME_DIR`!) and bind-mounts
     │  host `/tmp/cowboy-gate-slots` rw onto `/tmp/cowboy-gate-slots` (exact parity with foreground `RunCommand`!)
     ├─ Places minimal PID-1 init inside delegated child sub-cgroup `task/` (core `cgroup.freeze`/`cgroup.kill`,
     │  no `subtree_control` write on unit root) with `unshare(CLONE_NEWUSER|CLONE_NEWNS|CLONE_NEWCGROUP|CLONE_NEWPID)`,
     │  fresh `/proc`, read-only masks over `/sys/fs/cgroup`, `/run/user/<uid>`, `/run/cowboy`, `canonicalize(state_dir)`,
     │  external Machine sockets, close extra fds, post-mask `chdir`, `PR_SET_NO_NEW_PRIVS`,
     │  host-side `/proc/<pid>` verification gate; PID 1 supervises `[shell, "-c", command]` as PID 2
     └─ Writes atomic `results/<id>.json` (`schema: 1`) on exit / expiry / stop and cleans up scratch dir;
        Manager imports `results/<id>.json` into `manifests/<id>.json` and emits `MachineEvent::BackgroundCommandTerminal`
       │
       ▼  Detached Controller settlement + 30s online Reconcile (ALL `running` rows) + 10m full-manifest sweep
Controller (`components/server-runtime/src/server/background_commands/`)
  └─ ALWAYS commits terminal + `background_command_notices(state='enqueued', completion_id='bg-command-notice:<id>')`
     under `order_session_clear(session_id)` + SQL CAS on `session_widget_clears.generation`
  └─ Enqueues ONE metadata-only wakeup notice through generalized `managed_call_notices` dispatch engine;
     explicit post-terminal `commands.read` (via `matrix_execute`) or `commands.stop` withdraws pending notice
```

---

## 4. Target Machine Runner, Resource Isolation & Containment (`components/machine/src/background_commands/`)

### 4.1 Threat Model & Resource Isolation

**Explicit Threat Model (Non-Adversarial Same-UID Workspace Trust — Option 1 Parity)**:
Background workspace commands execute as the Target Machine's unprivileged OS user (e.g., `operator` UID 1000 on Workshop) under the same same-UID trust model as foreground `RunCommand` (`docs/antigravity-user-mcp-r2-design.md` Option 1). Developer builds (`git`, `nix develop`, `cargo`, `bun`, `ssh`, `gh`, local dev/test servers) require user toolchains under `/home` and normal loopback/network connectivity, so `/home` is intentionally NOT masked and `CLONE_NEWNET` is intentionally NOT used.

Target Machine containment provides **cooperative defense-in-depth plus hard cgroup v2 resource isolation** (NOT an adversarial security sandbox against a hostile same-UID payload):
1. Isolates aggregate and per-job memory, swap, PIDs, and CPU from both `cowboy-machine.service` AND interactive `cowboy-agents.slice` workers via a true sibling **`cowboy-background.slice`**;
2. Preserves Workshop's host-wide build-gate throttling (`justfile:1315-1338` `/tmp/cowboy-gate-slots`) and disk-backed `TMPDIR` without exposing `/run/user/<uid>/bus` or host `/tmp` control sockets;
3. Prevents accidental inspection/tampering with Matrix Machine state (`state_dir`), credentials/identity keys, `execution_host` contracts/sockets, runtime `/tmp` sockets, and telemetry sockets;
4. Guarantees deterministic process-tree termination, signal forwarding, zombie reaping, and cgroup cleanup on TTL expiry, `Stop`, `Clear`, `Close`, or account revocation.

### 4.2 True Sibling `cowboy-background.slice`, Workshop 93 GiB Budget & Headroom (Fixing R8-#1, #3, #5)

- **True sibling slice `cowboy-background.slice` under `cowboy.slice` (Columbus NixOS prerequisite in §8)**:
  - Because systemd determines slice hierarchy from `-` in the slice name, a slice named `cowboy-agents-bg.slice` would nest inside `cowboy-agents.slice` and push interactive workers past their `MemoryHigh=48G` ceiling.
  - Instead, Workshop defines **`cowboy-background.slice`** (a true sibling of `cowboy-agents.slice` directly under `cowboy.slice`!) with Workshop's proven hard-cap policy (`columbus/machines/workshop/nixos/services/cowboy/default.nix:411-426` — **`MemoryHigh=infinity`** to avoid 2-hour 90% PSI throttling stalls!):
    - `MemoryAccounting=true`
    - `MemoryHigh=infinity`
    - `MemoryMax=20G`
    - `MemorySwapMax=2G`
    - `TasksMax=4096`
    - `CPUWeight=50`
  - **Explicit Workshop 93 GiB host hard-limit budget (`columbus/machines/workshop/nixos/services/critical-resources.nix:138-142`)**:
    - Workshop's `critical-resources.nix` currently sets `cowboy-agents.slice` hard `MemoryMax=64G` (alongside `MemoryHigh=48G`, `MemorySwapMax=4G` in `services/cowboy/default.nix:388-403`; observed live peak 52.2 GB).
    - To keep combined task hard limits **`<= 76G`** (reserving `>= 17 GiB` of Workshop's 93 GiB RAM for Controller, PostgreSQL, GNOME, rootless docker, and OS), Step 1 updates `critical-resources.nix` using **Option A**:
      - Lower `cowboy-agents.slice` hard `MemoryMax` from `64G` to **`56G`** (~60.1 GB, above the 52.2 GB peak; verify live `memory.current` before activation per `critical-resources.nix`'s pre-activation rule);
      - Configure sibling `cowboy-background.slice` with `MemoryHigh=infinity`, hard **`MemoryMax=20G`**, `MemorySwapMax=2G`, `TasksMax=4096`, `CPUWeight=50`;
      - Hard-limit sum: **`56G + 20G = 76G`**. Activation checks in `critical-resources.nix` verify **both** slices (`cowboy-agents.slice` and `cowboy-background.slice`).
  - **Headroom reporting (`machine_cli/host_resources.rs:53-55, 104`)**: `cowboy-background.slice` is intentionally **excluded** from `cowboy-agents.slice` interactive worker headroom reporting — background builds are bounded independently by `cowboy-background.slice`'s 20 GiB hard cap and never prematurely hibernate interactive sessions or block worker launches.
  - Studio is runtime-only (per `AGENTS.md`) and never runs Target Machine background commands.
- **Per-job transient systemd user service**:
  ```text
  systemd-run --user --quiet --collect --service-type=exec \
    --property=Restart=no \
    --property=KillMode=control-group \
    --property=OOMPolicy=kill \
    --property=TimeoutStopSec=15s \
    --property=Delegate=yes \
    --property=Slice=cowboy-background.slice \
    --property=MemoryHigh=infinity \
    --property=MemoryMax=20G \
    --property=MemorySwapMax=2G \
    --property=TasksMax=2048 \
    --property=CPUWeight=50 \
    --unit=cowboy-bg-<command_id> \
    matrix-machine --bg-runner --protocol 1 --spec <spec_path>
  ```
  - **Machine-wide global concurrency cap**: `MAX_CONCURRENT_PER_MACHINE = 8` (default, configurable in Machine config), enforced atomically inside `Manager`.
- **Delegated child `task/` sub-cgroup without writing `subtree_control` (Fixing R8-#5)**:
  - `--bg-runner` stays in the unit's root cgroup and creates a child directory **`task/`** inside the unit's delegated cgroup directory, placing the contained child into `task/cgroup.procs`.
  - `--bg-runner` does **NOT** write `cgroup.subtree_control` on the unit root (which would fail with `EBUSY` under cgroup v2's no-internal-processes rule because `--bg-runner` itself occupies the unit root). Memory/swap/PID/CPU limits are enforced by systemd on `cowboy-bg-<id>.service` and `cowboy-background.slice`; `--bg-runner` uses only core cgroup v2 control files (**`task/cgroup.freeze`** and **`task/cgroup.kill`** / `task/cgroup.procs`), which work without enabling controllers and never freeze `--bg-runner` itself!

### 4.3 Disk-Backed `/tmp`, Exact `/tmp/cowboy-gate-slots` Parity, & Minimal PID-1 Init

Inside `matrix-machine --bg-runner` (zero changes to root-owned `/run`, zero `XDG_RUNTIME_DIR`!):

1. **Disk-backed per-job `/tmp` + host `/tmp/cowboy-gate-slots` bind mount**:
   - Ensures host `/tmp/cowboy-gate-slots` exists (`mkdir_p`, mode `0700`, verified owned by current UID and not a symlink!) — the exact directory used by foreground `RunCommand` (`components/store/src/execution_target_environment.rs:6-19` omits `XDG_RUNTIME_DIR`, so `justfile:1323` resolves `${XDG_RUNTIME_DIR:-/tmp}/cowboy-gate-slots` to `/tmp/cowboy-gate-slots`).
   - Creates a per-job disk scratch directory `<machine_tmpdir>/cowboy-bg-tmp/<command_id>` (`0700`, under Machine's disk-backed `TMPDIR` — never RAM `tmpfs`).
   - Inside PID 1's mount namespace:
     1. Opens an `O_PATH | O_DIRECTORY` fd to host `/tmp/cowboy-gate-slots`.
     2. Bind-mounts (`MS_BIND | MS_REC`) `<machine_tmpdir>/cowboy-bg-tmp/<command_id>` onto `/tmp` — completely hiding all host `/tmp` same-UID control sockets (`/tmp/cw-code-*/adapter.sock`, `/tmp/codex-daemon-<uid>`, `/tmp/cowboy-claude-stage-*/s`, `/tmp/cowboy-sccache.*/server.sock`).
     3. Creates `/tmp/cowboy-gate-slots` inside the private `/tmp`, bind-mounts (`MS_BIND`) the pre-opened host `/tmp/cowboy-gate-slots` fd read-write onto `/tmp/cowboy-gate-slots`, and closes the `O_PATH` fd immediately.
   - Environment sets `TMPDIR=/tmp` and strips `XDG_RUNTIME_DIR` (matching foreground `RunCommand`; per-invocation sccache sockets from `justfile:1357` land cleanly inside the job's private disk-backed `/tmp`).
2. **Minimal PID-1 init & complete mask set**:
   - `--bg-runner` forks the unshare bootstrapper inside `task/` (`unshare(CLONE_NEWUSER | CLONE_NEWNS | CLONE_NEWCGROUP | CLONE_NEWPID)`, `setgroups=deny`, 1:1 `(uid, gid)` map, `PR_SET_CHILD_SUBREAPER`), which forks **PID 1** (minimal Rust init):
     - `mount(NULL, "/", NULL, MS_REC | MS_PRIVATE, NULL)`.
     - Fresh `proc` on `/proc` (`MS_NOSUID | MS_NODEV | MS_NOEXEC`), hiding host PIDs and `/proc/<machine_pid>/root`.
     - Disk-backed private `/tmp` + rw `/tmp/cowboy-gate-slots` bind mount.
     - Empty read-only `tmpfs` (`size=4k,mode=0555,ro,nosuid,nodev,noexec`) over:
       1. `/sys/fs/cgroup`
       2. `/run/user/<uid>`
       3. `/run/cowboy` (whenever `/run/cowboy` exists, hiding `/run/cowboy/provider-usage.sock` at `machine_cli.rs:370`)
       4. `canonicalize(state_dir)` (with single-leaf authorized worktree bind-passthrough ONLY when the Target-verified workspace resides strictly under `canonical_state_dir/worktrees/<session-leaf>`, closing all `O_PATH` fds before remounting `canonical_state_dir` read-only)
     - Read-only `/dev/null` bind-mounts over any configured external Machine socket (`broker --socket`, `provider_usage_socket`, `zed_adapter_socket`, `code_adapter_socket`).
     - **Strictly AFTER all masks**: `close_range` / `O_CLOEXEC`, `chdir(canonical_cwd)`, `prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0)`, sync `"ready"` -> await `"go"`.
     - Host-side pre-exec verification gate inside `--bg-runner` inspects `/proc/<pid>/{cgroup,ns/{user,mnt,cgroup,pid},mountinfo,cwd,fd,status}` from outside BEFORE sending `"go"`.
     - After `"go"`, PID 1 spawns `[shell, "-c", command]` as **PID 2** in its own process group, forwards `SIGTERM`/`SIGINT`/`SIGHUP` to PID 2's process group, reaps zombies, and writes the exact exit status to `--bg-runner`'s status pipe when PID 2 exits.
3. **Retryable Self-Probe Verifying Real Configured Slice (Fixing R8-#3)**:
   - At `cowboy-machine` startup and whenever `background_commands_ready == false`, `Manager` runs the containment self-probe with bounded exponential backoff (`5s -> 10s -> 30s -> 60s` cap):
     1. First queries `systemctl --user show cowboy-background.slice -p FragmentPath -p MemoryMax -p MemorySwapMax -p TasksMax` and **fails closed** unless `FragmentPath` is non-empty (proving a real configured slice unit file exists, preventing systemd's auto-created unlimited slice fallback on unconfigured hosts!) AND `MemoryMax`, `MemorySwapMax`, and `TasksMax` are all finite numeric values (`!= infinity` and `!= max`).
     2. Then launches a disposable `cowboy-bg-probe-<uuid>.service` under `cowboy-background.slice` verifying PID-1 init, `/proc`, disk-backed `/tmp`, `/tmp/cowboy-gate-slots`, mask verification gate, signal forwarding, and `task/` freeze/kill cleanup.
   - Whenever `background_commands_ready` transitions `false -> true`, `cowboy-machine` immediately reports updated capabilities to Controller for zero-touch reboot convergence.

### 4.4 SHA-256 `Namespace` State, Atomic `renameat2` Claims & Versioned Runner Protocol (Fixing R8-#4)

- **SHA-256 hashed `Namespace` directory** (mirroring `machine_cli/execution.rs:198-206`, fixing R8-#4):
  - Because `namespace.rs:28-30` permits `/` and `..` in `valid_id`, Target Machine NEVER interpolates raw `service_id` into filesystem paths. Instead, it hashes `(service_id, machine_id)` with SHA-256 to derive `state_dir/bg-commands/<sha256_namespace>/` and stores literal `(service_id, machine_id)` inside `owner.json`. Re-enrolling a Machine to another Controller opens a distinct namespace and never touches foreign manifests or units.
  - Subdirectories (all `0700`): `claims/`, `specs/`, `manifests/`, `results/`, `output/`.
- **Crash-safe atomic claims (`renameat2(RENAME_NOREPLACE)`)**:
  - Under an in-process per-`command_id` mutex, `Manager` writes the full JSON claim (`{"schema":1,"kind":"started"|"tombstone","at_ms":...}`) to `claims/.tmp-<uuid>`, `fsync`s it, then atomically moves it to `claims/<command_id>.claim` via `renameat2(AT_FDCWD, tmp, AT_FDCWD, dst, RENAME_NOREPLACE)` (removing `tmp` on `EEXIST`), followed by `fsync` on `claims/`.
  - `Purge` records `purged_at_ms`; both purged `"started"` claims and `"tombstone"` claims are swept after 7 days.
- **Single-writer separation & versioned protocol (`schema: 1`, `--protocol 1`)**:
  - `Manager` exclusively writes `specs/<id>.json` (`schema: 1`) and `manifests/<id>.json` (`schema: 1`); `--bg-runner` exclusively writes `output/<id>.out` (`256 KiB` head+tail) and `results/<id>.json` (`schema: 1`, atomic temp+fsync+rename).
  - `Manager` imports `results/<id>.json` into `manifests/<id>.json` on runner exit and during `Manager::recover()` on Machine restart; supports reading `schema == 1` across upgrades and fails closed on unknown future schemas.
  - Terminal manifests (`manifests/<id>.json`) are never deleted by GC until Controller sends `Purge`; under disk pressure (`128 MiB` spool cap or `24h` post-terminal age), GC evicts only `output/<id>.out` and marks `output_evicted: true`.

### 4.5 Authoritative `workspace_root`, `cwd`, and Environment Validation

- **Target-authoritative `workspace_root`**: remote-execution sessions are verified against `execution_manager`'s own `(session_id -> binding.workspace)` ledger (`workspace_mismatch` on discrepancy); local-execution sessions are validated against Target Machine's `workspaces` registry and strict leaf session worktrees under `worktree_roots` (`machine_cli.rs:3760-3779`), refusing `/`, `canonical_state_dir`, any `worktree_root` container dir, or any masked path.
- **`cwd`**: canonicalized on Target Machine; refused (`invalid_cwd`) unless equal to or a descendant of `canonical_workspace_root` and outside masked paths.
- **Closed positive-allowlist environment**: `crate::execution_target_environment::BASE` + Machine operator `extra_environment` + `worktrees.storage_environment(...)` (`machine_cli/execution.rs:990-1015`), setting `TMPDIR=/tmp`, stripping `XDG_RUNTIME_DIR`, `MATRIX_CALL_CONTEXT`, all `COWBOY_*`, `DBUS_*`, `SYSTEMD_*`, `BASH_ENV`, `ENV`, `NODE_OPTIONS`, `LD_PRELOAD`, `LD_LIBRARY_PATH`, capped at `execution_target_environment::MAX`.

---

## 5. Wire Protocol, Controller Store, & Notice Engine

### 5.1 Additive `Machine 57` Protocol & Split Concurrency Lanes

- Bump `MACHINE_PROTOCOL_VERSION` from `56` to `57` (`pub const BACKGROUND_COMMANDS_PROTOCOL_VERSION: u16 = 57;`); `Runtime` stays at `10`.
- Add `components/wire/src/machine_protocol/background_command.rs`:
  - `#[serde(default)] pub background_commands_ready: bool` on Machine hello & capability updates.
  - `MachineCommand::BackgroundCommand { request_id: String, command: background_command::Command }`:
    - Control/fast lane (`16` permits): `Start { command_id, session_id, account_id, workspace_root, source_path, cwd, command, deadline_ms }` (waits ONLY for verified spawn ack, NOT command completion!), `Stop { command_id, reason }`, `StopScope { scope: Scope, reason }`, `Reconcile { expected_ids: Vec<String>, include_all_manifests: bool }`, `Purge { command_id }`.
    - Wait lane (`16` permits): `Read { command_id, offset, max_bytes, wait_ms }` (`wait_ms <= 30_000`, `max_bytes <= 65_536`).
  - `MachineEvent::BackgroundCommandResponse { request_id: String, response: Box<background_command::Response> }`
  - `MachineEvent::BackgroundCommandTerminal { report: Box<background_command::TerminalReport> }`
- Both lanes (`background_command_controls` and `background_command_waits`) are independent of `execution_calls` (64 permits at `machine_connection.rs:894`).

### 5.2 Additive Durable Schema, Guarded Cascade, & Rollback

Paired additive migrations in `migrations/` (PostgreSQL) and `migrations/sqlite/` (SQLite), registered in `src/migration_policy.rs` and `components/store/src/store/copy.rs`:

1. **`background_commands`**: `command_id TEXT PRIMARY KEY` (`bg-<uuid>`), `session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE`, `owner_user_id TEXT NOT NULL`, `provider_account_id TEXT NOT NULL`, `target_machine_id TEXT NOT NULL`, `operation_id TEXT NOT NULL` (`UNIQUE (session_id, operation_id)`), `args_hash TEXT NOT NULL`, `clear_generation BIGINT NOT NULL` (from `session_widget_clears.generation`), `command_preview TEXT NOT NULL`, `cwd TEXT NOT NULL`, `state TEXT NOT NULL CHECK (state IN ('starting', 'running', 'stopping', 'completed', 'failed', 'expired', 'stopped', 'interrupted'))`, `cleanup_state TEXT NOT NULL CHECK (cleanup_state IN ('pending', 'confirmed', 'unconfirmed'))`, `exit_code INTEGER`, `reason TEXT`, `output_preview TEXT` (`<= 32 KiB`), `output_total_bytes BIGINT NOT NULL DEFAULT 0`, `output_truncated BOOLEAN NOT NULL DEFAULT FALSE`, `created_at_ms BIGINT NOT NULL`, `started_at_ms BIGINT`, `deadline_ms BIGINT NOT NULL`, `finished_at_ms BIGINT`, `updated_at_ms BIGINT NOT NULL`. All text columns sanitized via lossy UTF-8 + `strip_nul` (`components/store/src/store.rs:400,426`).
2. **`background_command_notices`** (exact parity with `managed_call_notices` in `migrations/0088_managed_call_notices.sql`): `completion_id TEXT PRIMARY KEY` (`bg-command-notice:<command_id>`), `command_id TEXT NOT NULL UNIQUE REFERENCES background_commands(command_id) ON DELETE CASCADE`, `parent_session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE`, `clear_generation BIGINT NOT NULL`, `state TEXT NOT NULL CHECK (state IN ('enqueued', 'accepted', 'consumed', 'unknown'))`, `dispatch_started_at_ms BIGINT`, `dispatch_command_id TEXT`, `dispatch_worker_epoch TEXT`, `echo_seq BIGINT`, `reason TEXT`, `last_undelivered_key TEXT`, `notice_text TEXT NOT NULL`, `created_at_ms BIGINT NOT NULL`, `updated_at_ms BIGINT NOT NULL`.
3. **Hard-delete guard & rollback contract**:
   - Add `AND NOT EXISTS (SELECT 1 FROM background_commands AS bg WHERE bg.session_id = sessions.id AND (bg.state IN ('starting', 'running', 'stopping') OR bg.cleanup_state <> 'confirmed'))` to `components/store/src/store/session_lineage/pg.rs:658,711` and `sqlite.rs:635,691`.
   - Rollback to pre-D3 Controller is tolerated (`migrator.set_ignore_missing(true)` in `store.rs:3279`; `sessions.queue` unchanged); during a rollback window pre-D3's purge may `ON DELETE CASCADE` running rows (Target Machine hard TTL remains the backstop, and roll-forward full-manifest `Reconcile` stops/purges leftovers), and per `copy.rs:383-391` pre-D3 cannot run PG->SQLite copy while the additive tables exist. Roll-forward startup adopts already-echoed `bg-command-notice:*` rows from transcript history.

### 5.3 Synchronous Start Confirmation, Single Delivery Path & Complete Online Reconcile (Fixing R8-#2)

Every `CALL_NOTICE_PREFIX` hook site is generalized to handle BOTH `CALL_NOTICE_PREFIX` (`"call-notice:"`) and `BG_COMMAND_NOTICE_PREFIX` (`"bg-command-notice:"`):

| File / Hook Site | Change Required |
|---|---|
| `components/store/src/agent_model.rs:88-96` | Define `pub const BG_COMMAND_NOTICE_PREFIX: &str = "bg-command-notice:";`; include in `is_reserved_call_notice_cmid` and add `is_tracked_notice_cmid`. |
| `components/store/src/prompt_origin.rs:104-110` | Map `BG_COMMAND_NOTICE_PREFIX` -> `PromptOrigin::cowboy("background_command")`. |
| `src/core/hub_queue/submit.rs:41,206,246,418`, `src/core/hub_queue.rs:615`, `src/core/hub_events.rs:451`, `src/core/hub_managed_calls/withdrawals.rs:487,505,522`, `src/core/hub_managed_calls/types.rs:216` | Replace `starts_with(CALL_NOTICE_PREFIX)` with `is_tracked_notice_cmid(...)`. |
| `components/store/src/store/managed_calls/notice_delivery.rs:461,496` | Route `update_pending_with_notice_ops` and `update_pending_requiring_claim_release` by `completion_id` prefix to `background_command_notices` for `bg-command-notice:*`. |
| `components/server-runtime/src/server/managed_calls/notice_delivery.rs` & `background_jobs/dispatch.rs:212,459,474` | Route `before_notice_dispatch`, `after_notice_dispatch_error`, `notice_preflight_gate`, `notice_runtime_before_send`, and `rewake_notice_if_reconnected` to `background_command_notices` for `bg-command-notice:*`. |
| `src/remote_runtime/notice_recovery.rs` & `teardown.rs` | Bind `dispatch_worker_epoch` and settle `UndeliveredPrompt` / teardown releases for `is_tracked_notice_cmid(...)`. |
| `components/server-runtime/src/server/session_context/rollover.rs:481,508` | Include `is_tracked_notice_cmid(...)` in native session rollover recovery. |
| `components/store/src/store/managed_calls/notice_delivery/projection.rs` & `components/store/src/store/session_metadata.rs:269` | Project `user_message_chunk` (`echo_seq`), `TurnEnd` (`consumed`/`unknown`), `Lifecycle` (`worker_stopped`), and Clear (`session_cleared` / `transcript_cleared` + active rows `stopping`) into `background_command_notices` atomically. |

**Synchronous Start Admission Confirmation + Single Completion Path (Fixing R8-#2)**:
1. **`Start` awaits Target spawn confirmation (up to 5 s) on the control lane**:
   - After committing `background_commands(state = 'starting')`, Controller spawns a detached task tracked in `inflight_starts: HashSet<String>` sending `Start` on the control lane, and the `commands.start` handler awaits its `oneshot` result for **up to 5 seconds**:
     - **Target confirms spawned (`StartResponse::Running`)**: detached task transitions `state = 'running'` and returns `{ command_id, status: "running", deadline_ms, notice_armed: true }` to the caller.
     - **Target refuses pre-spawn (`invalid_cwd`, `workspace_mismatch`, `machine_capacity`, `tombstoned`, `containment_verification_failed`, or Machine offline)**: detached task transitions `state = 'failed'`, `cleanup_state = 'confirmed'`, and returns the structured error synchronously to the caller (zero dangling `starting` row, zero false `"running"`!).
     - **5 s timeout / caller disconnect before Target replies**: handler returns `UncertainEffect` / `unknown` (caller resolves via `matrix_receipt(domain: "commands", operation)`). If the detached task (or 30 s online Reconcile) later settles a **post-return refusal** (including `NotFoundTombstoned`), it commits `state = 'failed'`, `cleanup_state = 'confirmed'` AND commits an **`enqueued` failure notice (`bg-command-notice:<id>`)** so the agent is never silently left without a failure notification!
2. **Single durable completion path**: once `running`, Target Machine ALWAYS emits `BackgroundCommandTerminal` on exit. Controller ALWAYS validates `source_machine_id == target_machine_id`, commits terminal + `background_command_notices(state = 'enqueued')` under `order_session_clear(session_id)` + SQL `LOCK_GENERATION` CAS against `session_widget_clears.generation`, and enqueues ONE metadata-only `bg-command-notice:<id>`. Target Machine retains the 1 MiB output spool for post-terminal `commands.read` until `Command::Purge` (sent immediately on orphan sweep or Clear/Close/Delete/Revocation `StopScope`, or by 10 m full-manifest `Reconcile` after the retention window elapses). Explicit post-terminal `commands.read` (via `matrix_execute`) withdraws any still-`enqueued` notice as `consumed(result_read)`; explicit `commands.stop` commits `stopped` without enqueuing a completion notice and withdraws any queued notice as `consumed(stopped_by_caller)`.
3. **Complete online Reconcile**: every **30 s** on every connected Machine sweeps **(a) ALL `running` rows**, **(b) `starting` rows older than 30 s NOT in `inflight_starts`** (settling `NotFoundTombstoned` as `failed` + `enqueued` notice), and **(c) `stopping` rows > 20 s or terminal rows with `cleanup_state <> 'confirmed'`**; every **10 m** (and on every reconnect) runs `include_all_manifests: true` to stop unexpected running units and immediately `Purge` orphan terminal manifests.

### 5.4 Lifecycle Fences & Exact Account Revocation Serialization (Fixing R8-#6, #7)

| Lifecycle Event | Exact Controller & Target Machine Behavior |
|---|---|
| **Clear** (`client_commands/clear.rs` & `session_metadata.rs:269`) | Under `order_session_clear` + `ClearedWorkers::fence`: blocks discarded worker's `matrix_execute`; Clear's SQL transaction advances `session_widget_clears.generation`, transitions `enqueued` notices to `consumed (session_cleared)` and `accepted` notices to `unknown (transcript_cleared)`, and marks active `background_commands` `stopping`; dispatches `StopScope { Session(session_id) }` on the control lane until `cleanup_state = 'confirmed'`. |
| **Close / Permanent Delete** (`execution/sessions.rs::delete` & `session_trash::delete_now`) | Both bound and local sessions (`session_trash.rs:254-257`) check for active/unconfirmed `background_commands`; if any exist, deletion runs asynchronously (`set_closing(true)` -> `StopScope { Session(session_id) }` on control lane -> `supervisor.delete_session` + `hub.delete_session` only after confirmation; retains `Crashed` with retry error if unconfirmed). |
| **Account Revocation & Controls Serialization** (**Fixing R8-#6, #7**) | Serialized across ALL FIVE real code paths: (1) **`commands.start` admission tx**: locks `provider_account_registries` via `UPDATE provider_account_registries SET revision = revision WHERE owner_user_id = $1` (`native_admission.rs:378`, serializing with `BeginRevocation` at `store/provider_accounts.rs:522-569`), verifies `account.enabled && !account.revoking`, AND for governed Antigravity accounts reads `provider_account_controls` with **`FOR SHARE` on PostgreSQL only** (on SQLite the preceding `UPDATE` already holds the database write lock!) verifying not stopped/suspended/blocked — all in the same transaction as `INSERT INTO background_commands`. (2) **Grant revocation gate (`components/server-accounts/src/server/provider_accounts/revocation/pass.rs:126`)**: run `background_commands::revocation::run` dispatching `StopScope { Account(account_id) }` and gate `revoke_local_grants` on `sessions_stopped && bg_stopped`! (3) **Destructive cleanup gate (`components/server-accounts/src/server/provider_accounts/revocation.rs:54`)**: gate `let ready = report.sessions_stopped() && bg_stopped;` so native logout and account sandbox removal wait for `bg_stopped`! (4) **Revocation completion (`components/store/src/store/provider_accounts/revocation/completion.rs:13-64`)**: inside `complete_provider_revocation`'s transaction under the `provider_account_registries` lock, check `NOT EXISTS (SELECT 1 FROM background_commands WHERE provider_account_id = $1 AND (state IN ('starting', 'running', 'stopping') OR cleanup_state <> 'confirmed'))` — returning `Ok(false)` if any active/unconfirmed row exists! (5) **Governed Antigravity `controls` stop loop**: repeats querying active/unconfirmed `background_commands` and dispatching `StopScope { Account(account_id) }` until a fresh query confirms zero active rows remain! |
| **Pause** | Holds `bg-command-notice:*` wakeup while `session.paused` is true. Running units continue in `cowboy-background.slice` up to hard `deadline_ms` and deliver once unpaused. |

---

## 6. Agent API & Antigravity Facade Integration (Fixing R8-#8)

### 6.1 Agent API Surface & `PermissionBehavior` Admission Gate

- **`matrix_status`**: advertises `commands: { enabled: bool }` (true only when Controller supports `commands.*` AND the session's Target Machine has `Machine 57` + `background_commands_ready == true` AND session permission mode admits it).
- **`matrix_execute` actions**:
  - `commands.start` (`operation` required, idempotent on `(session_id, operation)` + `args_hash`): `{ command, cwd?, timeout_seconds? }` (`timeout_seconds` in `1..=14400`, default `600`; awaits Target spawn confirmation `<= 5 s`).
  - `commands.stop` (`operation` required): `{ command_id }`.
  - `commands.read` (direct Rust fast-path like `code.post_edit`, zero Bun spawn overhead): `{ command_id, offset?, max_bytes?, wait_seconds? }` (`wait_seconds` in `0..=30`, `max_bytes` in `1..=65536`; settles terminal & withdraws pending notice as `result_read`).
- **`matrix_receipt`**: `domain: "commands"` resolves `operation` against `background_commands(session_id, operation_id)`.
- **`matrix_read`** (`runner.js` + `agent_api.rs`): `cowboy.commands.list({ state?, limit? })` and `cowboy.commands.read(command_id, { offset?, max_bytes? })` — strictly read-only & side-effect-free.
- **`PermissionBehavior` Gate on `commands.start`** (`components/server-runtime/src/server/session_context/inheritance.rs:269-277`): refused for managed child sessions, `superagent::restricted`, fenced cleared workers, closing/trashed sessions, revoking/disabled accounts, and unsupported Machines; checked against `provider_behavior.permission` + confirmed `current_mode_update`: Antigravity (`default`, or `plan` via `proxy.mjs:2912-2916` exact-payload approval); `AcpConfigFullAccessV1` (`mode == "agent-full-access"`); `AcpSessionModeBypassPermissionsV1` (`mode == "bypassPermissions"`); `AcpSessionModeYoloV1` (`mode == "yolo"`); `XaiSessionV1` (`permission_mode == "always-approve"`); `PortableV1`, unknown/unconfirmed mode, or other providers -> refused `permission_mode_denied`.
- **Budgets**: `MAX_CONCURRENT_PER_SESSION = 4`, `MAX_CONCURRENT_PER_OWNER = 8`, `MAX_STARTS_PER_SESSION_HOUR = 60`, Target Machine global `MAX_CONCURRENT_PER_MACHINE = 8`.

### 6.2 Antigravity Proxy & Facade (`components/provider-runtime/packages/antigravity-acp/`)

- **Capability-gated `RunCommand` `background` advertisement (Fixing R8-#8)**:
  - During `Extensions.open()` / session initialization, `facade.mjs` checks whether the connected `cowboy` MCP advertises `commands` support (via `matrix_status` / discovered tool schema). ONLY when supported does `facade.mjs` include `background: { type: "boolean" }` in `RunCommand`'s tool schema — preventing broken `background` calls during Step 2 (plugin deployed before Controller Step 3 / Machine Step 4)!
- **Plan-mode approval** (`proxy.mjs:2912-2916`): `RunCommand` (both `command` and `command_id`, foreground and background) requires owner approval of the exact frozen canonical payload in Plan mode; `StopCommand` retains auto-approve-once. Rejects non-boolean `background`, rejects combining `background: true` with `command_id`, and rejects `wait_seconds` with `background: true`.
- **Child-subagent facade usage policy**: `facade.mjs` (`runCommand` and `extensions` dispatch `facade.mjs:1312-1349`) and `proxy.mjs` refuse `RunCommand({ background: true })`, `RunCommand({ command_id: "bg-..." })`, and direct `matrix_execute({ action: "commands.*" })` when `this.managed || session.parent !== undefined` (explicitly a cooperative facade usage policy under Option 1 same-UID trust).
- **`shellCwd` & `UncertainEffect`**: passes `cwd: session.shellCwd` when `session.shellCwd !== this.root` and never mutates `session.shellCwd`; transport loss or 5 s `Start` timeout propagates `UncertainEffect` without blind retry.

---

## 7. M2 Architecture: `agy` Orchestrator Support

`agy` is a private bundled dependency inside the Antigravity Provider plugin (`plugins/antigravity/provider.json:289-294` bundles `google-antigravity-cli 1.5.20` inside release `0.2.52`, resolved exclusively from the Provider's own package by `antigravity-acp/launch.mjs:105-128` on the runtime Machine).

1. **Conservative Quota Classification**: `components/store/src/account_controls.rs` (`quota_group`, line 261) and `components/provider-runtime/packages/antigravity-acp/subagents.mjs` map any model ID containing `orchestrator` to **`None`** (account-wide hold).
2. **Turn-Bound 429 Refusal Attribution**: capture the session's confirmed effective model at turn dispatch and carry `model: Option<String>` on `TurnEnd` (`src/remote_runtime/turn_end.rs`, wired from `src/remote_runtime/prompt_tracking.rs`); `reconcile.rs::scope_rate_limit` uses `end.model.as_deref()` (falling back to conservative `None`).
3. **Static Plugin-Manifest `agy` Build Derivation & Zero-Outage Legacy Handling**:
   - Derive `agy` build statically from the pinned Antigravity Provider release manifest bound to `meta.provider_version`.
   - For sessions with unparseable `meta.provider_version` or `< M2_ORCHESTRATOR_SAFE_RELEASE`: Controller refuses explicit Orchestrator selection/switching/default/resume WITHOUT parking existing non-Orchestrator sessions on deploy, and parks legacy-release sessions ONLY during an active scoped rate-limit hold.
4. **Account+Build-Scoped Acceptance Gate**: on `>= M2_ORCHESTRATOR_SAFE_RELEASE` sessions, effective Orchestrator selection, resume, default, and child subagent replay require an explicit `(account_id, agy_build)` acceptance grant recorded after live verification on the target Google account. Without a matching grant, Orchestrator fails closed.

---

## 8. Rollout, Packaging & Host Prerequisites (Fixing R8-#8)

Strict rollout order (every step verified before proceeding):

1. **Step 1 — Host Prerequisite (Columbus NixOS on Workshop)**:
   - Update `columbus/machines/workshop/nixos/services/critical-resources.nix` (and `services/cowboy/default.nix` if declaring the sibling unit) to: (a) lower `cowboy-agents.slice` hard `MemoryMax` from `64G` to `56G` (checking live `memory.current` before activation per `critical-resources.nix`), (b) add true sibling **`cowboy-background.slice`** (`MemoryAccounting=true`, `MemoryHigh=infinity`, `MemoryMax=20G`, `MemorySwapMax=2G`, `TasksMax=4096`, `CPUWeight=50`; hard-limit sum `56G + 20G = 76G <= 76G`), and (c) verify **both** slices in `critical-resources.nix`'s activation check. Studio is runtime-only and needs no background-command slice.
2. **Step 2 — Antigravity Provider Plugin Release (`>= M2_ORCHESTRATOR_SAFE_RELEASE`)**:
   - Bump `cowboy-antigravity-acp` and ship the Antigravity Provider plugin release (`>= M2_ORCHESTRATOR_SAFE_RELEASE`). Because `facade.mjs` advertises `RunCommand`'s `background` parameter ONLY when Controller reports `commands` capability, shipping the plugin first causes zero broken `background` tool calls before Step 3 & Step 4! Migrate/re-pin active Antigravity sessions onto `>= M2_ORCHESTRATOR_SAFE_RELEASE` before enabling any Orchestrator acceptance grant.
3. **Step 3 — Controller Deployment (BEFORE Machine 57)**:
   - Deploy Controller carrying the additive PostgreSQL migration, Machine 57 support, `commands.*` Agent API, revocation serialization, and M2 Controller gates. Mixed-version safety: while Machines remain on `<= 56`, `matrix_status` reports `commands.enabled = false`, `commands.start` returns `machine_upgrade_required`, and foreground `RunCommand` is unaffected.
4. **Step 4 — `cowboy-workers` Pin Promotion & Workshop Writer-Host Machine Deployment (`flake.nix:19, 983-1263`)**:
   - Adding `Machine 57` edits `components/wire/src` (`retained-worker-interface-files`).
   - Build and verify `matrix-machine-release` (`writer = false`, `retainWorkers = false`) solely to validate the build and promote the `cowboy-workers` flake input pin (`flake.nix:19`, separate maintenance & acceptance boundary).
   - **Mechanical `executorDigest` verification gate** (using the exact `git+ssh` URL from `flake.nix:19` against BOTH the prior pin rev and the candidate new pin rev):
     ```bash
     old_digest="$(nix eval --raw "git+ssh://git@github.com/dravengarden/matrix.git?rev=<old_pin_rev>#cowboy-execution-runtime.executorDigest")"
     new_digest="$(nix eval --raw "git+ssh://git@github.com/dravengarden/matrix.git?rev=<new_pin_rev>#cowboy-execution-runtime.executorDigest")"
     test "$old_digest" = "$new_digest"
     ```
     Proceed ONLY when both digests are byte-identical!
   - **Never deploy `matrix-machine-release` (`writer = false`) onto Workshop** (active deletion writer).
   - After pin promotion is accepted, build and deploy Workshop exclusively with **`matrix-machine-writer-host-release`** (`retainWorkers = true`, `writer = true`).

---

## 9. Verification & Acceptance Matrix

| Area | Automated Verification Required |
|---|---|
| **`cowboy-background.slice`, Limits, Core Freeze & Self-Probe** | Linux integration tests proving: (a) background jobs launch in true sibling `cowboy-background.slice/cowboy-bg-<id>.service` (NOT under `cowboy-agents.slice`, NOT under `cowboy-machine.service`) with `MemoryHigh=infinity`, `MemoryMax=20G`, `MemorySwapMax=2G`, `OOMPolicy=kill`, `TasksMax=2048`, `CPUWeight=50`, and are excluded from `cowboy-agents.slice` headroom; (b) `--bg-runner` uses core `task/cgroup.freeze` & `task/cgroup.kill` without writing `subtree_control` on the unit root; (c) self-probe rejects auto-created unlimited slices (`FragmentPath == ""` or infinite limits) and retries with backoff until ready; (d) Machine global cap (`MAX_CONCURRENT_PER_MACHINE`) rejects excess starts; (e) Machine restart re-attaches active units, imports `results/<id>.json` (`schema: 1`), and settles OOM/exited units with `cleanup_confirmed = true`. |
| **Containment, Disk `/tmp`, `/tmp/cowboy-gate-slots` & PID-1 Init** | Linux integration tests proving: (a) PID-1 minimal init supervises PID-2 shell in fresh `user`/`mnt`/`cgroup`/`pid` namespaces with fresh `/proc` (`/proc/<machine_pid>/root` & `environ` inaccessible); (b) disk-backed per-job `/tmp` + `TMPDIR=/tmp` + stripped `XDG_RUNTIME_DIR` hides `/tmp/cw-code-*`, `/tmp/codex-daemon-<uid>`, `/tmp/cowboy-claude-stage-*`, `/tmp/cowboy-sccache.*`, and rw bind-mounted `/tmp/cowboy-gate-slots` shares exact `flock` coordination with foreground `RunCommand`; (c) `/sys/fs/cgroup`, `/run/user/<uid>`, `/run/cowboy` (`provider-usage.sock`), `canonical_state_dir` (with single-leaf `state_dir/worktrees/<session>` passthrough), and configured external Machine sockets are masked; (d) post-mask `chdir`, clean `/proc/<pid>/fd`, `NoNewPrivs: 1`, and host `/proc/<pid>/mountinfo` verification rejects tampered mounts; (e) PID-1 init forwards `SIGTERM` to PID-2 pgid, reaps zombies, reports exact `exit_code`, terminates descendants on shell exit, and TTL expiry kills stubborn subshells cleanly. |
| **SHA-256 `Namespace`, `renameat2` Claims, GC & Online Reconcile** | Integration tests proving: (a) SHA-256 `Namespace` isolates different `(service_id, machine_id)` owners and rejects path-traversal `service_id`; (b) staged temp + `fsync` + `renameat2(RENAME_NOREPLACE)` claims leave zero empty-file crash window and resolve concurrent `Start` vs `Reconcile` atomically; (c) GC evicts `output/<id>.out` under pressure while preserving `manifests/<id>.json` until `Purge`, and prunes old claims after 7 days; (d) 30 s online Reconcile sweeps ALL `running` rows, skips `starting` IDs in `inflight_starts`, and periodic 10 m `include_all_manifests: true` stops unexpected running units & immediately `Purge`s orphan terminal manifests. |
| **Sync Start Ack, Single Delivery Path & Notice Engine** | Tests proving: (a) `commands.start` synchronously returns pre-spawn refusals (`invalid_cwd`, `workspace_mismatch`, capacity, tombstone) within `<= 5 s`, returns `UncertainEffect` on timeout, and converts any post-return refusal into `failed` + `enqueued` notice; (b) running jobs ALWAYS deliver completion via `bg-command-notice:<id>`; (c) NUL/non-UTF-8 bytes persist cleanly (`strip_nul` at `store.rs:400,426`); (d) explicit post-terminal `commands.read` (`matrix_execute`) withdraws pending notice (`result_read`), while `matrix_read` is strictly side-effect-free; (e) `BG_COMMAND_NOTICE_PREFIX` is reserved and routed through `update_pending_with_notice_ops`, `update_pending_requiring_claim_release`, `before_notice_dispatch`, `notice_recovery`, and `projection.rs`. |
| **Lifecycle Fences, Exact Revocation Serialization & Split Lanes** | Tests proving: (a) Clear CAS against `session_widget_clears.generation` under `order_session_clear` (`session_metadata.rs:269`); (b) Close/Trash for BOTH bound AND local sessions awaits Target `StopScope(Session)` confirmation; (c) retention hard-delete (`session_lineage/{pg,sqlite}.rs`) skips sessions with active/unconfirmed `background_commands`; (d) concurrent `commands.start` vs `BeginRevocation`/`completion.rs` (`UPDATE provider_account_registries SET revision=revision`) AND vs `account_controls.rs` (PG `FOR SHARE` / SQLite write lock) has zero TOCTOU; `pass.rs:126` & `revocation.rs:54` wait for `bg_stopped`; `completion.rs` refuses completion while active/unconfirmed rows exist; `controls` stop loop repeats until zero active rows remain; (e) split control/wait lanes prevent 30 s `Read` long-polls from blocking `Start`/`Stop`/`StopScope`/`Reconcile`/`Purge` or `execution_calls`. |
| **PostgreSQL Rollback / Roll-Forward** | `just test-postgres` covering additive migrations (`migrations/` + `migrations/sqlite/`), `copy.rs` table list, `ON DELETE CASCADE` rollback compatibility, and roll-forward transcript-echo adoption. |
| **PermissionBehavior & Antigravity Facade** | Controller + Node tests proving: (a) `commands.start` enforces `PermissionBehavior` + confirmed `current_mode_update`; (b) `facade.mjs` advertises `background` on `RunCommand` ONLY when Controller reports `commands` capability; (c) Antigravity Plan mode requires exact-payload approval for `RunCommand` and auto-approves `StopCommand`; (d) facade usage policy blocks child subagents on `RunCommand({ background: true })` and direct `matrix_execute({ action: "commands.*" })`; (e) `shellCwd` non-mutation & `UncertainEffect` propagation. |
| **M2 Orchestrator** | Rust + Node tests proving `account_controls::quota_group` maps `orchestrator` -> `None`, `TurnEnd.model` scopes 429 across mid-turn model switch, `agy` build is derived statically from pinned plugin manifest (`plugins/antigravity/provider.json`), legacy releases `< M2_ORCHESTRATOR_SAFE_RELEASE` refuse Orchestrator selection without parking existing non-Orchestrator sessions (and park during active scoped holds), and `(account_id, agy_build)` acceptance grant fails closed. |

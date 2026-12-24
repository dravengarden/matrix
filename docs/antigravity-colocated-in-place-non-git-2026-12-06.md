# Antigravity Direct-Native In-Place Non-Git Workspaces (Protocol 70)

Status: planned (2026-12-06). Base Cowboy commit: `50c3be364b126c3e3bcb214aaf28e6de17a6f709`.

## Goal

Enable Antigravity `direct-native` colocated sessions on Linux Machines (`workshop`, `attic`) to run in registered **non-Git** workspaces in place (matching Codex native and Studio `split-execution` behaviour for workspaces such as `home` and Open Design `od-*`), while keeping every **Git** repository strictly worktree-isolated.

## Non-goals

- Do **not** relax Git repository isolation: any directory inside a Git repository (`git rev-parse --show-toplevel` returns a root, or a `.git` entry exists) must continue using an isolated session worktree and must never fall back to in-place execution.
- Do **not** change Studio `split-execution` or `managed-read-only` behaviour.
- Do **not** modify `components/provider-sdk/**`, `components/plugin-sdk/**`, `plugins/**`, `components/registry.json`, or `worker-registry-input.json`.
- Do **not** advance the accepted worker pin, build/activate releases, push commits, or modify Columbus / Open Design NixOS configuration in this implementation task. (Because `components/wire/src/execution_environment/colocated.rs` is read by `cowboy-worker`, the planner will coordinate the worker-pin maintenance boundary and releases after review.)

## Decisions

### D1. Machine protocol gate (`COLOCATED_IN_PLACE_WORKSPACE_PROTOCOL_VERSION = 70`)

- Add `pub const COLOCATED_IN_PLACE_WORKSPACE_PROTOCOL_VERSION: u16 = 70;` in `components/wire/src/machine_protocol.rs` and update `MACHINE_PROTOCOL_VERSION` from `69` to `70`.
- Keep `MachineCommand::PrepareColocatedWorkspace`'s outbound `minimum_protocol()` unchanged (`66`, or `69` when `pending.base_session_id.is_some()`): the Controller does not probe whether a remote directory is Git or non-Git before calling the Machine.
- Mixed-version compatibility (`deny_unknown_fields`): in `components/machine/src/colocated_workspace.rs`, only enable in-place non-Git preparation when `protocol >= COLOCATED_IN_PLACE_WORKSPACE_PROTOCOL_VERSION`. When `protocol < 70`, a non-Git workspace continues returning `Outcome::Refused { code: Refusal::SharedRoot }`, so an upgraded Machine never sends the new `mode` field to a pre-70 Controller.

### D2. Additive `ColocatedWorkspaceMode` on wire and persisted bindings

In `components/wire/src/execution_environment/colocated.rs`:

- Define and export:
  ```rust
  #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
  #[serde(rename_all = "snake_case")]
  pub enum ColocatedWorkspaceMode {
      #[default]
      Worktree,
      InPlaceNonGit,
  }
  ```
  with `pub fn is_worktree(&self) -> bool { matches!(self, Self::Worktree) }`.
- Add the additive field to both `ColocatedBindingV1` (`components/wire/src/execution_environment/colocated.rs`) and `Outcome::Prepared` (`components/wire/src/machine_protocol/colocated.rs`):
  ```rust
  #[serde(default, skip_serializing_if = "ColocatedWorkspaceMode::is_worktree")]
  pub mode: ColocatedWorkspaceMode,
  ```
  Existing stored Postgres/SQLite rows and `Worktree` replies remain byte-for-byte compatible.
- Keep `ColocatedPendingV1::finalize(workspace, worktree_incarnation)` defaulting to `ColocatedWorkspaceMode::Worktree`, and add `ColocatedPendingV1::finalize_with_mode(workspace, worktree_incarnation, mode)`.
- `ColocatedBindingV1::validate()` rules:
  - Common (both modes): `self.pending.validate()?`, `self.schema == EXECUTION_BINDING_SCHEMA`, `self.phase == COLOCATED_PHASE`, `workspace.id == self.pending.workspace_id`, `workspace.source_path == self.pending.source_path`, `normalized_path(&workspace.cwd)`, `valid_id(&self.worktree_incarnation)`.
  - `Worktree`: unchanged (`workspace.is_isolated_for(&self.pending.session_id)` and `!workspace.source_path.strip_prefix(&workspace.cwd).is_some_and(|tail| tail.starts_with('/'))`).
  - `InPlaceNonGit`: `self.pending.base_session_id.is_none()`, `workspace.worktree_id == self.pending.session_id`, and `workspace.cwd == self.pending.source_path`. `workspace.is_isolated_for(...)` naturally remains `false`, keeping write-enabled subagents and swarms disabled for shared in-place directories.

### D3. Machine preparation (`components/store/src/session_workspace/colocated.rs`)

- Add `pub async fn prepare_colocated_with_in_place(pending: &ColocatedPendingV1, roots: &WorktreeRoots, configured: &[MachineWorkspace], allow_in_place: bool) -> Outcome` and keep `prepare_colocated(pending, roots, configured)` delegating with `allow_in_place = false`. Call `prepare_colocated_with_in_place` from `components/machine/src/colocated_workspace.rs` with `allow_in_place = protocol >= COLOCATED_IN_PLACE_WORKSPACE_PROTOCOL_VERSION`.
- In `prepare_attested`:
  - Validate `pending`, `session_id`, configured workspace match (`workspace.id == pending.workspace_id`, canonical path matches `source`, `source` is a canonical real directory), acquire the session lock on `root = roots.for_source(&pending.session_id, &source)`, and check `ensure_no_fork_marker`.
  - Run `git_maybe(&source, ["rev-parse", "--show-toplevel"])`.
  - If `Some(repository)`: execute the existing isolated Git worktree path (`mode: ColocatedWorkspaceMode::Worktree`). Never fall back to `InPlaceNonGit`.
  - If `None`:
    - Verify `source.join(".git").symlink_metadata()` returns `ErrorKind::NotFound` (if any `.git` entry exists, refuse with `Refusal::SharedRoot`).
    - If `!allow_in_place` or `pending.base_session_id.is_some()`: return `Err(Refusal::SharedRoot)`.
    - Refuse with `Refusal::WorktreeConflict` if `roots.existing_session(&pending.session_id).is_some()` (a session worktree directory already exists for this session ID).
    - Refuse with `Refusal::SourceNotCanonical` if `source.symlink_metadata()` is not a real directory (e.g. symlink).
    - Record a private attestation marker at `root.join(".colocated-in-place").join(format!("{}.json", pending.session_id))` (never inside `source`). Create `.colocated-in-place` with `0700` permissions; write atomically via temp file + `sync_all` + `rename` + parent dir `sync_all`.
    - `InPlaceMarker` (`#[serde(deny_unknown_fields)]`):
      `{ schema: 1, session_id, preparation_id, workspace_id, source_path, worktree_incarnation, ino: u64 }`.
      (Use `ino` rather than `dev`, because Linux ZFS allocates anonymous `st_dev` numbers that can change across reboots while `st_ino` persists.)
    - Idempotent retries: if the marker already exists as a regular file (`<= 8192` bytes) and matches `schema == 1`, `session_id`, `preparation_id`, `workspace_id`, `source_path`, valid 32-hex `worktree_incarnation`, and current `source` `ino`, fsync parent dir and return the existing `worktree_incarnation`; otherwise refuse with `Refusal::WorktreeConflict`.
    - Return `Outcome::Prepared { workspace: WorkspaceLocation { id: pending.workspace_id.clone(), worktree_id: pending.session_id.clone(), source_path: pending.source_path.clone(), cwd: pending.source_path.clone() }, worktree_incarnation: marker.worktree_incarnation, mode: ColocatedWorkspaceMode::InPlaceNonGit }`.

### D4. Machine launch verification (`components/store/src/session_workspace/colocated.rs` & `components/machine/src/machine_broker/worker_launch.rs`)

- Extend `verify_colocated_launch` to take `configured: Option<&[MachineWorkspace]>`:
  `pub async fn verify_colocated_launch(binding: &ColocatedBindingV1, roots: &WorktreeRoots, configured: Option<&[MachineWorkspace]>) -> Result<()>`.
- For `ColocatedWorkspaceMode::Worktree`: keep the exact existing Git worktree checks (does not require `configured`).
- For `ColocatedWorkspaceMode::InPlaceNonGit`:
  1. Require `configured = configured.context("configured workspaces unavailable for in-place colocated launch")?` (fail closed when omitted).
  2. Verify `configured` still contains a workspace with `id == pending.workspace_id` whose `Path::new(&workspace.canonical_path).canonicalize()? == source`.
  3. Verify `source.symlink_metadata()` is a directory (not a symlink), `source.canonicalize()? == source`, and `cwd == source`.
  4. Verify `source.join(".git").symlink_metadata()` is `ErrorKind::NotFound` and `git_maybe(&source, ["rev-parse", "--show-toplevel"]).await?.is_none()`.
  5. Scan `roots.all()` for `.colocated-in-place/<session_id>.json`: require exactly one regular file (not a symlink, `<= 8192` bytes; fail if zero or multiple).
  6. Deserialize `InPlaceMarker` and verify `schema == 1`, `session_id`, `preparation_id`, `workspace_id`, `source_path`, `worktree_incarnation == binding.worktree_incarnation`, and `ino == source_metadata.ino()`.

### D5. Dynamic configured workspace snapshot in `MachineBroker`

- In `components/machine/src/machine_broker.rs`:
  - Define `pub type WorkspaceSnapshotFn = Arc<dyn Fn() -> Vec<crate::machine_protocol::MachineWorkspace> + Send + Sync>;`.
  - Add `pub configured_workspaces: Option<WorkspaceSnapshotFn>` to `MachineBrokerArgs`.
- In `components/machine/src/machine_cli.rs`:
  - Construct `workspaces = Arc::new(WorkspaceConfig::new(...))` before `MachineBrokerArgs`.
  - Populate `configured_workspaces: Some(Arc::new({ let workspaces = Arc::clone(&workspaces); move || workspaces.snapshot().workspaces }))` so dynamic `cowboy operator project-register` / `project-unregister` changes are observed live on every launch without restarting the Machine.
- In `components/machine/src/machine_broker/worker_launch.rs`:
  - Pass `let configured = self.args.configured_workspaces.as_ref().map(|snapshot| snapshot());` into `verify_colocated_launch(&binding, &self.args.worktree_root, configured.as_deref()).await?`.

### D6. Permanent session deletion cleanup

- Add `pub fn remove_in_place_marker(roots: &WorktreeRoots, session_id: &str)` in `components/store/src/session_workspace/colocated.rs`: validates `session_id`, checks each root in `roots.all()` for `.colocated-in-place/<session_id>.json`, and removes only that regular file (`symlink_metadata().is_file()`). Never touches `source_path`.
- Call `crate::session_workspace::colocated::remove_in_place_marker(&self.args.worktree_root, session_id)` inside `Broker::clear_deleted_session_state(&self, session_id: &str)` so permanently deleted in-place sessions do not leak marker files.
- Keep `capture_cleanup_workspace` unchanged (it already refuses paths outside `worktree_root/<session_id>`, preserving `source_path`).

### D7. Controller finalization, Store CAS, Hub publication & Fork handling

- `components/server-runtime/src/server/colocated_preparation.rs`: unpack `Outcome::Prepared { workspace, worktree_incarnation, mode }` and pass `mode` into `pending.finalize_with_mode(workspace, worktree_incarnation, mode)`.
- `components/store/src/store/colocated_binding.rs` & `src/core/colocated_publication.rs`: keep existing CAS and Hub publication semantics (verify with tests that `InPlaceNonGit` where `cwd == source_path` transitions cleanly from `Pending` to `Finalized`, stays idempotent on re-inspection/re-publication, and broadcasts cleanly).
- `components/server-runtime/src/server/session_context/fork.rs` (`resolve_duplicate_workspace`): when the source session has a finalized `InPlaceNonGit` colocated binding:
  - If `copy_workspace == Some(true)` → return `Err("Cannot fork a worktree from an in-place non-Git workspace".into())`.
  - Otherwise (`copy_workspace == None`) → return `Ok((None, None))` so conversation-only forks succeed without setting `base_session_id`.

### D8. Worker admission

- `src/worker/execution_launch.rs` and `src/worker/mcp_launch.rs` already delegate validation to `binding.colocated()` and `binding.accepts_launch(...)`, so finalized `InPlaceNonGit` bindings are admitted automatically once `ColocatedBindingV1::validate()` supports `InPlaceNonGit`. Add explicit unit tests for both valid `InPlaceNonGit` and negative cases.

## Tasks

```text
id: t1
goal: Implement protocol-70 in-place non-Git workspace support for Antigravity direct-native colocated sessions across wire, store, machine, server-runtime, and worker crates with full unit and DB test coverage.
owns:
  - components/wire/src/execution_environment.rs
  - components/wire/src/execution_environment/colocated.rs
  - components/wire/src/machine_protocol.rs
  - components/wire/src/machine_protocol/colocated.rs
  - components/store/src/session_workspace/colocated.rs
  - components/store/src/store/colocated_binding/tests.rs
  - components/machine/src/colocated_workspace.rs
  - components/machine/src/machine_cli.rs
  - components/machine/src/machine_broker.rs
  - components/machine/src/machine_broker/**
  - components/server-runtime/src/server/colocated_preparation.rs
  - components/server-runtime/src/server/session_context/fork.rs
  - src/core/colocated_publication.rs
  - src/worker/execution_launch.rs
  - src/worker/mcp_launch.rs
depends_on: []
context:
  - docs/antigravity-colocated-in-place-non-git-2026-12-06.md (D1–D8)
  - components/wire/src/execution_environment/colocated.rs
  - components/wire/src/machine_protocol/colocated.rs
  - components/store/src/session_workspace/colocated.rs
  - components/machine/src/colocated_workspace.rs
  - components/machine/src/machine_broker/worker_launch.rs
  - components/server-runtime/src/server/colocated_preparation.rs
  - components/server-runtime/src/server/session_context/fork.rs
decided:
  - Follow D1–D8 verbatim.
  - Keep all Git repository worktree checks unchanged.
  - Do not touch worker-registry-input.json, components/registry.json, plugins/**, components/provider-sdk/**, or components/plugin-sdk/**.
  - Do not push, release, or deploy.
verify:
  - nix develop -c just test-rust-filter colocated
  - nix develop -c just check-compact   # must exit 0 (exit 75 = wait and retry)
  - nix develop -c just docs-index-check
stop_only_if:
  - A crate outside `owns` must be modified to satisfy the contract or compile cleanly.
  - A tracked component manifest (`components/registry.json`, `plugins/**`, `provider-sdk`, `plugin-sdk`) would need modification.
  - `just check-compact` fails due to an unrelated pre-existing defect outside owned files.
executor: codex/sol-6-2-max — multi-crate Rust protocol/store/broker/worker change touching ~40 MachineBrokerArgs test sites and Postgres+SQLite CAS tests.
```

## Post-Task Planner Steps (Not Delegated)

1. Verify `t1` commit and test evidence (`git show --stat`, exit `0` gate confirmation).
2. Run a cross-vendor code review (Antigravity or Claude Opus; never Sol reviewing Sol) on `t1`.
3. Integrate into Cowboy `main`, then request owner approval before advancing the accepted worker pin (`docs/machine-worker-pin-advance-runbook.md`), building/activating Controller + Machine + Worker releases on Workshop and Attic, and updating Open Design's Antigravity profile in Columbus (`machines/workshop/nixos/services/open-design/`).

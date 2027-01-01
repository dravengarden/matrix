---
description: Read before changing Machine workspace discovery, project placement, session worktree preparation or artifact browsing.
---

# Workspace placement, preparation and artifacts

### req-cw7b01: Project choices retain Machine identity

Picker values encode the Machine ID and project ID, not labels or filesystem paths. Non-hosting Machines are excluded; offline locations remain labelled offline. Default workspace resolution preserves explicit device/folder choice and
current automatic eligible inventory ordering. Hidden projects remain in
the full data set; default visibility and live picker rows follow the
project hiding contract.

Source: `web/src/projectPlacement.ts`, `web/src/newSessionWorkspace.ts`.

- Verified-by: `test:web/src/projectPlacement.test.ts::projects use Machine and stable project IDs, independent of slash labels and paths`
- Verified-by: `test:web/src/newSessionWorkspace.test.ts::new sessions respect Machine workspace ordering`
- Verified-by: `test:web/src/newSessionWorkspace.test.ts::new session workspace falls back to the first available choice`

### req-cw7b02: Runtime placement applies both ends of the policy

Runtime restrictions preserve Provider variants independently; remote-only policy checks both runtime and target. Preferred runtimes preserve declared order and deduplicate.
Automatic choices and explicit placement both enforce the vendor pins in
req-pa7k01 and the split execution requirement in req-pa7k03.

Source: `src/project_placement.rs`.

- Verified-by: `test:components/server-runtime/src/server/session_placement_tests.rs::matrix_pi_anthropic_runs_only_on_the_pinned_machine`
- Verified-by: `test:src/project_placement.rs::runtime_preferences_preserve_provider_order_and_deduplicate`
- Verified-by: `test:src/project_placement.rs::runtime_restrictions_fail_closed_for_new_machines_and_keep_variants_independent`
- Verified-by: `test:src/project_placement.rs::remote_only_policy_is_durable_and_enforces_both_ends`

### req-cw7b03: Git worktrees isolate sessions, not non-Git directories

Web Git preparation creates or reuses a session-owned worktree. For a fresh non-fork branch, fetch the remote default branch without modifying the dirty source. Configured remote failures must never fall back to local HEAD; local-only repositories use committed state. Ordinary non-Git preparation returns a shared directory (see req-cw7b09 for attested colocated mode); corrupt Git workspaces fail closed.

Source: `components/store/src/session_workspace.rs`, `components/store/src/session_workspace/colocated.rs`, `components/store/src/session_workspace/git_transport.rs`.

- Verified-by: `test:components/store/src/session_workspace.rs::prepares_fresh_remote_worktree_without_touching_dirty_source`
- Verified-by: `test:components/store/src/session_workspace.rs::isolates_local_commits_and_preserves_dirty_source_and_session_edits`
- Verified-by: `test:components/store/src/session_workspace.rs::leaves_non_git_workspace_shared`
- Verified-by: `test:components/store/src/session_workspace.rs::corrupted_git_workspace_fails_closed`

### req-cw7b04: Interrupted preparation must not launch from source

A Web session awaiting preparation is not runnable on its stable source checkout. In-flight preparation is deduplicated by session; failed preparation retains queued prompts for explicit retry; interrupted Starting sessions can resume when their Machine returns.

Source: `components/server-runtime/src/server/workspace_preparation.rs`.

- Verified-by: `test:components/server-runtime/src/server/workspace_preparation.rs::failed_or_interrupted_preparation_still_awaits_its_workspace`

### req-cw7b05: Legacy workspace mapping is conservative

Existing usable workspaces remain unchanged except recognized project containers, which resolve to their current checkout. Recognized deleted migration paths can resolve to registered project checkouts; unrecognized deleted paths fail with an actionable error.

Source: `src/workspace.rs`.

- Verified-by: `test:src/workspace.rs::existing_workspace_is_unchanged`
- Verified-by: `test:src/workspace.rs::existing_project_container_maps_to_current_checkout`
- Verified-by: `test:src/workspace.rs::deleted_migration_workspace_maps_to_current_checkout`
- Verified-by: `test:src/workspace.rs::unknown_deleted_workspace_fails_with_actionable_error`

### req-cw7b06: Workspace read scopes follow original observations

Only continuous exact workspace slots preserve observation identity. Scope belongs to its original Service registry, Machine and connection; dispatch rechecks the original scope on reply. Replaced roots end the old observation.

Source: `src/machine_control/workspace.rs`.

- Verified-by: `test:src/machine_control/workspace/tests.rs::workspace_observations_preserve_only_continuous_exact_slots`
- Verified-by: `test:src/machine_control/workspace/tests.rs::workspace_observations_are_service_registry_machine_and_connection_owned`
- Verified-by: `test:src/machine_control/workspace/tests.rs::workspace_dispatch_uses_original_root_and_rechecks_a_parked_reply`

### req-cw7b07: Artifact navigation remains session-local

Artifact routes require the original product and real session. Relative paths are normalized; traversal and paths outside the physical workspace are refused. Directory truncation retains the exact local count.

Source: `components/server-runtime/src/server/artifact_browser.rs`, `components/server-runtime/src/server/artifact_browser/local.rs`.

- Verified-by: `test:components/server-runtime/src/server/artifact_browser/tests.rs::artifact_routes_require_the_original_product_and_a_real_session`
- Verified-by: `test:components/server-runtime/src/server/artifact_browser/tests.rs::portable_relative_paths_are_normalized_and_traversal_is_rejected`
- Verified-by: `test:components/server-runtime/src/server/artifact_browser/tests.rs::local_paths_never_leave_the_physical_workspace`
- Verified-by: `test:components/server-runtime/src/server/artifact_browser/tests.rs::directory_limit_preserves_exact_local_count`

### req-cw7b08: Artifact previews preserve type, bounds and revision

Local preview caps cannot be lifted by callers. Remote text pages must join one bounded revision; images and binary markers respect the HTTP cap. Missing or unavailable files remain errors and remote tree metadata is not invented.

Source: `components/server-runtime/src/server/artifact_browser/local.rs`, `components/server-runtime/src/server/artifact_browser/remote.rs`.

- Verified-by: `test:components/server-runtime/src/server/artifact_browser/tests.rs::local_preview_cap_cannot_be_lifted_by_the_caller`
- Verified-by: `test:components/server-runtime/src/server/artifact_browser/tests/remote.rs::protocol70_file_pages_join_one_bounded_revision`
- Verified-by: `test:components/server-runtime/src/server/artifact_browser/tests/remote.rs::protocol70_images_and_binary_markers_respect_http_cap`
- Verified-by: `test:components/server-runtime/src/server/artifact_browser/tests/remote.rs::protocol70_errors_do_not_turn_unavailable_or_deleted_files_into_binary`
- Verified-by: `test:components/server-runtime/src/server/artifact_browser/tests/remote.rs::protocol70_tree_does_not_invent_metadata_or_follow_projections`

### req-cw7b09: Attested colocated in-place mode is explicit

The ordinary preparation API can return a shared non-Git directory.
Attested colocated preparation instead requires explicit in-place admission,
the registered canonical non-Git source and no fork base. It must never
fall back to shared-root mode after a Git probe or worktree failure.
Replay and launch revalidate the source identity; a changed source is not
the same workspace.

Source: `components/store/src/session_workspace/colocated.rs`.

- Verified-by: `test:components/store/src/session_workspace/colocated.rs::colocated_in_place_preparation_requires_registered_real_source_and_no_fork`
- Verified-by: `test:components/store/src/session_workspace/colocated.rs::colocated_in_place_never_falls_back_from_a_git_probe_or_git_worktree_failure`
- Verified-by: `test:components/store/src/session_workspace/colocated.rs::colocated_in_place_launch_revalidates_the_live_registry_and_source_inode`

### req-cw7b10: Remote review pages retain repository and revision identity

Workspace extension reads run on the original Machine and return typed
projections, not raw API JSON. A pull review's page sequence binds the
repository, PR, base/head revision and total file count. Force-push or
retarget requires a new snapshot; incomplete and binary patches cannot
be advertised as complete.

Source: `components/server-code/src/server/workspace_extensions.rs`,
`src/workspace_extensions/runtime/review.rs`, `web/src/review/remoteReviewModel.ts`.

- Verified-by: `test:src/workspace_extensions/runtime/review.rs::cli_pages_reject_force_push_and_never_cross_repository_identity`
- Verified-by: `test:src/workspace_extensions/runtime/review.rs::snapshot_identity_includes_repository_base_head_and_retarget`
- Verified-by: `test:src/workspace_extensions/runtime/review.rs::incomplete_and_binary_patches_are_never_claimed_complete`
- Verified-by: `test:web/src/review/remoteReviewModel.test.ts::pages cannot cross PR, repository, base/head revision or file-count boundaries`

### req-6dgp04: Project hiding is only a presentation filter

Service-owned live `projects.picker_hidden` (default empty) accepts at
most 64 exact project IDs or ID prefixes with one trailing '*'; case
sensitive, never label/path, lone or embedded star/blank invalid.
MachineSummary optionally projects matching workspace IDs; missing field
means visible for older clients. On change republish inventory, retry on
failure. Never remove projects from authority or admission/Code/MCP/
preparation, session list, folder defaults or management; management labels
hidden entries.

Desktop/mobile pickers omit hidden rows by default, show current hidden
selection, include in search with Hidden label and offer local-only
Show N hidden projects toggle. Visible descendants of a hidden parent
remain reachable; Review worktrees stay accessible. Automatic new-session
fallback skips hidden projects and leaves none selected if no visible
choice; explicit device/folder/hint may select hidden. An open form
freezes first-seen visibility per id for default resolution, while
picker rows follow live visibility. Reopening uses new defaults.
Mobile Code contexts keep hidden projects with sessions (even preparing)
or explicit current selection.

Source: `components/config/src/schema.rs`,
`components/server-runtime/src/server/machine_connection/picker_hidden.rs`,
`web/src/useProjectPlacement.ts`, `web/src/newSessionProject.ts`.

- Verified-by: `test:components/config/src/tests.rs::picker_hidden_project_patterns_accept_only_exact_ids_or_trailing_star_prefixes`
- Verified-by: `test:components/server-runtime/src/server/machine_connection/picker_hidden/tests.rs::picker_hidden_summary_is_republished_after_service_reload`
- Verified-by: `test:components/server-runtime/src/server/machine_connection/picker_hidden/tests.rs::picker_hidden_summary_retries_after_a_failed_inventory_read`
- Verified-by: `test:web/src/newSessionProject.test.ts::automatic defaults skip hidden projects while explicit defaults retain them`
- Verified-by: `test:web/src/directoryUx.test.ts::hidden rows remain searchable and selected, and visible descendants stay reachable`
- Verified-by: `test:web/src/review/reviewContextModel.test.ts::a preparing session keeps its hidden project on the files Machine without opening a worktree`

### req-kftch1: Fresh project preparation retries only transient Git transport

Remote branch discovery/fetch uses the original configured identity and a
bounded retry window (2, 5, 10, 20 second backoff within the 60-second
budget). Retry transient connection/TLS/DNS/HTTP transport failure;
missing ref/repository, authentication or permission refusal are
definitive, never retried as transport noise. Failure still cannot use
local HEAD when a remote was configured (req-cw7b03). No stable checkout
mutation or re-targeting to recover.

Source: `components/store/src/session_workspace/git_transport.rs`.

- Verified-by: `test:components/store/src/session_workspace/git_transport.rs::only_transport_failures_are_retried`
- Verified-by: `test:components/store/src/session_workspace/git_transport.rs::remote_retries_fit_the_preparation_deadline`

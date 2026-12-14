---
description: Review session-scoped spec inspection, immutable snapshots, annotation identity and approval when changing the document reader.
---

# Spec review

Canonical English in Git governs approval; the reader presents evidence and
stages feedback, not a second spec lifecycle.

### req-7h3m2k: Session-scoped inspection

The Controller inspects the selected Session's workspace through its existing
Code read authority, including when that workspace is remote.

- List, file and blob reads are session-scoped; remote bytes and Git history
  come from Machine Code operations, not Controller-local filesystem paths.
- The pinned Vasco evaluator derives state and package digest from a finite
  bundle of text, without running repository code. Cache identity includes
  session, HEAD and bundle contents.
- Missing specs or evaluator produce a diagnostic and no approval digest;
  readable source remains available for review.
- The separate pin mutation changes session metadata, not repository files.

- Verified-by: `test:components/server-runtime/src/server/spec_review/tests/remote.rs::protocol70_file_snapshot_and_blob_never_use_controller_paths`
- Verified-by: `test:components/server-runtime/src/server/spec_review/tests.rs::evaluated_bundles_cache_by_session_bytes_and_head_with_isolated_process`
- Verified-by: `test:components/server-runtime/src/server/spec_review/tests.rs::unavailable_specs_and_evaluator_are_diagnostic_not_route_failures`
- Verified-by: `test:web/src/desktop/docReview/apiContracts.test.ts::spec inspection clients use the Controller contract and pin only session metadata`

### req-7h3m2m: Vasco discovery compatibility

Workspace discovery and Controller spec review run the host's `vasco` from
`PATH` and require the exact `spec` feature in `vasco version --format=json`.
Workspace
discovery diagnoses invalid configuration or malformed index output per
workspace. Warnings do not hide active specs.

- Verified-by: `test:components/server-code/src/server/code_context.rs::spec_feature_projects_active_specs`
- Verified-by: `test:components/server-code/src/server/code_context.rs::harness_fallback_requires_the_advertised_spec_feature`
- Verified-by: `test:components/server-code/src/server/code_context.rs::spec_config_failure_and_malformed_index_are_diagnosed_per_workspace`
- Verified-by: `test:components/server-code/src/server/code_context.rs::spec_index_warnings_do_not_hide_active_specs`
- Verified-by: `test:components/server-code/src/server/code_context.rs::incompatible_features_are_diagnosed_across_workspaces`
- Verified-by: `test:components/server-runtime/src/server/spec_review/vasco.rs::version_requires_the_spec_feature`

### req-7h3m2n: Selection and immutable closure

Selection precedence is a human session pin, then the latest active
agent-presented Vasco spec, then a touched change. The switcher groups
pinned, modified, active, Living Specs and artifact paths without duplication.

- A human pin survives disappearance from the worktree; clearing it restores
  automatic selection.
- Only an actual reachable closing commit with the matching trailer and
  removed package qualifies for the archive. Read the exact Markdown and
  metadata from that commit's first parent, not current disk.
- A still-present invalid package is not replaced with an older archive.

- Verified-by: `test:components/server-runtime/src/server/spec_review/tests.rs::worktree_and_branch_changes_promote_active_spec_and_pin_overrides`
- Verified-by: `test:components/server-runtime/src/server/spec_review/tests.rs::pinned_closed_snapshot_is_the_exact_first_parent_not_current_worktree`
- Verified-by: `test:components/server-runtime/src/server/spec_review/tests.rs::pin_does_not_claim_other_branch_or_prose_mentioned_closure`
- Verified-by: `test:web/src/desktop/artifacts/specArtifactModel.test.ts::switcher sorts pinned, modified, active, living and artifact paths without duplicates`
- Verified-by: `test:web/src/desktop/artifacts/specArtifactModel.test.ts::a closed pinned change retains the known path and an immutable C^1 snapshot`

### req-7h3m2p: Approval binds the reviewed resource

Approval of a verified reviewable resource (including a Vasco change package)
must use the Controller's canonical digest and server-generated
`ApprovalAction` for the exact reviewed URI/path and resource identity, never
an annotation hash, client-synthesized CLI command, or agent-supplied digest in
the human review UI.

- Content or governance metadata changes invalidate the reviewed digest;
  amended resources retain their approved baseline as the comparison diff.
- Truncated previews have no approvable digest. Stale, unavailable, archived
  (`closed_in_git`), removed, deleted-draft, and detached views block approval,
  even if the old bytes remain readable. Reconnection alone does not make a
  non-live view approvable.
- Chinese-only approval requires every translatable unit verified; English
  and bilingual review do not require translation completion.
- The staged or queued prompt uses the Controller-provided directive (wrapped
  in a relay directive for delegated sources); Chinese-only prompts identify
  the verified translated view. In M1, Planner-to-Executor relay integrity
  relies on target drivers whose CLI recomputes and verifies the digest on disk
  (such as `vasco spec approve --digest`), while non-verifying resources remain
  advisory until M3's Controller-issued `approval_grant` lands.

- Verified-by: `test:components/server-runtime/src/server/spec_review/tests.rs::canonical_file_digest_binds_reviewed_bytes_and_metadata_and_approved_blob`
- Verified-by: `test:components/server-runtime/src/server/spec_review/tests.rs::truncated_file_and_blob_are_never_approvable`
- Verified-by: `test:web/src/desktop/docReview/reviewSnapshot.test.ts::approval uses the pinned server digest, never the content/annotation hash`
- Verified-by: `test:web/src/desktop/docReview/reviewSnapshot.test.ts::new disk metadata digest, truncated, closed, unavailable and ZH-unverified all fail closed`
- Verified-by: `test:web/src/desktop/docReview/reviewSnapshot.test.ts::all five non-live states lock approval even while live reviewed bytes are retained`

### req-7h3m2q: Feedback and approval have distinct targets

Review notes may be staged in another writable session; approval is bound to
the authoritative writable `approval_target_session_id` — the originating
session for standalone sessions, or the resolved Planner (persisted planner,
owner-verified `continued_from` Replace successor, or `peer_watches.input_parent`)
for delegated and managed child sessions — independent of the visible Prompt
pin, leaving general `writableSession` unchanged, and never falling back to
writing directly into a delegated child across Desktop, pinned-doc quick
approval, or Mobile sheets.

- Ordinary approval stages the prompt; quick approval requires confirmation of
  the exact target session, source session/provenance, URI/path, snapshot, and
  canonical prompt before queue submission.
- Quick approval consumes its intent once, rechecks live eligibility and
  delegation validity, reloads and verifies the source document on
  `doc.session_id`, queues on `approval_target_session_id`, and never writes
  the composer draft.
- Pinned message approval identifies document, message, title, and revision;
  an incomplete identity is not approvable.

- Verified-by: `test:web/src/desktop/docReview/reviewTarget.test.ts::standalone approvals need the exact writable originating session`
- Verified-by: `test:web/src/desktop/docReview/reviewTarget.test.ts::delegated child routes approval to Planner, resolves Replace successor, fails closed, and keeps writableSession intact`
- Verified-by: `test:web/src/desktop/docReview/reviewSnapshot.test.ts::quick approval confirms only the original session, reviewed bytes and canonical prompt`
- Verified-by: `test:web/src/desktop/docReview/reviewSnapshot.test.ts::non-Vasco pinned messages bind the approval to doc, message, title and revision label`
- Verified-by: `test:web/src/desktop/docReview/reviewSnapshot.test.ts::relay approval intent binds both target Planner and source session/HEAD`

### req-7h3m2r: Annotations survive revision and pin changes

Unsent annotations belong to the document, not its revision: immutable pin ID
when pinned, otherwise session and path.

- Match exact block hash and source-order occurrence first; then match
  section and quote approximately. Unmatched notes remain visible as
  orphaned with the original English quote.
- On pin migration, preserve existing destination edits and retire source
  notes only after successful storage. Repeating migration must not resurrect
  retired notes.
- Compiled feedback excludes resolved notes, retains canonical English
  quotes and identifies the originating pinned doc/session. Translated-view
  feedback tells the agent to edit the English source and includes only a
  bounded translated excerpt.

- Verified-by: `test:web/src/desktop/docReview/annotations.test.ts::v2 key follows session and document, not a revision`
- Verified-by: `test:web/src/desktop/docReview/annotations.test.ts::exact occurrences, fuzzy changes and orphans retain their original English quote`
- Verified-by: `test:web/src/desktop/docReview/annotations.test.ts::doc keys are immutable across retargeting and detachment and never collide with v2 paths`
- Verified-by: `test:web/src/desktop/docReview/annotations.test.ts::pin migration moves legacy notes, preserves destination edits and is idempotent`
- Verified-by: `test:web/src/desktop/docReview/annotations.test.ts::a failed pin migration never retires the original annotations`
- Verified-by: `test:web/src/desktop/docReview/annotations.test.ts::quotes multiline canonical passages and excludes resolved notes`
- Verified-by: `test:web/src/desktop/docReview/annotations.test.ts::Chinese comments include a bounded translated view but canonical quotes remain English`
- Verified-by: `test:web/src/desktop/docReview/annotations.test.ts::pinned notes carry their document and originating session even when staged elsewhere`

### req-7h3m2s: Review command ownership

Reader commands are registered in the Desktop command registry and scoped to
the reader region; they must yield to IME and must not be invocable through
the palette when disabled. Navigation, notes and approval are distinct actions.

Desktop transcript Review links, presented cards (including explicit reading
mode), pinned-document widget references, message-pin completion and the
top-bar Doc/Spec pill open the review in the owning session's current view: a
tab of the focused work pane (or the pane already showing it), keeping the
layout, the pane's Main conversation tab and the session's Prompt. An
archived or unavailable owner falls back to the standalone pinned-doc route,
which a sidebar Doc row also selects. Explicit Open session beside retains the
side-by-side reader with its current reading mode. All views use the same doc
ID, canonical snapshot and annotations; opening a link is not sidebar
promotion. Plugin Review chips (both external URI and workspace-path recognizers such as a
Vasco change spec directory or file) resolve through the Controller's generic
resource-pin flow to open or reuse the canonical document review in place
without splitting, falling back to an existing direct delegated child pin when
absent from the current worktree; ordinary workspace file refs likewise open
their Markdown reader or Code Review as a tab of the session's focused pane
without splitting the stage.
Mobile's review sheet retains its existing route.

- Verified-by: `test:web/src/desktop/docReview/docReviewCommands.test.ts::the actual doc commands register without conflicts against workspace paths and review regions`
- Verified-by: `test:web/src/desktop/docReview/docReviewCommands.test.ts::every registered command yields to IME, and disabled actions cannot be invoked by the palette`
- Verified-by: `test:web/src/pinnedDocs/pinnedDocs.test.ts::transcript pinned and file refs open in their session's current view without splitting`
- Verified-by: `test:web/src/pinnedDocs/pinnedDocs.test.ts::an in-session review opens as a tab of the focused pane without splitting the view`
- Verified-by: `manual:Run the pinned-docs suite of web/src/desktop/docReview/specReviewBrowserConformance.isolated.ts to verify chip/card/widget and message-pin routes, reading-mode requests, annotations, and the Mobile sheet.`

### req-rr1c03: Single-owner pins with delegated read-only projection

Pinned reviewable documents remain owned solely by the physical source session
that owns the workspace or context. Direct delegated children are projected
read-only into the Planner's review switcher (`Delegated` group) and Attention
surface without duplicating `doc_id`, splitting annotations, polling remote
worktrees on notice paths, or polluting the Planner's own `active_spec_id`.
Cross-session projection is authorized exclusively by persisted direct
delegation membership (plus owner-verified successor resolution) for the same
owner and never enables lateral reads across unrelated sessions.

- Verified-by: `test:components/server-runtime/src/server/pinned_docs/tests.rs::delegated_reviews_authorize_direct_planner_only_and_preserve_active_spec`
- Verified-by: `test:web/src/pinnedDocs/pinnedDocs.test.ts::delegated reviews project into palette Delegated group and transcript scanner recognizes advertised patterns`

### req-rr1c04: Delegation approval routing and relay binding

Controller computes authoritative `approval_target_session_id` from persisted
delegation metadata (with owner-verified `continued_from` Replace successor and
`peer_watches.input_parent` fallback, never from display-only
`sidebar_parent_id`), while leaving general session `writableSession`
unchanged. Every approval entrypoint (`DesktopDocReview`, pinned-doc
`usePinnedReviewActions` / `queuePinnedApproval`, and Mobile review sheets)
routes delegated and managed child approvals strictly through one shared
`resolveApprovalTarget` helper to the writable Planner; if no writable Planner
exists, approval fails closed (`Planner unavailable`) and never writes directly
into the child session. Cross-session approval wraps the server-provided
`ApprovalAction` in an explicit relay directive binding source session, task
ID, provenance, canonical URI, `doc_id`, and `canonical_digest`, confirmed in
`ConfirmApproveSheet` with both endpoints shown and revalidated at confirm time.

- Verified-by: `test:components/server-runtime/src/server/pinned_docs/tests.rs::delegation_approval_target_routes_to_planner_replace_successor_and_fails_closed`
- Verified-by: `test:web/src/desktop/docReview/reviewTarget.test.ts::delegated child routes approval to Planner, resolves Replace successor, fails closed, and keeps writableSession intact`
- Verified-by: `test:web/src/desktop/docReview/reviewSnapshot.test.ts::relay approval intent binds both target Planner and source session/HEAD`

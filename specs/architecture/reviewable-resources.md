---
description: Read before changing Core reviewable-resource contracts, declarative recognizers, ReviewProjection, universal docs.present resource admission or Plugin review drivers.
---

# Reviewable resources

Matrix Core owns generic review, reference recognition, verification
projection, and delegation approval routing; Core and Web shells never
dispatch on a Plugin ID or synthesize third-party tool commands. Plugins
supply domain-specific recognizers, verification drivers, directive templates,
and optional session tools through signed contracts.

### req-rr1c01: Core review shell is plugin-agnostic

Matrix Core owns the generic reviewable-resource contract (`ResourceRef`,
declarative recognizers, additive `review_projection` with `lifecycle`,
`verification`, and `approval_action`, closed Core renderers, and legacy wire
compatibility). Neither Core nor Web shells dispatch on a Plugin ID or
synthesize tool-specific path regexes or CLI approval commands. On Machines
supporting `PluginKind::ReviewExtension` (`max_release_schema >= 8`),
uninstalled or inactive Plugins contribute zero recognizers, evaluation calls,
UI affordances, or agent guidance; pre-upgrade Machines (`< 8`) retain a
bounded rolling-upgrade compatibility bridge until upgraded.

- Legacy wire `state` and `source_kind` fields remain compatible while
  `plugin_resource` and additive `review_projection` carry generalized
  resource metadata; upgraded Web validators degrade unknown future values to
  read-only display rather than failing the list or detail view.

Source: `components/server-runtime/src/server/pinned_docs/resources.rs`,
`components/server-runtime/src/agent_api.rs`, `src/agent_mcp.rs`,
`web/src/api/pinnedDocsApi.ts`, `web/src/desktop/docReview/reviewSnapshot.ts`.

- Verified-by: `test:web/src/api/pinnedDocsApi.test.ts::unknown future source_kind and state degrade safely to read-only`
- Verified-by: `test:web/src/desktop/docReview/reviewSnapshot.test.ts::approval uses the pinned server digest, never the content/annotation hash`
- Verified-by: `test:components/server-runtime/src/server/pinned_docs/tests.rs::gated_vasco_driver_emits_zero_recognizers_when_unavailable`
- Verified-by: `test:components/server-runtime/src/server/pinned_docs/tests/review_plugins.rs::review_recognizers_signed_vasco_driver_templates_guidance_and_retirement`

### req-rr1c02: Declarative recognizers with authoritative verification

Active Plugins (`WorkspaceExtension` schema 3 and `ReviewExtension` schema 1)
declare bounded, data-only URI or workspace-path matchers in signed packages
(no executable code or arbitrary regex; bounded recognizer and segment counts,
one variable per segment, closed variable character classes including
`repo_segment` and `host_label`, and bounded message scan budget). Specific
active Plugin matchers take precedence over Core's generic `workspace_file`
fallback; overlapping matchers between distinct Plugins fail closed to explicit
disambiguation. Web renders clickable session-scoped review affordances from
advertised matchers, while Controller and Machine perform all authorization,
reads, and canonical digest/state derivation. When a transcript message quotes
a verification digest alongside a recognized reference, approval is blocked
unless the Controller-derived `canonical_digest` matches it verbatim.

Source: `components/plugin-sdk/src/review_extension.rs`,
`components/server-runtime/src/server/pinned_docs/resources.rs`,
`web/src/desktop/docReview/reviewRecognizers.ts`,
`web/src/pinnedDocs/TranscriptReviewChips.tsx`.

- Verified-by: `test:components/server-runtime/src/server/pinned_docs/tests.rs::declarative_recognizers_enforce_bounds_precedence_and_plugin_conflict`
- Verified-by: `test:components/server-runtime/src/server/pinned_docs/tests/review_plugins.rs::review_recognizers_conflicting_verified_plugins_refuse_resource`
- Verified-by: `test:components/server-runtime/src/server/pinned_docs/tests/review_plugins.rs::review_recognizers_legacy_union_scopes_to_online_machine_and_exact_release`
- Verified-by: `test:web/src/desktop/docReview/reviewSnapshot.test.ts::quoted transcript digest mismatch blocks approval and shows warning`
- Verified-by: `test:web/src/pinnedDocs/pinnedDocs.test.ts::delegated reviews project into palette Delegated group and transcript scanner recognizes advertised patterns`

### req-rr1c05: Universal resource presentation and DB-only pending notices

`docs.present` admits `{ kind: "resource", uri }` references alongside Core
document kinds (resolving both active `ReviewExtension` workspace resources and
active `WorkspaceExtension` external URL resources such as GitHub PRs/Issues)
while preserving legacy `vasco_spec` wire compatibility, and persists
`request_feedback` on `session_pinned_docs` atomically.
`EXECUTOR_CONTRACT_V4` and `EXECUTOR_CONTRACT_V4_GOAL` instruct Executors in
tool-agnostic terms: when the brief or repository policy requires human
approval of a reviewable deliverable, present it via `docs.present` before
stopping with `needs_context` naming the `doc_id`, and execute explicit
planner-relayed approvals citing `doc_id` and digest. `peer_notices` appends a
DB-only `pending_reviews` line for active agent-presented child pins with
`request_feedback = TRUE` without performing Machine worktree I/O or evaluator
calls.

Source: `components/server-runtime/src/server/pinned_docs/source.rs`,
`components/server-runtime/src/server/peer_notices/pending.rs`,
`components/server-agent-api/src/server/agent_api/control/delegate.rs`.

- Verified-by: `test:components/server-runtime/src/server/pinned_docs/tests.rs::delegated_reviews_authorize_direct_planner_only_and_preserve_active_spec`

### req-rr1c06: Signed data-only ReviewExtension and WorkspaceExtension review contracts

Matrix Plugins declare review capabilities exclusively through signed,
executable-free contracts validated by `cowboy-plugin-sdk` (`>= 1.26.0`):

- `PluginKind::ReviewExtension` (`release_schema: 8`, payload schema 1) binds a
  closed driver protocol (`vasco_spec_v1`), bounded declarative recognizers,
  optional approval templates restricted to an allowlist of validated
  placeholders (`{{change_id}}`, `{{digest}}`, `{{doc_id}}`,
  `{{source_session_id}}`, `{{title}}`), and optional bounded agent guidance
  (`<= 4096` bytes) delivered dynamically via Controller-owned channels.
  `plugins/vasco` ships as an installable first-party `ReviewExtension` package.
- `WorkspaceExtensionContract` schema 3 (`release_schema: 8`) adds optional
  `review_recognizers` binding `https` URI matchers to declared repository
  views. `plugins/github` (`0.3.0`) declares GitHub Pull Request and Issue URL
  recognizers without shipping executable code.

Source: `components/plugin-sdk/src/review_extension.rs`,
`components/plugin-sdk/src/workspace_extension.rs`,
`plugins/vasco/contract.json`, `plugins/github/contract.json`.

- Verified-by: `check:plugin-check`
- Verified-by: `check:provider-build-check`

### req-rr1c07: Durable plugin_resource pins with external Markdown snapshotting

External reviewable resources presented via `docs.present { kind: "resource", uri }`
persist as `source_kind = 'plugin_resource'` rows in `session_pinned_docs` with
non-null `resource_plugin_id`, `resource_kind`, `resource_uri`, and
`resource_key` metadata (enforced by an in-table CHECK constraint on both
PostgreSQL and SQLite), retaining single-owner session scoping,
content-addressed Markdown snapshots, annotations, sidebar promotion, and
detached retention. Controller reads external resources strictly through the
originating session's Machine extension RPC (never via direct Controller network
fetches), matches `{owner}/{repo}` case-insensitively against the session
workspace's configured remotes, formats a deterministic Markdown snapshot,
and fails closed when the target plugin is inactive or the URL escapes the
workspace's authorized repository remotes.

Source: `migrations/0125_pinned_doc_plugin_resource.sql`,
`migrations/sqlite/0100_pinned_doc_plugin_resource.sql`,
`components/store/src/store/session_pinned_docs.rs`,
`components/server-runtime/src/server/pinned_docs/source.rs`.

- Verified-by: `test:components/store/src/store/session_pinned_docs/tests.rs::sqlite_pinned_docs_plugin_resource`
- Verified-by: `test:components/server-runtime/src/server/pinned_docs/tests/review_plugins.rs::review_recognizers_github_pr_issue_snapshots_are_read_only_and_durable`
- Verified-by: `test:components/server-runtime/src/server/pinned_docs/tests/review_plugins.rs::review_recognizers_github_unmatched_remote_and_changed_identity_fail_closed`

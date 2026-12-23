# Inventory: where every part of the legacy server goes

State of `origin/main` at `debd10a42` and of the Hawk main Store on 2026-12-22
(205 tables). "Core" means a Rust Core record in `home.sqlite3`. "Stage" is the
stage in [spec.md](spec.md) that moves the item. The old table itself is
deleted in Stage 11. Where a row says Stage 6 or 7, the rows of Claude sessions
follow in Stage 8.

## Durable tables

| Tables | Target | Stage |
| --- | --- | --- |
| `sessions`, `session_native_conversations`, `session_policy_intents`, `session_active_spec`, `session_experiment_assignments`, `serialized_account_requirements` | `session` state | 7 |
| `events` | Transcript: ledger rows, then sealed Objects | 6 |
| `archived_lineage_events`, `archived_lineage_segments`, `session_lineage_edges` | References to sealed Objects; the edge is `session` state | 6, 7 |
| `session_turn_completions`, `prompt_dispatches`, `pi_dispatch_reservations` | Turn state and effect outcomes of `session` | 7 |
| `session_mutation_receipts`, `session_duplicate_receipts`, `agent_api_operations` | `session` state (seen commands) and ledger receipts; API receipts keep digest and result | 7, 10 |
| `scheduled_wakeups` | Wakes of `session` | 7 |
| `session_agents`, `session_agent_segments`, `session_agent_advances` | `session` state; an advance is an effect | 7 |
| `provider_session_transitions`, `provider_session_transition_commits`, `provider_session_transition_stops` | Effects of `session` | 7 |
| `session_worker_task_observations`, `task_acknowledgements` | `task` actor; acknowledgement in `principal` | 9, 10 |
| `session_widgets`, `session_widget_clears`, `session_widget_interactions`, `session_widget_html_versions`, `session_widget_html_stages`, `session_widget_html_stage_begins`, `session_widget_html_stage_chunks` | `doc` actors and Objects; index in `session` | 7 |
| `session_doc_snapshots`, `session_pinned_docs` | Objects; list in `session` or `project` | 7 |
| `transcript_anchors` | Core record beside the transcript; the reducer reads it at start | 6 |
| `session_folders`, `workspace_item_order`, `folder_trash_only_receipts`, `draft_workspace_folder_imports` | `library`; the import record ends | 7 |
| `native_conversation_purges`, `worktree_deletions` | Effects of the purge operation in `library` | 7 |
| `managed_agent_calls`, `managed_call_approvals`, `managed_call_approval_revisions`, `managed_call_notices`, `managed_review_inputs`, `managed_review_sources`, `approval_notices` | `call`; inputs as Objects | 9 |
| `peer_notices`, `peer_watches` | Messages; the watch is `session` state | 9 |
| `capacity_waiters` | Messages to `quota` | 10 |
| `swarms`, `swarm_members`, `swarm_messages`, `swarm_notices`, `swarm_operations`, `swarm_read_cursors`, `swarm_tasks` | `swarm` | 10 |
| `workflows`, `workflow_agents`, `workflow_events`, `workflow_notices`, `workflow_rpc_receipts` | `workflow`; notices move with `call` | 9 |
| `automations`, `automation_revisions`, `automation_revision_bindings`, `automation_runs`, `automation_run_descendants`, `automation_operation_receipts`, `automation_approval_challenges`, `automation_capacity_locks`, `automation_machine_fences`, `automation_notification_intents`, `automation_notification_deliveries`, `automation_notification_prefs` | `automation`; schedule as wakes, notifications as effects | 10 |
| `background_commands`, `background_command_notices` | `task` | 9 |
| `subagent_sessions`, `subagent_turns`, `subagent_notices`, `subagent_events` | `task`; events are transcript rows of the child | 10 |
| `policy_profiles`, `skills`, `mcp_servers`, `routes` | `catalog`, in one step with `agents` | 10 |
| `providers`, `models`, `offerings`, `custom_endpoints` | `catalog`, after accounts | 10 |
| `entitlements` | Accounts | 10 |
| `subagent_definitions` | With `subagent_sessions` | 10 |
| `registry_bundles`, `registry_candidates`, `registry_changes`, `registry_releases`, `registry_revisions` | Retired with CI: this was its change registry, not the catalog. No code reads them | 11 |
| `agents`, `agent_revisions`, `agent_replacements`, `agent_mcp_servers`, `agent_skills`, `agent_policy_profiles`, `agent_offering_shortlists`, `binding_snapshots` | `agent`; snapshots as Objects | 10 |
| `plugin_install_operations`, `plugin_install_staging_resolutions`, `plugin_uninstall_operations`, `plugin_uninstall_resolutions` | `plugin` effects | 10 |
| `draft_documents`, `draft_document_history`, `draft_document_operations`, `draft_document_owners`, `draft_document_purged_ops`, `draft_document_tombstones`, `draft_document_trash_meta` | `library` | 7 |
| `doc_translation_cache` | Core table `core_translations_entries`; built, not in use | 10 |
| `user_preferences`, `user_preference_owners`, `user_preference_operations` | `principal`; needs Rust slots | 10 |
| `notification_intents`, `notification_deliveries` | Effects of `principal` | 10 |
| `web_push_subscriptions`, `web_push_subscription_capabilities` | Core (endpoint keys) | 10 |
| `experiments`, `experiment_revisions`, `experiment_proposals`, `experiment_decision_snapshots`, `experiment_audit_log` | `experiment`; with the sessions, because creating a session assigns it, also on the native Claude login path | 7, 8 |
| `experiment_mcp_call_facts`, `turn_cache_facts`, `turn_cache_backfill_state`, `session_cache_events`, `provider_usage_events`, `usage_execution_machines` | Evals or usage projection | 10 |
| `quota_pools`, `quota_observation_pools`, `passive_spend_ledger`, `provider_account_controls`, `provider_account_agent_stops`, `provider_account_stops`, `provider_account_reset_schedules`, `scheduled_provider_actions`, `provider_action_logs` | `quota` state, wakes and effects | 10 |
| `specialized_tool_grants`, `specialized_tool_holds` | `quota` | 10 |
| `p10_management_profiles`, `p10_profile_bindings`, `p10_account_grants`, `p10_admission_freezes`, `p10_admission_records`, `p10_reservation_ledger` | `quota` policy and holds; grants in Core | 10 |
| `provider_accounts`, `provider_account_registries`, `provider_account_grants`, `provider_account_fences`, `provider_account_operations`, `provider_grant_routes`, `provider_login_operations`, `provider_native_generations`, `provider_native_login_renewals`, `provider_usage_producers`, `account_metadata` | Core account registry; the fence is the account generation | 10 |
| `provider_browser_shares`, `provider_browser_share_members`, `provider_browser_share_bindings`, `provider_legacy_browsers`, `browser_placements`, `browser_pending_navigations`, `browser_device_bindings` | Core records; only the live placement is a K3 binding | 10 |
| `standalone_browsers`, `standalone_browser_operations` | `task` with a K3 binding | 9 |
| `users`, `user_sessions`, `user_devices`, `user_device_refresh_tokens`, `user_api_tokens`, `user_passkeys`, `admin_passkeys`, `external_passkey_ceremonies`, `identities`, `identity_links`, `identity_link_operations`, `oidc_logout_jtis`, `core_security_authority`, `auth_audit_events`, `active_client_leases` | Core auth | 10 |
| `cardea_operations`, `cardea_operation_capacity`, `cardea_v4_intents`, `cardea_v4_logins`, `cardea_v4_proofs` | Core auth | 10 |
| `machines`, `machine_enrollment_tokens` | Core Machine registry | 10 |
| `ci_hosts`, `ci_workers`, `ci_jobs` | Retired: Fleet runs CI. No code reads them; dropped with their rows | 11 |
| `portolan_approvals`, `portolan_audit`, `portolan_outbox`, `portolan_watermark` | `catalog` effects; audit in the Log | 10 |
| `route_receipts` | With `call`: why a route was advised, written once and never changed | 9 |
| `runtime_incidents` | Core table `core_signal_incidents`; built, not in use | 10 |
| `telemetry_binding_journal` | Core | 10 |
| `settings` | Split by key, see below | 7, 9, 10 |
| `_sqlx_migrations` | Ends with the main Store | 11 |
| `session_reservations` | `session`, as its reservation; new for the library | 8 |

View `session_work`: ends in Stage 9. Until then a table of work leases is one
more source of it. Afterwards the leases in `session` state replace it.

## Files and stores in the data directory

Names only. Files with keys are never read or copied by a migration step.

| Files | Target | Stage |
| --- | --- | --- |
| Main Store file, `sqlite-migration-*.json` | End | 11 |
| `home.sqlite3`, `home-epoch.json`, `netmap-floors.json`, `objects`, `packs`, `deploy` | Stay; the new system. A list of deleted actor IDs is added beside `home-epoch.json` | 7 |
| `evals.sqlite` | Stays a projection with a cursor, and stays in the backup | 6, 10 |
| PostgreSQL tables `eval_*` | End with PostgreSQL support | 11 |
| `artifacts` | CAS; reading old paths stays until all are copied | 10 |
| `usage-snapshot.json`, `usage-named.json`, `usage-rate-limits.json`, `usage-renewals.json` | `quota` state; renewal records stay in Core. Claude last | 10 |
| `web-push-subscriptions.json` | Retired; no code reads or writes it. Deleted with the old files | 11 |
| `project-placement.json` | `project` state | 10 |
| `plugins/live/<id>/state/db.sqlite` | Stays: private store of one Plugin. Its `core_passkeys` rows become Core auth records | 10 |
| `machine-plugins.json`, `plugin-hosts.json`, `telemetry-plugin.json`, `retired-providers` | Core records, written by effects of `plugin`. The desired set for OVH must not change | 10 |
| `plugin-catalog`, `provider-catalog`, `model-intel` | Files stay as signed input; `catalog` holds the chosen revision | 10 |
| `convergence-freeze.json` | Stays in Core | — |
| `file-buffers.json`, `code-cache` | Stay in Core; can be rebuilt | — |
| `authentication.json`, `cardea-oidc.json`, `cardea-oidc-client`, `cardea-v4.json`, `cardea-v4.seed`, `provider-auth-service`, `provider-signing`, `web-push-vapid.key`, `service-id`, `local-operator` | Stay where they are; Core only | — |
| `config`, service configuration | Stays in Core | — |
| `logs` with the wait-cache database, `ui-logs`, `frontend-performance` | Stay in Core; diagnostics, not product state | — |

The in-memory request ledger of `external_intake` becomes `seen_ops` (Stage 10).

## Settings keys

| Keys | Target | Stage |
| --- | --- | --- |
| `session_in_flight_prompts`, `session_steer_reservations`, `session_delivery_hold`, `session_delivery_policy`, `session_held_sends`, `session_queue_paused`, `session_failure_hold`, `session_timer_restart`, `session_cancelled_prompts`, `session_resource_wait`, `session_uncertain_effect_ack`, `session_owner_turn_lost`, `session_turn_budget`, `session_turn_grants`, `session_pending_undelivered_notices` | `session` turn state | 7 |
| `session_tools`, `session_capabilities`, `session_review_effort`, `session_mcp_default`, `session_mcp_bindings`, `session_config_revert`, `session_subagent_policy`, `session_swarm_policy`, `session_workflow_agent_policy`, `session_context_rollover` | `session` configuration | 7 |
| `session_context`, `session_context_carrier`, `session_context_paid_consent`, `session_cleared_native`, `session_cleared_worker`, `session_fork`, `session_continued_from`, `session_spawned_from`, `session_created_by`, `session_handoff_resumed`, `session_subagent_parent`, `session_swarm_identity`, `session_workflow_agent_identity`, `session_trigger` | `session` lineage | 7 |
| `session_hibernated`, `session_dormant_since`, `session_startup_history`, `session_startup_cleanup` | `session` state while the worker is stopped or its start failed | 7 |
| `session_provider_auto_update`, `session_provider_update_when_idle`, `session_provider_reload_rollback`, `provider_update_failure`, `session_provider_auth_recovery` | `session` effects | 7 |
| `session_trashed_with` | `library` | 7 |
| `session_sidebar_detached` | `session` lineage | 7 |
| `delegation_task`, `session_sol_delegation`, `session_sol_delegation_delivery`, `session_sol_delegation_refusals` | `call` | 9 |
| `transcript_anchors.calls_since_admission` | Ends when the anchors move | 6 |
| `agent_tools`, `agent_review_effort`, `agent_turn_budget` | `agent` | 10 |
| `cowboy.permissions`, `cowboy.admin.identities`, `cowboy.registration`, `cowboy.session_limits` | Core auth | 10 |
| `machine_maintenance` | Core Machine record | 10 |
| `provider_account_logout` | Core account record and its effect | 10 |

Not constants, but keys of the same table:

| Keys | What they are | Target | Stage |
| --- | --- | --- | --- |
| `session-create:<digest>` | Receipts of created sessions (`store/creation_receipts.rs`). A repeated request gets the first answer instead of a second session, and pending ones are finished after a restart | `session`, seen commands | 7 |
| `transcript_ledger:in_use`, `transcript_ledger:session:<id>`, `notification_ledger:in_use`, `acknowledgement_ledger:in_use`, `signal_ledger:in_use` | Notes that the ledger has the data, for a start without it | End with the main Store | 11 |
| `session.autoResume.default` | Retired | Not imported | — |

## Hub memory per session (`struct Session`)

| Fields | Target |
| --- | --- |
| `queue`, `drafts`, `deferred_scheduled_drafts`, `steer_reservations`, `reserved_recovery_cmids`, `committed_parked_cmids`, `activating_recovery_drafts` | `session` state |
| `editing`, `editing_token`, `editing_epoch` | `session` state with a wake as time limit |
| `in_flight`, `in_flight_epoch`, `in_flight_dispatch_cmids`, `dispatch_pending`, `durable_handoff_head`, `delivery_hold`, `explicit`, `pending_retired_dispatches`, `active_turn_id`, `active_turn_compacting`, `turn_completion_latched`, `owner_turn_seq`, `owner_turn_absent` | `session` turn state and effect |
| `dispatched_cmids`, `dispatched_origins`, `dispatched_origin_order` | `seen_ops` |
| `pending_echoes`, `pending_echo_order`, `active_echo` | Core ingest lane; matched by effect ID |
| `log`, `cold_tail`, `log_bytes`, `event_count`, `reached_start`, `next_seq`, `unpersisted_min_seq`, `history_boundary`, `restored_last_event_at_ms`, `startup_history_only` | Transcript and K3 live buffer |
| `last_activity`, `last_model_activity`, `usage_evidence`, `compaction_usage`, `restored_context_has_user_message` | `session` state |
| `meta`, `mobile_review`, `config_options`, `config_preferences`, `config_previews`, `pending_actions` | `session` state; large option lists as Objects |
| `lineage_pins`, `native_fork_staging`, `handoff_fences`, `clear_pending` | `session` state |
| `runtime_epochs`, `lifecycle_epoch`, `machine_lineage`, `code_incarnation`, `worker_background`, `exit_flags`, `provider_generation_missing` | K3 binding held by `session` |
| `provider_auth_recovery_attempt` | Effect attempt |
| `wakeup_generation`, `pending_wakeup_generation`, `committed_wakeup` | Wake |
| `trash_pending` | Reservation from `library` |

All retire with Stages 7 and 8. The code is deleted in Stage 11.

## Hub memory for the whole server (`struct HubInner`)

| Fields | Target | Stage |
| --- | --- | --- |
| `sessions`, `reserved_session_ids`, `clear_epochs`, `context_edits`, `config_in_flight`, `restart_interrupted`, `lost_execution`, `lost_drafts` | `session` | 7 |
| `residency_store`, `residency_metrics`, `memory_ceilings` | Committed state in memory; the residency loader ends | 7 |
| `agent_advance_reservations`, `agent_advance_gates` | Effect of `session` | 7 |
| `order`, `folders`, `workspace_orders`, `folder_tx_in_flight`, `folder_tx_lock`, `purging_draft_folders`, `purged_sidebar_continuations` | `library` | 7 |
| `draft_transfer_locks`, `draft_announcements` | Draft move operation; change message | 7 |
| `subagent_start_leases` | Work leases of `session` | 10 |
| `provider_update_offers`, `provider_reload_rollbacks`, `automatic_update_failed_sessions` | `plugin` and `session` | 7 |
| `session_experiment_overrides`, `experiment_debug_pins` | `experiment` | 7, 8 |
| `settings`, `rollover_policy_epoch`, `preference_announcements`, `review_default_receipts` | `principal`, `catalog` | 10 |
| `auth_parents`, `admin_cardea_issuer`, `product_permissions` | Core auth | 10 |
| `runtime_restrictions`, `mcp_launch`, `runtime_reconciliation`, `runtime_projection`, `background` | Core Machine registry and K3 | 10 |
| `config_option_filter`, `history_reducer` | `config_option_filter` is code without state. `history_reducer` has state: it goes to the transcript writer, which rebuilds it at start | 6 |
| `artifacts` | CAS | 10 |
| `tx`, `session_fanout_seq`, `broadcast_last_bytes`, `full_settings_snapshots`, `full_session_list_snapshots`, `sync`, `sync_apply_gate`, `boot_epoch` | Edge fan-out from committed state; ledger position as version | 7 |
| `store_tx`, `store_acks` | End; the ledger commit is the acknowledgement | 7 |
| `dispatch_tx`, `scheduler_tx` | Effect scheduler and wake driver | 7 |
| `notice_claims` | `seen_ops` | 9 |
| `next_qid`, `next_error_id` | IDs from the operation ID | 7 |

## Shared memory outside `HubInner`

Fields of `AppState` in `rt/state.rs`:

| Fields | Target | Stage |
| --- | --- | --- |
| `hub`, `store`, `persistence_health` | End | 11 |
| `session_create_replays`, `lost_turns`, `session_maintenance` | `session` | 7 |
| `session_supervisor` | Pack `session-supervisor`; observations and backoff are rebuilt at start | 10 |
| `peer_watches`, `sol_delegation_gate`, `managed_calls` | `session`, `call` | 9 |
| `background_commands`, `execution_preparations`, `execution_readiness`, `execution_closures` | `task`; process bindings in K3 | 9 |
| `workspace_preparations`, `project_placement` | `project` | 10 |
| `automations`, `swarms` | Ways to the Packs `automation` and `swarm`, which have moved | 10 |
| `extensions` (`memory`, `bindings`, `launches`, `mcp`) | K3 bindings and launch cache in Core; the Zion relay stays there | 10 |
| `accounts`, `provider_auth`, `provider_auth_executors`, `usage` | Core account records and send gate; `quota` | 10 |
| `plugins`, `plugin_storage`, `plugin_catalog`, `provider_catalog`, `plugin_lifecycle_fences`, `telemetry_resolution_plans`, `telemetry_recovery_plans`, `telemetry_binding_plans`, `telemetry_binding_fence`, `telemetry_writer_admission` | `plugin`, `catalog`; fences become the actor's own state | 10 |
| `desired_machine_components`, `desired_machine_plugins`, `component_convergence`, `convergence_freeze` | Stay in Core. Input to the Claude check | — |
| `runtime_router`, `machine_control`, `machine_snapshots`, `supervisor`, `colocated_machines`, `runtime_health`, `capacity_runtime` | Stay in Core: Machine links and live capacity | — |
| `notifications`, `web_push` | Core delivery of `principal` effects | 10 |
| `product_authentication`, `oidc_transactions`, `oidc_native_handoffs`, `device_authorizations`, `device_access` | Stay in Core auth | — |
| `agent_api`, `zed_adapter_socket`, `web_root`, `web_roots`, `code`, `code_buffers`, `code_navigation_admission`, `observability`, `observability_cache`, `performance_reader`, `frontend_performance_store`, `logs_dir`, `ui_logs`, `upgrade_overview_cache` | Stay at the edge; no product state | — |
| `service_id`, `service_config`, `service_config_path`, `shutdown`, `public_origins`, `product_auth_enabled`, `allow_colocated_trusted_unattended`, `query_fixture` | Configuration; stays | — |

Statics that hold changing state. Compiled patterns, parsed tables, name
counters and test helpers are not state and are not listed:

| Where | Items | Target | Stage |
| --- | --- | --- | --- |
| `session_trash`, `native_conversation_gc` | `PENDING_FOLDER_PURGES`, `WAKE` | `library` operations and wakes | 7 |
| `session_context`, rollover, settlement, clear settlement | `WRITES`, `LOCK`, `PENDING`, `WAKE`, `LOST_REPLIES` | `session` | 7 |
| `session_reclaim` | `RECENT_WAKES`, `PENDING`, `RESERVED`, `DECISIONS` | `session` effects to stop workers | 7 |
| `send_delivery`, `config_revert` | `IN_FLIGHT`, `POLICY_WRITES`, `REVERT_LOCK` | `session` | 7 |
| `pinned_docs` | `LOCKS`, `ORDER` | `session`, `project` | 7 |
| `provider_auth_flow`, `provider_accounts`, renewal | `BACKOFF`, `NUDGE`, `PENDING_CONTRADICTIONS`, `OWNER_REFRESHES`, `LEDGER` | Core account records | 10 |
| `swarms`, `workflows`, `superagent` | `POST_COMMIT_TURN_END_TX`, `POST_COMMIT_PROMPT_ECHO_TX`, `BOOT_ID`, `SYNC_WAITERS`, `IN_FLIGHT_STARTS`, `SESSION_MODE_REVS`, `RPC_WAITERS`, `CAPACITY_NOTIFIERS`, `WRITES` | `swarm`, `workflow`, `session`; waiters stay at the edge | 10 |
| Managed calls, peer notices | `UPDATES`, `WATCHES`, `GENERATION` | `call`, `session` | 9 |
| Queue and dispatch in `src/core/hub_queue/` | `AUTOMATION_DISPATCH_TOKENS` | Operation ID from `automation` | 10 |
| Machine ingest `src/remote_runtime/` | `DECLINED`, `PERSISTENCE_RETRY_SCHEDULED`, `WAITING` | Effect outcome and retry; ingest lane | 7 |
| `src/subagent_transcripts.rs` | `SINK`, `FENCES`, `FENCE_GEN`, `FENCE_WAKE` | Transcript writer | 6 |
| Event capture for Evals and cache facts | `CAPTURE` (three) | Cursor on the ledger; log capture stays | 10 |
| Artifacts, workspace staging | `EVENT_PINS`, `STAGING` | Object pins in the ledger | 10 |
| Portolan, Provider deliveries | `GRANTS`, `NEXT_DELIVERY_REVISION` | `catalog`, `plugin` | 10 |
| Agent tools, capability exposure | `SAVES`, `PROJECTION` | `agent` | 10 |
| Project placement | `CURRENT`, `COUNTS` | Live view of egress in Core | — |
| Egress evidence, Cardea requests | `GLOBAL_EGRESS_TRACKER`, `REQUESTS`, `SLOTS` | Stay in Core | — |
| Session IDs, connection epochs, lanes | `LAST_CREATED_AT_MS`, `NEXT_CONNECTION_EPOCH`, `NEXT_LANE` | Stay in Core | — |
| Evals and digest readers | `MAINTENANCE`, `EVALS_READ`, `READERS` | Stay; they limit load | — |
| `execution/writes` | `LOG` | `task` | 9 |
| `machine_lanes`, `machine_post_edit`, `machine_handshake` | `TARGETS`, `LOCKS` | Stay in Core | — |
| Agent API | `PREFERENCE_WRITES`, `EFFECTS`, `RECORDS`, `LEDGER`, widget `ADMISSIONS` | `principal`, effects, `seen_ops` | 10 |
| Agent API | `ADMISSION`, `HELD`, `FILE_LOCKS`, `CURSORS`, `WINDOWS`, `WARM`, `BLITZ_POOL`, `TRACKER`, `TARGET_SLOTS`, `SEEN_HELP_TOPICS`, overflow `STORE` | Stay at the edge; short-lived | — |
| Code checks, artifacts, signal digest | `RUNS`, `OPERATIONS`, `PIN_LOCK`, `WRITE_LOCK`, `WRITER` | Stay; artifact locks end with the CAS | 10 |

## `StoreWrite` messages

| Messages | Replaced by | Stage |
| --- | --- | --- |
| `AppendEvent` | Core append | 6 |
| `Barrier` | Not needed | 7 |
| `InsertSession`, `DeleteSession`, `UpdateStatus`, `UpdateTitle`, `UpdateCwd`, `SetAgentSessionId`, `ClearAgentSession`, `UpdateConfigOptions`, `UpdateConfigPreferences`, `UpdateMobileReviewState`, `FreezeLineagePrefix`, `ClearEvents` | `session` transitions | 7 |
| `RecordTurnCompletion`, `UpdatePending`, `UpdatePendingInFlight`, `MutateInFlightPrompts` | `session` transitions | 7 |
| `ReloadProvider`, `ReloadProviderWithRollback`, `MarkReloadStopAttempted`, `RollbackProvider` | Effects of `session` | 7 |
| `UpsertWakeup`, `DeleteWakeup` | Wakes | 7 |
| `UpdateWorkspaceOrder`, `UpdateSessionOrder`, `ReplaceSessionFolders`, `UpdateSessionPlacement`, `SetSessionsTrashed` | `library` | 7 |
| `UpdateSessionUsage` | `session` state | 7 |
| `RecordOccurrence`, `RecordSessionError` | `signal` | 10 |
| `PutSetting` | See settings keys | 7, 10 |

## Background loops and tasks in the Controller

Paths are short: `rt/` is `components/server-runtime/src/server/`, `acc/` is
`components/server-accounts/src/server/`, `api/` is
`components/server-agent-api/src/server/`.

| Loop or task | Target | Stage |
| --- | --- | --- |
| Store writer `rt/background_jobs.rs`, `rt/persistence_lifetime.rs`, `rt/persistence_lifetime/` (`claim`, `domain`, `writer`), `src/core/hub_in_flight.rs` | End; `HomeWriter` | 7, 11 |
| Dispatch `rt/background_jobs/dispatch.rs`, `rt/send_delivery.rs`, `src/remote_runtime/prompt_tracking.rs` | Effect scheduler | 7 |
| Timers `src/scheduler.rs`, `src/core/hub_wakeup.rs`, edit grace in `rt/client_commands.rs` | Wakes | 7 |
| Startup `rt/startup_restore.rs`, `rt/startup_tasks.rs`, `rt/session_create_replay.rs`, runtime reconciliation, `src/subagent_transcripts.rs` | Recovery of pending messages and effects | 7 |
| `src/core/hub_events.rs`, `src/remote_runtime.rs`, `src/remote_runtime/` (`pump_observation`, `inventory`, `native_admission`, `account_gate`, `notice_recovery`, `reset_admission`) | Core ingest lane | 6 |
| `src/core/hub_provider_pins/reload_rollback.rs`, `rt/config_revert.rs`, `rt/session_provider_updates.rs` | Effects of `session` | 7 |
| Session supervisor `rt/session_supervisor/mod.rs` | Its Pack; what it reads comes from `session` and `quota` | 10 |
| Context `rt/session_context.rs`, `rt/session_context/` (`cancel`, `fork`, `fork/btw`, `rollover`, `settlement`) | `session` | 7 |
| Memory and residency `rt/memory_reclaim.rs`, `rt/session_reclaim.rs`, `rt/session_maintenance.rs`, `rt/session_maintenance/crashed_workers.rs` | End for Hub memory; worker stop is an effect of `session` | 7 |
| `rt/session_tasks`, session agent advance recovery | `session` | 7 |
| MCP bindings `rt/mcp_bindings.rs`, `rt/mcp_bindings/` (`launch`, `launch/recovery`, `relay`, `relay/renewal`) | K3 bindings in Core | 7 |
| Trash and purge `rt/session_trash.rs`, `rt/native_conversation_gc.rs`, purge sweeper, `rt/session_api/sidebar_detach.rs` | `library` wakes and effects | 7 |
| Managed calls `rt/managed_calls/` (`coordinator`, `coordinator/observation`, `coordinator/signal_risk`, `runner`, `wait_observation`, `approval/durable`, `approval/launch`, `approval/recovery`), `src/core/hub_managed_calls.rs`, `components/store/src/managed_calls/` (`gateway`, `snapshot`), `components/store/src/store/managed_calls/wait_observation.rs`, `repair_call_anchors` | `call` | 9 |
| Delegation `rt/sol_delegation/gate/quota.rs` | `call` and `quota` | 9 |
| Peer notices `rt/peer_notices.rs` and its recovery | Messages | 9 |
| Swarms `rt/swarms.rs`, `rt/swarms/` (`board`, `reconcile`, `spawn`) | `swarm` | 10 |
| Workflows `rt/workflows.rs`, `rt/workflows/` (`reconcile`, `rpc`) | `workflow` | 9 |
| Automations `rt/automations/engine.rs`, `rt/automations/engine/observe.rs` | `automation` | 10 |
| Background commands `rt/background_commands.rs`, `rt/background_commands/reconcile.rs` | `task` | 9 |
| Subagents `rt/subagents.rs`, `rt/subagents/reconcile.rs` | `task` | 10 |
| Execution `rt/execution/recovery.rs`, `rt/execution/sessions.rs`, execution reconciler | Effects with K3 bindings | 9 |
| Workspace `rt/workspace_preparation.rs`, `rt/colocated_preparation.rs`, code holdings | `project` effects | 10 |
| Browsers `acc/standalone_browsers/lifecycle.rs`, `acc/provider_accounts/browser/` (`placement`, `shares`, `viewer`), browser observer | `task` and Core K3 | 9, 10 |
| Account controls `acc/provider_accounts/controls/` (`claude`, `logout`, `reconcile`), `acc/provider_accounts/revocation.rs` | Core generation and effects | 10 |
| Usage `acc/provider_accounts/usage.rs`, `acc/provider_accounts/usage/` (`portable`, `portable/renewal`, `reset`, `reset/schedule`, `eval_snapshots`), `rt/provider_reset_timer.rs`, `rt/quota_actor.rs`, usage broadcast | `quota` wakes and effects | 10 |
| Usage views `rt/usage_api.rs`, `src/usage.rs`, `src/usage/eval_snapshots.rs`, `rt/cache_metrics_api/heartbeat.rs` | Projection built in memory; the heartbeat is an effect of `session` with the same rules as today | 10 |
| Login `rt/provider_auth_flow/reconciler.rs`, shared authentication adoption | Core effects | 10 |
| Auth `components/server-auth/` (`product_auth_api`, `product_auth_api/oidc`, `product_auth_api/read_credentials`, `types`), `components/wire/src/machine_auth.rs`, generation retention | Stays in Core | 10 |
| Machine links `rt/machine_connection.rs`, `rt/machine_connection/` (`frames`, `liveness`), `rt/machine_events.rs`, `rt/machine_lanes.rs`, presence sweeper | Stays in Core; never blocks on a commit after Stage 6 | 10 |
| Releases `rt/upgrade_api.rs`, component convergence | Activation stays in Core; the CI queue, its routes and commands are removed | 10 |
| Plugins `components/server-plugins/` (`plugin_install`, `plugin_uninstall`, `plugin_uninstall/reconcile`, `plugin_uninstall/resolution`), `src/plugin_catalog/watch.rs`, `src/plugin_process.rs`, `src/plugin_process/settled.rs`, `src/provider/mod.rs` | `plugin` effects; processes are K3 | 10 |
| Agents `rt/agents/defaults.rs`, `rt/agents/replace.rs`, agents policy | `agent` | 10 |
| Portolan `src/portolan/mirror.rs`, `src/portolan/mirror/io.rs` | `catalog` effects | 10 |
| Superagent, `rt/local_operator.rs`, `rt/external_intake.rs`, notifications and web push | `session` and `principal` effects | 10 |
| Drafts `rt/draft_documents/trash_routes.rs`, `rt/draft_documents/folder_trash_routes.rs`, `rt/doc_translation/service.rs` | `library` | 7 |
| Experiments guardrail watcher | `experiment` wake | 7, 8 |
| Evals `rt/evals/mod.rs`, `rt/evals/projectors.rs`, evals capture, `components/store/src/store/cache_events/collector.rs` | Projection with a cursor | 6, 10 |
| Agent API jobs `api/agent_api/` (`code_reads`, `code_reads/codex_push`, `code_reads/post_edit_inspect`, `control/apply`, `query/checker`, `sandbox`), `src/agent_mcp.rs`, `src/agent_mcp/binding.rs`, `rt/capability_exposure.rs` | Stays at the edge; a durable result is an effect | 10 |
| Client sockets `rt/client_ws.rs`, `rt/client_ws/fanout.rs`, `rt/client_commands/open.rs` | Stays at the edge; reads committed state | 7 |
| Code tools `components/server-code/`, `components/server-code-buffers/`, `src/code_adapter.rs`, `src/code_review/git.rs`, `rt/spec_review/vasco.rs`, `src/workspace_extensions/runtime.rs` | Stays in Core; no durable state | — |
| Telemetry and logs `components/server-telemetry/`, `components/sqlite-observe/`, `src/logs/` (`capture`, `source`), `src/observability.rs`, `src/observability_overview.rs`, `src/performance_query.rs`, `src/ui_logs.rs`, `src/ui_logs/writer.rs`, `rt/signal_digest` | Stays in Core; not session state | — |
| Configuration `src/config/file_buffers.rs`, `src/config/handle.rs` | Stays in Core | — |
| Process start `components/server/src/server.rs`, `components/server-runtime/src/server.rs` | Stays; starts only what is left in this table | 11 |
| Home `components/server-runtime/src/actor_runtime/` (`mod`, `maintenance`), home admission | Stays; it is the new system | — |

Processes on the Machine (`components/machine`, `src/worker.rs`,
`src/supervisor`) are not part of the Controller. They keep their role. The
worker's event buffer becomes the only copy of output between send and commit.

## What nobody works on

Checked on 2026-12-23 at `0d06be085` against the live main Store, the code and
the open branches. The list above names all 205 tables, all settings keys, all
fields of `Session` and all `StoreWrite` messages. Having a target is not the
same as having somebody who moves it. **The old server cannot be switched off
while a row of this section is open.**

Covered elsewhere and not repeated here: sessions, transcripts, `library`, draft
documents, `catalog` with `agents`, calls with notices, watches, tasks and
workflows (design only), accounts, auth, Machines, quota and usage ingest (design
only), preferences (moved), notifications (built, not in use).

### Domains

| Domain | Tables or files | Rows | What is missing |
| --- | --- | --- | --- |
| Plugins | `plugin_install_operations`, `plugin_uninstall_operations` and their resolutions; `machine-plugins.json`, `plugin-hosts.json` | 1616, 20 | A design. The operations lock `machines`, so they follow the Machine registry. Needs a check that the desired set for OVH does not change |
| Projects | `project-placement.json`, `workspace_preparations`, placement and defaults | 1 file | A design of `project`. Session creation and folders read it |
| Agent API receipts | `agent_api_operations` | 4930 | Who splits them: a receipt belongs to the actor that executed the command, and there are many |
| Subagents | `subagent_sessions`, `subagent_turns`, `subagent_notices`, `subagent_events` | 77k events | A design. The events are a transcript, so the transcript reader has to know this second kind |
| Experiments | `experiments` and four tables | 3 | Moves with session creation, also the native Claude path. No design |
| Widgets and pinned documents | `session_widgets` and six tables, `session_doc_snapshots`, `session_pinned_docs` | 12, 60, 46 | Designed: widgets with `session`, pinned documents in `principal`. Clear and purge change them in the session's transaction |
| Incidents | `runtime_incidents` | 7729 | Built, not in use. Needs a reader of format 9 first |
| Task acknowledgements | `task_acknowledgements` | 9 | Built in `principal`, not in use. Needs a reader of format 8 first |
| Notification outbox | `notification_intents` | 900 a week | Its writers are the event batch and calls. It ends with them and is nobody's step yet |
| Push subscriptions | `web_push_subscriptions`, capabilities | 0 | A Core table. The sign-in session owns a subscription, so with auth |
| Cache facts | `session_cache_events`, `turn_cache_facts`, `turn_cache_backfill_state` | 73k, 17k, 1 | Projection from the transcript exists for `turn_cache_facts` (transcript reader). The other two have no step |
| Experiment facts | `experiment_mcp_call_facts` | 201 | With Evals |
| Route receipts | `route_receipts` | 1365 | With calls; not in that design |
| Evals | `evals.sqlite` and its sources | — | See the next table |
| Translation cache | `doc_translation_cache` | 365 | Only to switch it on |
| Telemetry binding | `telemetry_binding_journal`, `telemetry-plugin.json` | 0 | With plugins |
| Portolan audit and approvals | `portolan_approvals`, `portolan_audit`, `portolan_outbox`, `portolan_watermark` | 0 | Written in the transactions of agents, routes and accounts, so with `catalog`; that design leaves the outbox open |
| Artifacts | `artifacts` | directory | Copy into the CAS, and a reader for the old paths |

**Proposed slices**, smallest first. None touches sessions, accounts, auth,
secrets, `plugins/` files or the launch of Claude. 1 to 3 change no behavior.

1. Incidents: every statement on `runtime_incidents` alone in
   `store/runtime_incidents.rs`, with the same recorded answers on both backends.
   Left outside are the joins of the diagnostic log and of Evals. Done.
2. Evals sources: one interface per domain instead of SQL on foreign tables, so
   that a move has to provide the source. A test refuses foreign tables in
   `store/eval_sources/`. Left outside are `events` and the capture before a
   delete, which belong to the transcript reader. Done.
3. The check of this list, described at the end. Done.
4. Translation cache: a Core table. Built, not in use.
5. Task acknowledgements into `principal`, with a ledger format of its own. Built,
   not in use.
6. Incidents into the ledger. Built, not in use. They are written after the event
   batch, not with it, so they need not wait for it.
7. Pinned documents, then widgets: see "Moving widgets and pinned documents" in the
   specification.

### Readers that are not in the Controller

They open the main Store by its path or name its tables. They fail, or worse
read an old state, when the data has moved.

| Reader | Reads | Needed |
| --- | --- | --- |
| Backup on the host and off-site, in Columbus | The whole main Store, required; the Home ledger with its Objects, where a failure is only a warning | A missing Home has to fail as well once it holds what no other file has; preferences are there already. At the end both without the main Store |
| Daily model audit `.agents/skills/model-intel/scripts/field.ts`, `periodic-audit.ts` | `managed_agent_calls`, `provider_usage_events` | A read API or a projection, before calls and usage move |
| `tools/context-rollover-report.ts` | `events` | Refuses a moved session already on the branch of the transcript reader; then the read API |
| CLI `machine-enroll`, `machine-revoke`, `store-copy` in `components/cli/src/cli.rs` | Open and migrate the main Store | The first two with the Machine registry; the last one ends |

### Reads inside the Controller that go stale without an error

A moved domain leaves its table behind. A query that still joins it gets an
answer, only the wrong one. These exist today:

| Query | Reads | Effect |
| --- | --- | --- |
| `store/eval_sources/events.rs`, `pre_delete.rs` | `events` and the rows of a session that is deleted | A moved session gives Evals nothing. The transcript reader provides it. All other sources ask the domain that owns the rows, so whoever moves a domain changes its reader in the same file |
| The model audit, `cache-telemetry.ts` | `events`, to see that no turn lacks its cache facts | New turns of a moved session are not there. The audit says "unknown" as soon as one session has moved. Next: the Store's own answer, once the transcript reader is integrated |

`swarm_members` looks like such a table and is not. It is read in `child_capacity.rs`,
`provider_accounts/revocation/completion.rs` and `session_metadata.rs`. No code
writes it any more, and nothing is missing: a Swarm worker starts as a subagent
and is in `subagent_sessions`, which each of these queries reads as well. They
must not ask the ledger, or a worker counts twice. The dead branches go with the
table.

## How this list stays complete

`just legacy-inventory-check`, part of `just structure-check`, reads the names
from the code. It fails if one has no row here, if a row has no target or no
stage, or if a row names nothing:

| Kind | Source |
| --- | --- |
| Tables | The SQLite migrations, run in memory, and the statements of the PostgreSQL ones, so that dropped tables do not count |
| Settings keys | All constants in `components/store/src/model/settings_keys.rs` |
| Hub fields and messages | `HubInner`, `Session` and `StoreWrite` in `src/core.rs` |
| Fields of `AppState` | `components/server-runtime/src/server/state.rs` |

Four lists have no such source and are compared by hand, the last time on
2026-12-23: statics, files in the data directory, loops, and settings keys that
SQL writes without a constant. A row also does not say that somebody works on it;
that is the section above.

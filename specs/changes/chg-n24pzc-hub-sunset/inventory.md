# Inventory: where every part of the legacy server goes

State of `origin/main` at `debd10a42` and of the Hawk main Store on 2026-12-22
(205 tables). "Core" means a Rust Core record in `home.sqlite3`. "Stage" is the
stage in [spec.md](spec.md) that moves the item. The old table itself is
deleted in Stage 9.

## Durable tables

| Tables | Target | Stage |
| --- | --- | --- |
| `sessions`, `session_native_conversations`, `session_policy_intents`, `session_active_spec`, `session_experiment_assignments`, `serialized_account_requirements` | `session` state | 6 |
| `events` | Transcript: ledger rows, then sealed Objects | 3 |
| `archived_lineage_events`, `archived_lineage_segments`, `session_lineage_edges` | References to sealed Objects; the edge is `session` state | 3, 6 |
| `session_turn_completions`, `prompt_dispatches`, `pi_dispatch_reservations` | Turn state and effect outcomes of `session` | 6 |
| `session_mutation_receipts`, `session_duplicate_receipts`, `agent_api_operations`, `route_receipts` | `seen_ops` and receipts of the ledger | 6, 7 |
| `scheduled_wakeups` | Wakes of `session` | 6 |
| `session_agents`, `session_agent_segments`, `session_agent_advances` | `session` state; an advance is an effect | 6 |
| `provider_session_transitions`, `provider_session_transition_commits`, `provider_session_transition_stops` | Effects of `session` | 6 |
| `session_worker_task_observations`, `task_acknowledgements` | `task` actor; acknowledgement in `principal` | 7 |
| `session_widgets`, `session_widget_clears`, `session_widget_interactions`, `session_widget_html_versions`, `session_widget_html_stages`, `session_widget_html_stage_begins`, `session_widget_html_stage_chunks` | `doc` actors and Objects; index in `session` | 6 |
| `session_doc_snapshots`, `session_pinned_docs` | Objects; list in `session` or `project` | 6 |
| `transcript_anchors` | View over the transcript | 4 |
| `session_folders`, `workspace_item_order`, `folder_trash_only_receipts`, `draft_workspace_folder_imports` | `library`; the import record ends | 5 |
| `native_conversation_purges`, `worktree_deletions` | Effects of the purge operation in `library` | 5 |
| `managed_agent_calls`, `managed_call_approvals`, `managed_call_approval_revisions`, `managed_call_notices`, `managed_review_inputs`, `managed_review_sources`, `approval_notices` | `call`; inputs as Objects | 5 |
| `peer_notices`, `peer_watches` | Messages; the watch is `session` state | 5 |
| `capacity_waiters` | Messages to `quota` | 7 |
| `swarms`, `swarm_members`, `swarm_messages`, `swarm_notices`, `swarm_operations`, `swarm_read_cursors`, `swarm_tasks` | `swarm` | 0, 7 |
| `workflows`, `workflow_agents`, `workflow_events`, `workflow_notices`, `workflow_rpc_receipts` | `workflow` | 7 |
| `automations`, `automation_revisions`, `automation_revision_bindings`, `automation_runs`, `automation_run_descendants`, `automation_operation_receipts`, `automation_approval_challenges`, `automation_capacity_locks`, `automation_machine_fences`, `automation_notification_intents`, `automation_notification_deliveries`, `automation_notification_prefs` | `automation`; schedule as wakes, notifications as effects | 7 |
| `background_commands`, `background_command_notices` | `task` | 7 |
| `subagent_sessions`, `subagent_turns`, `subagent_notices`, `subagent_events` | `task`; events are transcript rows of the child | 7 |
| `subagent_definitions`, `skills`, `mcp_servers`, `models`, `offerings`, `providers`, `routes`, `custom_endpoints`, `entitlements`, `policy_profiles` | `catalog` | 7 |
| `registry_bundles`, `registry_candidates`, `registry_changes`, `registry_releases`, `registry_revisions` | `catalog`; bundles as Objects | 7 |
| `agents`, `agent_revisions`, `agent_replacements`, `agent_mcp_servers`, `agent_skills`, `agent_policy_profiles`, `agent_offering_shortlists`, `binding_snapshots` | `agent`; snapshots as Objects | 7 |
| `plugin_install_operations`, `plugin_install_staging_resolutions`, `plugin_uninstall_operations`, `plugin_uninstall_resolutions` | `plugin` effects | 7 |
| `draft_documents`, `draft_document_history`, `draft_document_operations`, `draft_document_owners`, `draft_document_purged_ops`, `draft_document_tombstones`, `draft_document_trash_meta` | `doc`, with the list in `project` | 7 |
| `doc_translation_cache` | Cache as Objects; may be deleted | 7 |
| `user_preferences`, `user_preference_owners`, `user_preference_operations` | `principal` | 7 |
| `notification_intents`, `notification_deliveries` | Effects of `principal` | 7 |
| `web_push_subscriptions`, `web_push_subscription_capabilities` | Core (endpoint keys) | 7 |
| `experiments`, `experiment_revisions`, `experiment_proposals`, `experiment_decision_snapshots`, `experiment_audit_log` | `experiment` | 7 |
| `experiment_mcp_call_facts`, `turn_cache_facts`, `turn_cache_backfill_state`, `session_cache_events`, `provider_usage_events`, `usage_execution_machines` | Evals or usage projection | 4 |
| `quota_pools`, `quota_observation_pools`, `passive_spend_ledger`, `provider_account_controls`, `provider_account_agent_stops`, `provider_account_stops`, `provider_account_reset_schedules`, `scheduled_provider_actions`, `provider_action_logs` | `quota` state, wakes and effects | 0, 7 |
| `specialized_tool_grants`, `specialized_tool_holds` | `quota` | 7 |
| `p10_management_profiles`, `p10_profile_bindings`, `p10_account_grants`, `p10_admission_freezes`, `p10_admission_records`, `p10_reservation_ledger` | `quota` policy and holds; grants in Core | 7 |
| `provider_accounts`, `provider_account_registries`, `provider_account_grants`, `provider_account_fences`, `provider_account_operations`, `provider_grant_routes`, `provider_login_operations`, `provider_native_generations`, `provider_native_login_renewals`, `provider_usage_producers`, `account_metadata` | Core account registry; the fence is the account generation | 7 |
| `provider_browser_shares`, `provider_browser_share_members`, `provider_browser_share_bindings`, `provider_legacy_browsers`, `browser_placements`, `browser_pending_navigations`, `browser_device_bindings` | Core K3 bindings | 7 |
| `standalone_browsers`, `standalone_browser_operations` | `task` with a K3 binding | 7 |
| `users`, `user_sessions`, `user_devices`, `user_device_refresh_tokens`, `user_api_tokens`, `user_passkeys`, `admin_passkeys`, `external_passkey_ceremonies`, `identities`, `identity_links`, `identity_link_operations`, `oidc_logout_jtis`, `core_security_authority`, `auth_audit_events`, `active_client_leases` | Core auth | 7 |
| `cardea_operations`, `cardea_operation_capacity`, `cardea_v4_intents`, `cardea_v4_logins`, `cardea_v4_proofs` | Core auth | 7 |
| `machines`, `machine_enrollment_tokens` | Core Machine registry | 7 |
| `ci_hosts`, `ci_workers`, `ci_jobs` | `ci`; hosts and workers in Core | 7 |
| `portolan_approvals`, `portolan_audit`, `portolan_outbox`, `portolan_watermark` | `catalog` effects; audit in the Log | 7 |
| `runtime_incidents` | `signal` | 7 |
| `telemetry_binding_journal` | Core | 7 |
| `settings` | Split by key, see below | 6, 7 |
| `_sqlx_migrations` | Ends with the main Store | 9 |

View `session_work`: a table in `views.sqlite3`, Stage 4.

Other durable files: `evals.sqlite` stays a projection (Stage 4 changes its
feed). The code cache stays a cache in Core. The artifacts directory moves into
the CAS (Stage 7). The in-memory request ledger of `external_intake` becomes
`seen_ops` (Stage 7).

## Settings keys

| Keys | Target | Stage |
| --- | --- | --- |
| `session_in_flight_prompts`, `session_steer_reservations`, `session_delivery_hold`, `session_delivery_policy`, `session_held_sends`, `session_queue_paused`, `session_failure_hold`, `session_resource_wait`, `session_uncertain_effect_ack`, `session_owner_turn_lost`, `session_turn_budget`, `session_turn_grants` | `session` turn state | 6 |
| `session_tools`, `session_capabilities`, `session_review_effort`, `session_mcp_default`, `session_mcp_bindings`, `session_config_revert`, `session_subagent_policy`, `session_swarm_policy`, `session_workflow_agent_policy` | `session` configuration | 6 |
| `session_context`, `session_context_carrier`, `session_context_paid_consent`, `session_cleared_native`, `session_cleared_worker`, `session_fork`, `session_continued_from`, `session_spawned_from`, `session_created_by`, `session_handoff_resumed`, `session_subagent_parent`, `session_swarm_identity`, `session_workflow_agent_identity`, `session-create` | `session` lineage | 6 |
| `session_hibernated`, `session_dormant_since`, `session_startup_history`, `session_startup_cleanup` | End: an idle actor needs no memory | 6 |
| `session_provider_auto_update`, `session_provider_update_when_idle`, `session_provider_reload_rollback`, `provider_update_failure` | `session` effects | 6 |
| `session_trashed_with`, `session_sidebar_detached` | `library` | 5 |
| `delegation_task`, `session_sol_delegation`, `session_sol_delegation_delivery` | `call` | 5 |
| `transcript_anchors.calls_since_admission` | View | 4 |
| `session.autoResume.default` | `principal` | 7 |
| `cowboy.permissions`, `cowboy.admin.identities` | Core auth | 7 |

## Hub memory per session (`struct Session`)

| Fields | Target |
| --- | --- |
| `queue`, `drafts`, `deferred_scheduled_drafts`, `steer_reservations`, `reserved_recovery_cmids`, `committed_parked_cmids`, `activating_recovery_drafts` | `session` state |
| `editing`, `editing_token`, `editing_epoch` | `session` state with a wake as time limit |
| `in_flight`, `in_flight_epoch`, `in_flight_dispatch_cmids`, `dispatch_pending`, `durable_handoff_head`, `delivery_hold`, `explicit`, `pending_retired_dispatches`, `active_turn_id`, `active_turn_compacting`, `turn_completion_latched`, `owner_turn_seq`, `owner_turn_absent` | `session` turn state and effect |
| `dispatched_cmids`, `dispatched_origins`, `dispatched_origin_order` | `seen_ops` |
| `pending_echoes`, `pending_echo_order`, `active_echo` | Core ingest lane; matched by effect ID |
| `log`, `cold_tail`, `log_bytes`, `event_count`, `reached_start`, `next_seq`, `unpersisted_min_seq`, `history_boundary`, `restored_last_event_at_ms`, `startup_history_only` | Transcript and K3 live buffer |
| `last_activity`, `last_model_activity`, `usage_evidence`, `compaction_usage`, `restored_context_has_user_message` | View; the facts a rule needs are `session` state |
| `meta`, `mobile_review`, `config_options`, `config_preferences`, `config_previews`, `pending_actions` | `session` state; large option lists as Objects |
| `lineage_pins`, `native_fork_staging`, `handoff_fences`, `clear_pending` | `session` state |
| `runtime_epochs`, `lifecycle_epoch`, `machine_lineage`, `code_incarnation`, `worker_background`, `exit_flags`, `provider_generation_missing` | K3 binding held by `session` |
| `provider_auth_recovery_attempt` | Effect attempt |
| `wakeup_generation`, `pending_wakeup_generation`, `committed_wakeup` | Wake |
| `trash_pending` | Reservation from `library` |

All retire with Stage 6 and are deleted in Stage 9.

## Hub memory for the whole server (`struct HubInner`)

| Fields | Target | Stage |
| --- | --- | --- |
| `sessions`, `reserved_session_ids`, `clear_epochs`, `context_edits`, `config_in_flight`, `restart_interrupted`, `lost_execution` | `session` | 6 |
| `residency_store`, `residency_metrics`, `memory_ceilings` | End | 6 |
| `agent_advance_reservations`, `agent_advance_gates` | Effect of `session` | 6 |
| `order`, `folders`, `workspace_orders`, `folder_tx_in_flight`, `folder_tx_lock`, `purging_draft_folders`, `purged_sidebar_continuations` | `library` | 5 |
| `draft_transfer_locks`, `draft_announcements` | Transfer message; view change | 5, 4 |
| `subagent_start_leases`, `swarm_start_leases` | Effect claims | 7 |
| `provider_update_offers`, `provider_reload_rollbacks`, `automatic_update_failed_sessions` | `plugin` and `session` | 6 |
| `session_experiment_overrides`, `experiment_debug_pins` | `experiment` | 7 |
| `settings`, `rollover_policy_epoch`, `preference_announcements`, `review_default_receipts` | `principal`, `catalog` | 7 |
| `auth_parents`, `admin_cardea_issuer`, `product_permissions` | Core auth | 7 |
| `runtime_restrictions`, `mcp_launch`, `runtime_reconciliation`, `runtime_projection`, `background` | Core Machine registry and K3 | 7 |
| `config_option_filter`, `history_reducer` | Core ingest code without state | 3 |
| `artifacts` | CAS | 7 |
| `tx`, `session_fanout_seq`, `broadcast_last_bytes`, `full_settings_snapshots`, `full_session_list_snapshots`, `sync`, `sync_apply_gate`, `boot_epoch` | Edge fan-out from views; ledger position as version | 4 |
| `store_tx`, `store_acks` | End; the ledger commit is the acknowledgement | 6 |
| `dispatch_tx`, `scheduler_tx` | Effect scheduler and wake driver | 6 |
| `notice_claims` | `seen_ops` | 5 |
| `next_qid`, `next_error_id` | IDs from the operation ID | 6 |

## `StoreWrite` messages

| Messages | Replaced by | Stage |
| --- | --- | --- |
| `AppendEvent` | Core append | 3 |
| `Barrier` | Not needed | 6 |
| `InsertSession`, `DeleteSession`, `UpdateStatus`, `UpdateTitle`, `UpdateCwd`, `SetAgentSessionId`, `ClearAgentSession`, `UpdateConfigOptions`, `UpdateConfigPreferences`, `UpdateMobileReviewState`, `FreezeLineagePrefix`, `ClearEvents` | `session` transitions | 6 |
| `RecordTurnCompletion`, `UpdatePending`, `UpdatePendingInFlight`, `MutateInFlightPrompts` | `session` transitions | 6 |
| `ReloadProvider`, `ReloadProviderWithRollback`, `MarkReloadStopAttempted`, `RollbackProvider` | Effects of `session` | 6 |
| `UpsertWakeup`, `DeleteWakeup` | Wakes | 6 |
| `UpdateWorkspaceOrder`, `UpdateSessionOrder`, `ReplaceSessionFolders`, `UpdateSessionPlacement`, `SetSessionsTrashed` | `library` | 5 |
| `UpdateSessionUsage` | View | 4 |
| `RecordOccurrence`, `RecordSessionError` | `signal` | 7 |
| `PutSetting` | See settings keys | 6, 7 |

## Background loops and tasks in the Controller

Paths are short: `rt/` is `components/server-runtime/src/server/`, `acc/` is
`components/server-accounts/src/server/`, `api/` is
`components/server-agent-api/src/server/`.

| Loop or task | Target | Stage |
| --- | --- | --- |
| Store writer `rt/background_jobs.rs`, `rt/persistence_lifetime.rs`, `rt/persistence_lifetime/` (`claim`, `domain`, `writer`) | End; `HomeWriter` | 6, 9 |
| Dispatch `rt/background_jobs/dispatch.rs`, `rt/send_delivery.rs`, `src/remote_runtime/prompt_tracking.rs` | Effect scheduler | 6 |
| Timers `src/scheduler.rs`, `src/core/hub_wakeup.rs`, edit grace in `rt/client_commands.rs` | Wakes | 6 |
| Startup `rt/startup_restore.rs`, `rt/startup_tasks.rs`, `rt/session_create_replay.rs`, runtime reconciliation, `src/subagent_transcripts.rs` | Recovery of pending messages and effects | 6 |
| `src/core/hub_events.rs`, `src/remote_runtime.rs`, `src/remote_runtime/` (`pump_observation`, `inventory`, `native_admission`, `notice_recovery`, `reset_admission`) | Core ingest lane | 3, 6 |
| `src/core/hub_provider_pins/reload_rollback.rs`, `rt/config_revert.rs`, `rt/session_provider_updates.rs` | Effects of `session` | 6 |
| Context `rt/session_context.rs`, `rt/session_context/` (`cancel`, `fork`, `fork/btw`, `rollover`, `settlement`) | `session` | 6 |
| Memory and residency `rt/memory_reclaim.rs`, `rt/session_reclaim.rs`, `rt/session_maintenance.rs`, `rt/session_maintenance/crashed_workers.rs` | End for Hub memory; worker stop is an effect of `session` | 6 |
| `rt/session_tasks`, session agent advance recovery | `session` | 6 |
| MCP bindings `rt/mcp_bindings.rs`, `rt/mcp_bindings/` (`launch`, `launch/recovery`, `relay`, `relay/renewal`) | K3 bindings in Core | 6 |
| Trash and purge `rt/session_trash.rs`, `rt/native_conversation_gc.rs`, purge sweeper, `rt/session_api/sidebar_detach.rs` | `library` wakes and effects | 5 |
| Managed calls `rt/managed_calls/` (`coordinator`, `coordinator/observation`, `coordinator/signal_risk`, `runner`, `wait_observation`, `approval/durable`, `approval/launch`, `approval/recovery`), `src/core/hub_managed_calls.rs`, `components/store/src/managed_calls/` (`gateway`, `snapshot`), `components/store/src/store/managed_calls/wait_observation.rs`, `repair_call_anchors` | `call` | 5 |
| Delegation `rt/sol_delegation/gate/quota.rs` | `call` and `quota` | 5 |
| Peer notices `rt/peer_notices.rs` and its recovery | Messages | 5 |
| Swarms `rt/swarms.rs`, `rt/swarms/` (`board`, `reconcile`, `spawn`) | `swarm` | 0, 7 |
| Workflows `rt/workflows.rs`, `rt/workflows/` (`reconcile`, `rpc`) | `workflow` | 7 |
| Automations `rt/automations/engine.rs`, `rt/automations/engine/observe.rs` | `automation` | 7 |
| Background commands `rt/background_commands.rs`, `rt/background_commands/reconcile.rs` | `task` | 7 |
| Subagents `rt/subagents.rs`, `rt/subagents/reconcile.rs` | `task` | 7 |
| Execution `rt/execution/recovery.rs`, `rt/execution/sessions.rs`, execution reconciler | Effects with K3 bindings | 7 |
| Workspace `rt/workspace_preparation.rs`, `rt/colocated_preparation.rs`, code holdings | `project` effects | 7 |
| Browsers `acc/standalone_browsers/lifecycle.rs`, `acc/provider_accounts/browser/` (`placement`, `shares`, `viewer`), browser observer | `task` and Core K3 | 7 |
| Account controls `acc/provider_accounts/controls/` (`logout`, `reconcile`), `acc/provider_accounts/revocation.rs` | Core generation and effects | 7 |
| Usage `acc/provider_accounts/usage.rs`, `acc/provider_accounts/usage/` (`portable`, `portable/renewal`, `reset`, `reset/schedule`, `eval_snapshots`), `rt/provider_reset_timer.rs`, `rt/quota_actor.rs`, usage broadcast | `quota` wakes and effects | 0, 7 |
| Usage views `rt/usage_api.rs`, `src/usage.rs`, `src/usage/eval_snapshots.rs`, `rt/cache_metrics_api/heartbeat.rs` | Projection; the heartbeat is an effect of `session` | 4, 7 |
| Login `rt/provider_auth_flow/reconciler.rs`, shared authentication adoption | Core effects | 7 |
| Auth `components/server-auth/` (`product_auth_api`, `product_auth_api/oidc`, `product_auth_api/read_credentials`, `types`), `components/wire/src/machine_auth.rs`, generation retention | Stays in Core | 7 |
| Machine links `rt/machine_connection.rs`, `rt/machine_connection/` (`frames`, `liveness`), `rt/machine_events.rs`, `rt/machine_lanes.rs`, presence sweeper | Stays in Core | 7 |
| Releases `rt/upgrade_api.rs`, component convergence, `components/server/src/ci_train.rs`, `api/ci_worker_routes.rs` | `ci`; activation stays in Core | 7 |
| Plugins `components/server-plugins/` (`plugin_install`, `plugin_uninstall`, `plugin_uninstall/reconcile`, `plugin_uninstall/resolution`), `src/plugin_catalog/watch.rs`, `src/plugin_process.rs`, `src/plugin_process/settled.rs`, `src/provider/mod.rs` | `plugin` effects; processes are K3 | 7 |
| Agents `rt/agents/defaults.rs`, `rt/agents/replace.rs`, agents policy | `agent` | 7 |
| Portolan `src/portolan/mirror.rs`, `src/portolan/mirror/io.rs` | `catalog` effects | 7 |
| Superagent, `rt/local_operator.rs`, `rt/external_intake.rs`, notifications and web push | `session` and `principal` effects | 7 |
| Drafts `rt/draft_documents/trash_routes.rs`, `rt/draft_documents/folder_trash_routes.rs`, `rt/doc_translation/service.rs` | `doc` and `project` | 7 |
| Experiments guardrail watcher | `experiment` wake | 7 |
| Evals `rt/evals/mod.rs`, `rt/evals/projectors.rs`, evals capture, `components/store/src/store/cache_events/collector.rs` | Projection | 4 |
| Agent API jobs `api/agent_api/` (`code_reads`, `code_reads/codex_push`, `code_reads/post_edit_inspect`, `control/apply`, `query/checker`, `sandbox`), `src/agent_mcp.rs`, `src/agent_mcp/binding.rs`, `rt/capability_exposure.rs` | Stays at the edge; a durable result is an effect | 7 |
| Client sockets `rt/client_ws.rs`, `rt/client_commands/open.rs` | Stays at the edge, reads views | 4 |
| Code tools `components/server-code/`, `components/server-code-buffers/`, `src/code_adapter.rs`, `src/code_review/git.rs`, `rt/spec_review/vasco.rs`, `src/workspace_extensions/runtime.rs` | Stays in Core; no durable state | — |
| Telemetry and logs `components/server-telemetry/`, `components/sqlite-observe/`, `src/logs/` (`capture`, `source`), `src/observability.rs`, `src/observability_overview.rs`, `src/performance_query.rs`, `src/ui_logs.rs`, `src/ui_logs/writer.rs`, `rt/signal_digest` | Stays in Core; not session state | — |
| Configuration `src/config/file_buffers.rs`, `src/config/handle.rs` | Stays in Core | — |
| Process start `components/server/src/server.rs`, `components/server-runtime/src/server.rs` | Stays; starts only what is left in this table | 9 |
| Home `components/server-runtime/src/actor_runtime/` (`mod`, `maintenance`), home admission | Stays; it is the new system | — |

Processes on the Machine (`components/machine`, `src/worker.rs`,
`src/supervisor`) are not part of the Controller. They keep their role. The
worker's event buffer becomes the only copy of output between send and commit.

## How this list was made

Tables and settings keys come from the live Store schema. Fields and messages
come from `src/core.rs`. Loops come from a search for task and thread starts in
non-test Controller code, plus the start list in
`components/server/src/server.rs:320-1145`. Stage 2 turns this into a check: a
new table, setting key or loop without a row here fails the structure gate.

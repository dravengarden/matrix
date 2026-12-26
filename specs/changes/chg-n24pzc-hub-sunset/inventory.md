# Inventory: where every part of the legacy server goes

State of `origin/main` at `debd10a42` and of the Workshop main Store on 2026-12-22
(205 tables). "Core" means a Rust Core record in `home.sqlite3`. "Stage" is the
stage in [spec.md](spec.md) that moves the item. The old table itself is
deleted in Stage 11. Where a row says Stage 6 or 7, the rows of Claude sessions
follow in Stage 8.

## Tables left for final removal

These 33 main Store tables have no current writer. Keep the tables and their
rows until the final Store cleanup. Startup still creates the eight CI and
registry tables required by the SQLite copy contract. The account checks keep
reading `swarm_members` until the subagent checks are verified.

- `session_widget_html_stage_begins`, `session_widget_html_stage_chunks`, `session_widget_html_stages`, `session_widget_html_versions`.
- `swarm_members`, `swarm_messages`, `swarm_notices`, `swarm_operations`, `swarm_read_cursors`, `swarm_tasks`, `swarms`.
- `automation_approval_challenges`, `automation_capacity_locks`, `automation_machine_fences`, `automation_notification_deliveries`, `automation_notification_intents`, `automation_operation_receipts`, `automation_revision_bindings`, `automation_revisions`, `automation_run_descendants`, `automation_runs`, `automations`.
- `binding_snapshots`, `ci_hosts`, `ci_jobs`, `ci_workers`, `registry_bundles`, `registry_candidates`, `registry_changes`, `registry_releases`, `registry_revisions`, `session_mutation_receipts`, `turn_cache_backfill_state`.

## Durable tables

| Tables | Target | Stage |
| --- | --- | --- |
| `sessions`, `session_native_conversations`, `session_policy_intents`, `session_active_spec`, `session_experiment_assignments`, `serialized_account_requirements` | `session` state | 7 |
| `events` | Transcript: ledger rows, then sealed Objects | 6 |
| `archived_lineage_events`, `archived_lineage_segments`, `session_lineage_edges` | References to sealed Objects; the edge is `session` state | 6, 7 |
| `session_turn_completions`, `prompt_dispatches`, `pi_dispatch_reservations` | Turn state and effect outcomes of `session` | 7 |
| `session_mutation_receipts`, `session_duplicate_receipts`, `agent_api_operations` | `session` state (seen commands) and ledger receipts; API receipts keep digest and result | 7, 10 |
| `scheduled_wakeups` | Wakes of `session` | 7 |
| `session_agents`, `session_agent_segments`, `session_agent_advances` | Session state and legacy advance journal. Startup holds only sessions with unfinished advances | 7 |
| `provider_session_transitions`, `provider_session_transition_commits`, `provider_session_transition_stops` | Effects of `session` | 7 |
| `session_worker_task_observations`, `task_acknowledgements` | `task` actor; acknowledgement in `principal` | 9, 10 |
| `session_widgets`, `session_widget_clears`, `session_widget_interactions`, `session_widget_html_versions`, `session_widget_html_stages`, `session_widget_html_stage_begins`, `session_widget_html_stage_chunks` | `doc` actors and Objects; index in `session` | 7 |
| `session_doc_snapshots`, `session_pinned_docs` | Objects; list in `session` or `project` | 7 |
| `transcript_anchors` | Core record beside the transcript; the reducer reads it at start | 6 |
| `session_folders`, `workspace_item_order`, `folder_trash_only_receipts`, `draft_workspace_folder_imports` | `library`; the import record ends | 7 |
| `native_conversation_purges`, `worktree_deletions` | Effects of the purge operation in `library` | 7 |
| `managed_agent_calls`, `managed_call_approvals`, `managed_call_approval_revisions`, `managed_call_notices`, `managed_review_inputs`, `managed_review_sources`, `approval_notices` | `call`; inputs as Objects; the delivery state of a notice is `session` state | 9 |
| `peer_notices`, `peer_watches` | Messages; the watch and the delivery state of a notice are `session` state | 9 |
| `capacity_waiters` | Messages to `quota` | 10 |
| `swarms`, `swarm_members`, `swarm_messages`, `swarm_notices`, `swarm_operations`, `swarm_read_cursors`, `swarm_tasks` | `swarm` | 10 |
| `workflows`, `workflow_agents`, `workflow_events`, `workflow_notices`, `workflow_rpc_receipts` | `workflow`; the delivery state of a notice is `session` state | 9 |
| `automations`, `automation_revisions`, `automation_revision_bindings`, `automation_runs`, `automation_run_descendants`, `automation_operation_receipts`, `automation_approval_challenges`, `automation_capacity_locks`, `automation_machine_fences`, `automation_notification_intents`, `automation_notification_deliveries` | Replaced by the Pack `automation`. No code writes them; the import at a start still reads them. No rows on Workshop. Owner: the accounts track | 10 |
| `automation_notification_prefs` | With the push subscriptions, see "Push subscriptions" in [spec.md](spec.md). Written today, no rows on Workshop | 10 |
| `background_commands`, `background_command_notices` | `task`; the delivery state of a notice is `session` state | 9 |
| `subagent_sessions`, `subagent_turns`, `subagent_notices` | `task`, with calls; the delivery state of a notice is `session` state | 9 |
| `subagent_events` | Second timeline in the transcript of the parent; nearly all rows are from Claude | 6, 8 |
| `policy_profiles`, `skills`, `mcp_servers`, `routes` | `catalog`, in one step with `agents` | 10 |
| `providers`, `models`, `offerings`, `custom_endpoints` | `catalog`, after accounts | 10 |
| `entitlements` | Accounts | 10 |
| `subagent_definitions` | `session` state of the parent | 9 |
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
| `quota_pools`, `quota_observation_pools`, `passive_spend_ledger`, `provider_account_controls`, `provider_account_restores`, `provider_account_unobserved_files`, `provider_account_agent_stops`, `provider_account_stops`, `provider_account_reset_schedules`, `scheduled_provider_actions`, `provider_action_logs` | `quota` state, wakes and effects | 10 |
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
| `session_draft_transfers` | `session`, its answers to draft transfers; new for the library | 8 |
| `session_births` | What the actor of a new session gets, until it has it; ends with the main Store | 11 |
| `session_purges` | Proof that a missing session was purged; ends with the main Store | 11 |
| `library_moved` | The mark of switch B: refuses writes to the old rows of the library; ends with the main Store | 11 |
| `session_work_leases` | `session`, as its leases; new for the runs of automations | 9 |

View `session_work`: ends in Stage 9. Until then the table of work leases is one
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
| `project-placement.json` | Core record beside the Machine registry | 10 |
| `plugins/live/<id>/state/db.sqlite` | Stays: private store of one Plugin. Its `core_passkeys` rows become Core auth records | 10 |
| `machine-plugins.json`, `plugin-hosts.json`, `telemetry-plugin.json`, `retired-providers` | Stay Core files, not moved with the journal. The desired set for Studio must not change | 10 |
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
| `session_in_flight_prompts`, `session_steer_reservations`, `session_delivery_hold`, `session_delivery_policy`, `session_held_sends`, `session_queue_paused`, `session_pause_reason`, `session_failure_hold`, `session_stop_asked`, `session_timer_restart`, `session_cancelled_prompts`, `session_removed_prompts`, `session_resource_wait`, `session_uncertain_effect_ack`, `session_owner_turn_lost`, `session_turn_budget`, `session_turn_grants`, `session_pending_undelivered_notices`, `session_output_pause`, `session_waiting_moves`, `session_waiting_deletion` | `session` turn state | 7 |
| `session_tools`, `session_capabilities`, `session_review_effort`, `session_mcp_default`, `session_mcp_bindings`, `session_config_revert`, `session_subagent_policy`, `session_swarm_policy`, `session_workflow_agent_policy`, `session_context_rollover` | `session` configuration | 7 |
| `session_context`, `session_context_carrier`, `session_context_paid_consent`, `session_cleared_native`, `session_cleared_worker`, `session_fork`, `session_continued_from`, `session_spawned_from`, `session_created_by`, `session_handoff_resumed`, `session_subagent_parent`, `session_swarm_identity`, `session_workflow_agent_identity`, `session_trigger` | `session` lineage | 7 |
| `session_hibernated`, `session_dormant_since`, `session_startup_history`, `session_startup_cleanup` | `session` state while the worker is stopped or its start failed | 7 |
| `session_provider_auto_update`, `session_provider_update_when_idle`, `session_provider_reload_rollback`, `provider_update_failure`, `session_provider_auth_recovery` | `session` effects | 7 |
| `session_trashed_with` | `library` | 7 |
| `person_trash` | `library` evidence of a personal move to Trash | 7 |
| `session_trash_kept` | `library` | 7 |
| `session_sidebar_detached` | `session` lineage | 7 |
| `delegation_task`, `session_sol_delegation`, `session_sol_delegation_delivery`, `session_sol_delegation_refusals` | `call` | 9 |
| `transcript_anchors.calls_since_admission` | Ends when the anchors move | 6 |
| `agent_tools`, `agent_review_effort`, `agent_turn_budget` | `agent` | 10 |
| `cowboy.permissions`, `cowboy.admin.identities`, `cowboy.registration`, `cowboy.session_limits` | Core auth | 10 |
| `unavailable_domain` | Ends with the move of the holds and the Machines: what the owner was told while their store is in doubt, which no ledger may keep | 10 |
| `machine_maintenance` | Core Machine record | 10 |
| `provider_account_logout` | Core account record and its effect | 10 |

Not constants, but keys of the same table:

| Keys | What they are | Target | Stage |
| --- | --- | --- | --- |
| `session-create:<digest>` | Receipts of created sessions (`store/creation_receipts.rs`). A repeated request gets the first answer instead of a second session, and pending ones are finished after a restart | `session`, seen commands | 7 |
| `transcript_ledger:in_use`, `transcript_ledger:session:<id>`, `transcript_ledger:clear:<id>`, `notification_ledger:in_use` | Notes that the ledger has the data, for a start without it, and that it has yet to clear a session | End with the main Store | 11 |
| `session_ledger:session:<id>` | Mark of a session that an actor has, or may have (`store/session_marks.rs`). A start does not restore the rows of such a session | End with the main Store | 11 |
| `reset_schedules:restore` | The restore that scheduled resets have dealt with | `quota` | 10 |
| `session.autoResume.default` | Retired | Not imported | — |

## Hub memory per session (`struct Session`)

| Fields | Target |
| --- | --- |
| `queue`, `drafts`, `deferred_scheduled_drafts`, `steer_reservations`, `reserved_recovery_cmids`, `committed_parked_cmids`, `activating_recovery_drafts` | `session` state |
| `editing`, `editing_token`, `editing_epoch` | `session` state with a wake as time limit |
| `in_flight`, `in_flight_epoch`, `in_flight_dispatch_cmids`, `dispatch_pending`, `durable_handoff_head`, `delivery_hold`, `pause_needs_person`, `explicit`, `pending_retired_dispatches`, `active_turn_id`, `active_turn_compacting`, `turn_completion_latched`, `owner_turn_seq`, `owner_turn_absent` | `session` turn state and effect |
| `dispatched_cmids`, `dispatched_origins`, `dispatched_origin_order` | `seen_ops` |
| `sent_by_hand` | Memory of this process for the crash-loop brake: which rows a signed-in person sent. The `session` actor keeps it with the item |
| `pending_echoes`, `pending_echo_order`, `active_echo` | Core ingest lane; matched by effect ID |
| `log`, `cold_tail`, `history_unavailable`, `output_pause`, `log_bytes`, `event_count`, `reached_start`, `next_seq`, `unpersisted_min_seq`, `history_boundary`, `restored_last_event_at_ms`, `startup_history_only` | Transcript and K3 live buffer |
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
| `sessions`, `reserved_session_ids`, `clear_epochs`, `context_edits`, `config_in_flight`, `restart_interrupted`, `lost_execution`, `lost_drafts`, `left_handoffs` | `session` | 7 |
| `residency_store`, `residency_metrics`, `memory_ceilings` | Committed state in memory; the residency loader ends | 7 |
| `moved` | Not needed: the ledger position and hold of a moved session, which the `session` actor reads itself | 7 |
| `agent_advance_reservations`, `agent_advance_gates` | Effect of `session` | 7 |
| `order`, `folders`, `until_restart`, `workspace_orders`, `folder_tx_in_flight`, `folder_tx_lock`, `purging_draft_folders`, `purged_sidebar_continuations` | `library` | 7 |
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
| `actor_prompts` | Ends with the dispatcher: the handler of the session lane sends itself | 8 |
| `actor_sessions` | Ends with the Hub: what it shows of a session whose actor decides, and the way its reports take to that actor | 8 |
| `dispatch_places` | Limit of the session lane alone, when the dispatcher is gone | 8 |
| `notice_claims` | Delivery state in `session` | 9 |
| `stored_queues` | Not needed in `session`: one commit has the rows and the effect that sends | 7 |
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
| `workspace_preparations`, `project_placement` | Effect of `session`; Core record beside the Machine registry | 7, 10 |
| `automations`, `swarms` | Ways to the Packs `automation` and `swarm`, which have moved | 10 |
| `extensions` (`memory`, `bindings`, `launches`, `mcp`) | K3 bindings and launch cache in Core; the Zion relay stays there | 10 |
| `accounts`, `provider_auth`, `provider_auth_executors`, `usage` | Core account records and send gate; `quota` | 10 |
| `plugins`, `plugin_storage`, `plugin_catalog`, `provider_catalog`, `plugin_lifecycle_fences`, `telemetry_resolution_plans`, `telemetry_recovery_plans`, `telemetry_binding_plans`, `telemetry_binding_fence`, `telemetry_writer_admission` | `plugin`, `catalog`; fences become the actor's own state | 10 |
| `desired_machine_components`, `desired_machine_plugins`, `component_convergence`, `convergence_freeze` | Stay in Core. Input to the Claude check | — |
| `runtime_router`, `machine_control`, `machine_snapshots`, `supervisor`, `colocated_machines`, `runtime_health`, `capacity_runtime` | Stay in Core: Machine links and live capacity | — |
| `notifications`, `web_push` | Core delivery of `principal` effects | 10 |
| `product_authentication`, `oidc_transactions`, `oidc_native_handoffs`, `device_authorizations`, `device_access` | Stay in Core auth | — |
| `agent_api`, `zed_adapter_socket`, `web_root`, `web_roots`, `code`, `code_buffers`, `code_navigation_admission`, `observability`, `observability_cache`, `performance_reader`, `frontend_performance_store`, `logs_dir`, `ui_logs`, `evals`, `upgrade_overview_cache` | Stay at the edge; no product state | — |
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
| `Moved` | Not needed: it marks the rows of one worker event while the Hub still writes them for a moved session; the `session` actor commits them itself | 7 |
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
| Automations `rt/automations/engine.rs`, `rt/automations/engine/observe.rs` (owner: the accounts track) | `automation` | 10 |
| Background commands `rt/background_commands.rs`, `rt/background_commands/reconcile.rs` | `task` | 9 |
| Subagents `rt/subagents.rs`, `rt/subagents/reconcile.rs` | `task` | 9 |
| Execution `rt/execution/recovery.rs`, `rt/execution/sessions.rs`, execution reconciler | Effects with K3 bindings | 9 |
| Workspace `rt/workspace_preparation.rs`, `rt/colocated_preparation.rs`, code holdings | Effects of `session` | 7 |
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
| Telemetry and logs `components/server-telemetry/`, `components/sqlite-observe/`, `src/logs/` (`capture`, `source`), `src/observability.rs`, `src/observability_overview.rs`, `src/performance_query.rs`, `src/ui_logs.rs`, `src/vela.rs`, `rt/signal_digest` | Stays in Core; not session state | — |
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
| Plugins | `plugin_install_operations`, `plugin_uninstall_operations` and their resolutions; `machine-plugins.json`, `plugin-hosts.json` | 1616, 20 | Design in [domains.md](domains.md#plugins). The code |
| Projects | `project-placement.json`, `workspace_preparations`, placement and defaults | 1 file | Design in [domains.md](domains.md#projects). The code |
| Agent API receipts | `agent_api_operations` | 4930 | Design in [domains.md](domains.md#agent-api-receipts): rows of the parent session. The code |
| Subagents | `subagent_sessions`, `subagent_turns`, `subagent_notices`, `subagent_events` | 77k events | Design in [domains.md](domains.md#subagents). The code |
| Experiments | `experiments` and four tables | 3 | Design in [domains.md](domains.md#experiments). The code |
| Widgets and pinned documents | `session_widgets` and six tables, `session_doc_snapshots`, `session_pinned_docs` | 12, 60, 46 | Pinned documents are in the ledger (`principal`) since 2026-12-24. Widgets move all at once by a command, after the last session |
| Incidents | `runtime_incidents` | 7729 | In the ledger (12) since 2026-12-24 |
| Task acknowledgements | `task_acknowledgements` | 9 | Built in `principal`, not in use. Needs a reader of `ACKNOWLEDGEMENTS` first |
| Notification outbox | `notification_intents` | 900 a week | The deliveries are in the ledger since 2026-12-24. Of the outbox: its writers are the event batch and calls. It ends with them and is nobody's step yet |
| Push subscriptions | `web_push_subscriptions`, capabilities | 0 | A Core table. The sign-in session owns a subscription, so with auth |
| Cache facts | `session_cache_events`, `turn_cache_facts`, `turn_cache_backfill_state` | 73k, 17k, 1 | Projection from the transcript exists for `turn_cache_facts` (transcript reader). `session_cache_events` is written to `evals.sqlite`, and the backfill state ended |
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
| CLI `machine-enroll`, `machine-revoke`, `store-copy` in `components/cli/src/cli.rs` | Open the main Store; the first two do not migrate it | The first two with the Machine registry; the last one ends |

### Reads inside the Controller that go stale without an error

A moved domain leaves its table behind. A query that still joins it gets an
answer, only the wrong one. These exist today:

| Query | Reads | Effect |
| --- | --- | --- |
| `store/eval_sources/events.rs`, `pre_delete.rs` | `events` and the rows of a session that is deleted | A moved session gives Evals nothing. The transcript reader provides it. All other sources ask the domain that owns the rows, so whoever moves a domain changes its reader in the same file |
| The model audit, `cache-telemetry.ts` | `events`, to see that no turn lacks its cache facts | With the Controller and Home specified, the audit uses `moved-events` and `cache-facts`. Without them, completeness is unknown for moved sessions |

`swarm_members` looks like such a table and is not. It is read in `child_capacity.rs`,
`provider_accounts/revocation/completion.rs` and `session_metadata.rs`. No code
writes it any more, and nothing is missing: a Swarm worker starts as a subagent
and is in `subagent_sessions`, which each of these queries reads as well. They
must not ask the ledger, or a worker counts twice. The dead branches go with the
table.

## Accounts, auth and Machines: writers and readers

Every SQL statement outside tests that names one of these tables, at `0d06be085`,
from a text search. Paths are under `components/store/src/store/` without `.rs`;
`PG` is `components/store/src/store.rs`, the PostgreSQL twin of `sqlite`. A
writer of `provider_account_registries` or `machines` is often only a lock
(`SET revision=revision`). `serialized_account_requirements` moves with
`sessions` and is listed because it names accounts.

| Table | Writers | Readers |
| --- | --- | --- |
| `provider_accounts` | provider_accounts/identities/mod:328 369, supply/extensions:451 548 | agents/replacement:45, agents/stable:66, p10_management/grants:192, provider_accounts/identities/mod:68, provider_accounts/identities/pools:26 35 55, supply/extensions:458 719 735 |
| `provider_account_registries` | agents/replacement:127, background_commands/queries:276, child_capacity:151 197, portolan:172, provider_accounts:527 603, provider_accounts/browser_placements:154, provider_accounts/browser_share_resets:28 88 114, provider_accounts/browser_shares:704 743 773 841, provider_accounts/grants:143 231 263 320, provider_accounts/legacy_cleanup:56 73, provider_accounts/logins:161 215 245 409, provider_accounts/logins/control_logout:103, provider_accounts/logins/dispatch:44, provider_accounts/logins/native_admission:801, provider_accounts/logins/native_binding:23 59, provider_accounts/logins/native_logout:102, provider_accounts/logins/renewals:192, provider_accounts/portable:12 24, provider_accounts/portable/sign_in:131 171 282, provider_accounts/revocation/account_removals:123, provider_accounts/revocation/browser_revocations:48, provider_accounts/revocation/completion:17, provider_accounts/revocation/grant_admission:97, provider_accounts/revocation/login_stops:52, provider_accounts/revocation/remote_wipes:50, provider_accounts/revocation/stops:140 267, supply/extensions:879 888 | admission_shadow:480, agents:296 323 327, agents/replacement:44, background_commands/queries:289, card_reads:118 120, child_capacity:161 207, p10_management/ceilings:154, p10_management/grants:166, provider_accounts:460 535, provider_accounts/browser_placements:159, provider_accounts/browser_share_resets:97, provider_accounts/browser_shares:712 792, provider_accounts/grants:159 250 330, provider_accounts/identities/mod:189 195 290 294, provider_accounts/identities/overlay:80, provider_accounts/legacy_cleanup:60, provider_accounts/logins:188 421, provider_accounts/logins/control_logout:146, provider_accounts/logins/dispatch:52, provider_accounts/logins/native_admission:841 950, provider_accounts/logins/native_binding:42, provider_accounts/logins/native_logout:140, provider_accounts/portable:71 106 375 446, provider_accounts/portable/sign_in:134 285, provider_accounts/revocation/account_removals:165, provider_accounts/revocation/browser_revocations:62, provider_accounts/revocation/completion:27, provider_accounts/revocation/discovery:140, provider_accounts/revocation/grant_admission:110, provider_accounts/revocation/login_stops:75, provider_accounts/revocation/remote_wipes:73, provider_accounts/revocation/stops:149 303, reader_floor:191, supply:253 255 1122, supply/extensions:775 777 834 836 |
| `provider_account_grants` | provider_accounts:616 624, provider_accounts/grants:265 341 | provider_accounts:568, provider_accounts/grants:152 184 234 322, provider_accounts/revocation/completion:40, provider_accounts/revocation/grant_admission:105, provider_accounts/revocation/remote_wipes:64 |
| `provider_account_fences` | account_controls:210 386 413 | account_controls:370 |
| `provider_account_operations` | provider_accounts:606, provider_accounts/browser_placements:122 303, provider_accounts/browser_shares:746 852, provider_accounts/portable:514 563, provider_accounts/revocation/account_removals:177, provider_accounts/revocation/agent_stops:252, provider_accounts/revocation/browser_revocations:72 76, provider_accounts/revocation/completion:101, provider_accounts/revocation/grant_admission:139, provider_accounts/revocation/login_stops:88, provider_accounts/revocation/remote_wipes:86 | provider_accounts:483 502 529, provider_accounts/browser_placements:82 109, provider_accounts/browser_shares:706, provider_accounts/logins/native_logout:133, provider_accounts/portable:101, provider_accounts/revocation/account_removals:126, provider_accounts/revocation/browser_revocations:51, provider_accounts/revocation/completion:20, provider_accounts/revocation/discovery:62 101 139, provider_accounts/revocation/grant_admission:100, provider_accounts/revocation/login_stops:55, provider_accounts/revocation/remote_wipes:53, provider_accounts/revocation/stops:143 296, session_agents/advance:67 155 |
| `provider_grant_routes` | provider_accounts/grants:344 | provider_accounts/grants:96 |
| `provider_login_operations` | provider_accounts:615 623, provider_accounts/logins:194 225 252 440, provider_accounts/logins/control_logout:159, provider_accounts/logins/dispatch:70, provider_accounts/logins/native_binding:62, provider_accounts/logins/native_logout:154, provider_accounts/portable/sign_in:165 304 | PG:6191, provider_accounts:566, provider_accounts/logins:123 164 217 247 299 327 412, provider_accounts/logins/control_logout:33 109, provider_accounts/logins/discovery:19, provider_accounts/logins/dispatch:47, provider_accounts/logins/native_admission:104 115 824 948, provider_accounts/logins/native_binding:26, provider_accounts/logins/native_logout:105, provider_accounts/logins/native_selection:126 208, provider_accounts/logins/renewals:217, provider_accounts/portable/sign_in:31 106, provider_accounts/revocation/account_removals:144, provider_accounts/revocation/completion:34, provider_accounts/revocation/grant_admission:124, provider_accounts/revocation/login_stops:66, sqlite:5066 |
| `provider_native_generations` | provider_accounts/logins:434 | account_controls:433, auth_generation_retention:57, provider_accounts/browser_placements:284, provider_accounts/logins/discovery:18, provider_accounts/logins/dispatch:58, provider_accounts/logins/native_admission:827 949, provider_accounts/logins/native_binding:32, provider_accounts/logins/native_selection:91 209, provider_accounts/logins/renewals:201, provider_accounts/portable:472, provider_accounts/portable/sign_in:104 174 298 |
| `provider_native_login_renewals` | provider_accounts/logins/native_binding:66, provider_accounts/logins/renewals:244 289 333 | provider_accounts/logins/renewals:79 132 227 |
| `provider_usage_producers` | sqlite:5651, usage_ingest:123 | PG:7797 8046, sqlite:1032 1061 |
| `account_metadata` | agents:342, provider_accounts:559, supply/extensions:897 | p10_management/grants:177 391, provider_accounts/identities/mod:67, reader_floor:191, supply:426 504 1028, supply/extensions:798 849 956 |
| `entitlements` | provider_accounts/identities/mod:360, supply/extensions:514 | agents/replacement:45, agents/stable:66, p10_management/grants:193, provider_accounts/identities/mod:69 358, provider_accounts/identities/pools:27 54, supply/extensions:500 719 735 |
| `quota_pools` | provider_accounts/identities/mod:366, provider_accounts/identities/pools:25, supply/extensions:539 | provider_accounts/identities/mod:74 364, provider_accounts/identities/pools:34 53, supply/extensions:530 |
| `quota_observation_pools` | provider_accounts/identities/pools:33 | provider_accounts/identities/pools:52 |
| `passive_spend_ledger` | supply:1260, supply/extensions:1019 | supply/extensions:1044 1075 1095 |
| `provider_account_controls` | account_controls:179 | account_controls:232 243 281 293, background_commands/queries:305, child_capacity:174 220, provider_accounts/portable:139 |
| `provider_account_agent_stops` | provider_accounts/revocation/agent_stops:49 254, provider_accounts/revocation/stops:321 | provider_accounts/revocation/agent_stops:57 79 178, provider_accounts/revocation/stops:270 324 |
| `provider_account_stops` | provider_accounts/revocation/agent_stops:61 253, provider_accounts/revocation/stops:327 | provider_accounts/revocation/agent_stops:174, provider_accounts/revocation/stops:182 278 |
| `provider_account_reset_schedules` | account_reset_schedules:171 242 263 284 | account_reset_schedules:197 209 224 |
| `scheduled_provider_actions` | PG:3131 3177 3273 3287, provider_accounts/legacy_cleanup:134, sqlite:1881 1929 2024 2038 | PG:3151, sqlite:1903 |
| `provider_action_logs` | PG:3212, provider_accounts/legacy_cleanup:141, sqlite:1964 | PG:3247 6572 6725, provider_action_reads:23, sqlite:1999 5495 |
| `specialized_tool_grants` | supply:1045 1068 1190 1253 1285, supply/extensions:966 | supply:1077 1091 1124 1215, supply/extensions:932 |
| `specialized_tool_holds` | supply:1183 1251 1275 1283 | supply:1212 1297 |
| `p10_management_profiles` | p10_management/profiles:270 | card_reads:232, p10_management/profiles:103 134 138 164 167 207 227 320 399 414 591 597 695 764 780 813 816 833 836, portolan:291 294 |
| `p10_profile_bindings` | p10_management/profiles:453 | p10_management/profiles:123 427 502 596 726 917 944 974 991 |
| `p10_account_grants` | p10_management/grants:272 476 | p10_management/grants:297 318 345 390 458 488 |
| `p10_admission_freezes` | admission_ledger:308 324 376 443 | admission_ledger:94 297 340 386 425 457 475 492 511 935, p10_management/metrics:230 329 337 |
| `p10_admission_records` | admission_ledger:562, admission_ledger/atomic:356 | admission_ledger:597 619 646 945 968, admission_ledger/atomic:391 441, p10_management/metrics:321 |
| `p10_reservation_ledger` | admission_ledger:148 760 | admission_ledger:109 119 133 174 285 366 740 777 798 827 852 908 949 953 958 964, admission_ledger/atomic:460, card_reads:233, p10_management/metrics:279 308 |
| `provider_browser_shares` | provider_accounts:598, provider_accounts/browser_share_resets:61 103, provider_accounts/browser_shares:729 731 859, provider_accounts/legacy_cleanup:82 | provider_accounts/browser_share_resets:130, provider_accounts/browser_shares:629 843 879 |
| `provider_browser_share_members` | provider_accounts:600, provider_accounts/browser_share_resets:106 109, provider_accounts/browser_shares:728 739, provider_accounts/legacy_cleanup:90 | provider_accounts:598, provider_accounts/browser_shares:660, provider_accounts/legacy_cleanup:47 83 |
| `provider_browser_share_bindings` | provider_accounts/browser_shares:645 647 652 861 | provider_accounts/browser_shares:637 |
| `provider_legacy_browsers` | provider_accounts/legacy_cleanup:96 | provider_accounts/legacy_cleanup:48 |
| `browser_placements` | provider_accounts/browser_placements:78 105 190 204 301, provider_accounts/browser_shares:850, provider_accounts/revocation/browser_revocations:74 | provider_accounts:572, provider_accounts/browser_placements:222 245 259, provider_accounts/browser_share_resets:95, provider_accounts/browser_shares:717 785 856 |
| `browser_pending_navigations` | provider_accounts/browser_pending_navigations:53 76 97, provider_accounts/browser_placements:305, provider_accounts/browser_shares:854, provider_accounts/revocation/browser_revocations:78 | provider_accounts/browser_pending_navigations:116 160 187 194, provider_accounts/browser_share_resets:41 |
| `browser_device_bindings` | browser_devices:45 51 | browser_devices:18 |
| `users` | PG:3748 3816 3876 3889 5336 5405 5486 5579 5595, sqlite:2358 2427 2496 2508 2567 3578 3809 4122 4191 4279 4373 4389 | PG:2748 3772 3785 3797 4815 5034 5382, portolan:649 654, restore:259, sqlite:2382 2395 2407 4168, sqlite/startup:152 |
| `user_sessions` | PG:2755 2771 2810 2836 3826 3901 3959 3998 4045 4105 4214 4761 4823 4867 4881, passkey_step_up:18 31, sqlite:2438 2520 2574 2596 2650 2671 2737 2784 2833 2891 3000 3528 3590 3635 3653 | PG:2790 2812 3947 3983 3991 4021 4085 4096 4187 4201, portolan:649 654, sqlite:2616 2637 2721 2768 2777 2809 2871 2882 2975 2988 |
| `user_devices` | PG:3840 4998 5058 5160 5198 5207 5239 5265, sqlite:2453 3774 3833 3934 3974 3985 4021 4051 | PG:3850 5041 5088 5115 5250, cardea_operations:80, sqlite:2464 3816 3863 3890 4032 |
| `user_device_refresh_tokens` | PG:349 3848 5140 5218 5248, sqlite:38 2462 3915 3997 4030 | PG:5104, sqlite:3879 |
| `user_api_tokens` | PG:3832 3864 4900 4961 4974, sqlite:2444 2479 3671 3733 3751 | PG:4930 4945, sqlite:3702 3717 |
| `user_passkeys` | PG:5298 5320 5359, sqlite:4086 4106 4146 | c/store/src/core_passkeys:296, PG:5284 5328 5381 5414 5618, sqlite:4069 4114 4167 4200 4413 |
| `admin_passkeys` | PG:5517 5536 5553, sqlite:4311 4332 4349 | c/store/src/core_passkeys:297, PG:5503 5569 5625, sqlite:4294 4364 4420 |
| `external_passkey_ceremonies` | c/store/src/core_passkeys:204 209 225 230 333, PG:5437 5438, sqlite:4226 4232 | c/store/src/core_passkeys:259 272 298, PG:5464 5634, sqlite:4258 4427 |
| `identities` | agents/replacement:132, provider_accounts/identities/mod:354, provider_accounts/identities/overlay:121 153, supply/extensions:483 | agents/replacement:45, agents/stable:66, provider_accounts/identities/mod:71 352, provider_accounts/identities/overlay:136, provider_accounts/identities/pools:28, supply/extensions:470 |
| `identity_links` | provider_accounts/identities/overlay:115 118 135 | provider_accounts/identities/mod:73, provider_accounts/identities/overlay:112 |
| `identity_link_operations` | provider_accounts/identities/overlay:122 147 | provider_accounts/identities/overlay:85 |
| `oidc_logout_jtis` | PG:4163 4169, sqlite:2951 2957 | — |
| `core_security_authority` | core_security:186 223 | copy:727, core_security:47 |
| `auth_audit_events` | PG:4117 4229 4274 4711, sqlite:2907 3019 3069 3478 | — |
| `active_client_leases` | PG:378 391 3981 4083 4185 4306 4344 4494 4551 4589 4666, sqlite:62 2766 2870 2973 3095 3131 3274 3327 3363 3435 | PG:4327 4369 4400 4459 4524 4608 4686 4735, sqlite:3115 3155 3185 3239 3301 3381 3454 3503 |
| `cardea_operations` | cardea_operations:92 97 103 106 | cardea_operations:83 86 |
| `cardea_operation_capacity` | cardea_operations:90 | — |
| `cardea_v4_intents` | cardea_v4:87 97 115 129 143 | cardea_v4:74 |
| `cardea_v4_logins` | cardea_v4:36 | — |
| `cardea_v4_proofs` | cardea_v4:61 65 | — |
| `machines` | PG:2686 2916 2977 3036 3069 3093 3114, plugin_operations:575 594, policy_profiles/fence:365, provider_accounts/grants:146 242, provider_accounts/logins:182, provider_accounts/logins/dispatch:62, provider_accounts/logins/native_admission:835, provider_accounts/logins/native_binding:36, provider_accounts/logins/native_logout:145, provider_accounts/portable/sign_in:89, provider_accounts/revocation/account_removals:171, provider_accounts/revocation/browser_revocations:67, provider_accounts/revocation/login_stops:80, provider_accounts/revocation/remote_wipes:78, provider_accounts/revocation/stops:154 308, sqlite:1811, sqlite/machine_status:12 37 56 82 133 177 | PG:2623 2888 2899 2940 3010, card_reads:100 102, eval_sources/context:107 133, p10_management/ceilings:189 195, policy_profiles/fence:367, provider_accounts/browser_pending_navigations:134 162, provider_accounts/browser_share_resets:43, provider_accounts/grants:149 245, provider_accounts/logins:185, provider_accounts/logins/dispatch:65, provider_accounts/logins/native_admission:838 951, provider_accounts/logins/native_binding:39, provider_accounts/logins/native_logout:148, provider_accounts/portable:508 558, provider_accounts/portable/sign_in:52, provider_accounts/revocation/account_removals:159, provider_accounts/revocation/login_stops:83, provider_accounts/revocation/remote_wipes:81, provider_accounts/revocation/stops:157 311, sqlite:1725 1780 1794 1832 1864 5635, usage_ingest:101 |
| `machine_enrollment_tokens` | PG:2641 2675 2723 2989, sqlite:1747 1768, sqlite/machine_status:120 191 | — |
| `provider_usage_events` | PG:7460 8221, sqlite:657 5836 | PG:6375 6422 6446 6490 6789 6792 6819 7711 7742 7769 7823 7847 7888 7949 8048, eval_sources/requests:99 123, sqlite:741 763 5546 5560 5584 |
| `usage_execution_machines` | usage_execution:39 42 | usage_execution:32 |
| `capacity_waiters` | PG:401 3990 4096 4201 4316 4360 4420 4488 4622 4700, sqlite:71 2776 2882 2988 3104 3146 3203 3268 3395 3467 | PG:4442 4456 4606 4684, sqlite:3224 3237 3379 3452 |
| `serialized_account_requirements` | serialized_requirements:51 77 | serialized_requirements:58 |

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

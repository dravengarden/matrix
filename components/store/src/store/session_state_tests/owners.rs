// State parts: 1 transfer and shared guards, 2 details, 3 binding,
// 4 delivery, 5 views, 6 cleanup. A part owns review of each use,
// including false positives and indirect calls in other components.
// Review changed sites before accepting a different signature.
pub(super) const PREFIXES: &str = "
4 D01 delegation_task:
2 D02 session_capabilities:
2 D03 session_config_revert:
2 D04 session_context_carrier:
2 D05 session_context_paid_consent:
2 D06 session_context_rollover:
2 D07 session_continued_from:
4 D08 session_created_by:
4 D09 session_delivery_policy:
2 D10 session_handoff_resumed:
4 D11 session_in_flight_prompts:
2 D12 session_mcp_default:
2 D13 session_owner_turn_lost:
3 D14 session_provider_auto_update:
2 D15 session_review_effort:
2 D16 session_sidebar_detached:
4 D17 session_sol_delegation_delivery:
4 D18 session_sol_delegation:
4 D19 session_sol_delegation_refusals:
2 D20 session_spawned_from:
2 D21 session_startup_history:
2 D22 session_subagent_parent:
2 D23 session_subagent_policy:
2 D24 session_swarm_identity:
2 D25 session_swarm_policy:
2 D26 session_tools:
2 D27 session_trigger:
2 D28 session_turn_budget:
4 D29 session_turn_grants:
3 D30 session_uncertain_effect_ack:
2 D31 session_workflow_agent_identity:
2 D32 session_workflow_agent_policy:
3 B01 session_cleared_native:
3 B02 session_provider_reload_rollback:
3 B03 session_provider_auth_recovery:
3 B04 session_provider_update_when_idle:
3 B05 session_mcp_bindings:
2 receipt session_context:
2 receipt session_fork:
";

// Part, repository path, site count and ordered checksum.
pub(super) const FILES: &str = "
1 components/app-shell/mod.ts 1 a951b6c063126f6b
1 components/cli/src/cli/model_audit/events.rs 1 f321ef4faa655d8e
1 components/cli/src/cli/transcript_check.rs 1 6f2fbd6352ac3b35
1 components/cli/src/machine_install.rs 1 58e06abad4e5d888
1 components/cli/src/product_cli.rs 3 2308327087e9c631
1 components/integration-tests/src/server/telemetry_binding/surface_signed.rs 2 d45875bfcad4f638
1 components/machine/src/machine_cli.rs 1 856adce53a834ae7
1 components/machine/src/machine_plugins/code_navigation_conformance.rs 1 48132cbff6e8c14c
1 components/machine/src/machine_plugins/session_extensions.rs 1 7a446d31e38b1ed7
1 components/machine/src/machine_plugins/startup.rs 1 085281b29823b34c
1 components/machine/src/memory_relay.rs 1 e2ce734610da4fa1
1 components/provider-authoring/index.ts 1 589469bf8b997606
1 components/provider-ui/src/index.ts 3 28d5fb27e914da38
1 components/server-accounts/src/server/provider_accounts.rs 1 cdad13cb356036da
3 components/server-accounts/src/server/provider_accounts/controls.rs 8 41f51f4f44d6415c
1 components/server-accounts/src/server/provider_accounts/controls/logout.rs 3 3f9cfcb90c42559c
1 components/server-accounts/src/server/provider_accounts/registration.rs 2 f66534f0e028a964
1 components/server-agent-api/src/server/agent_api.rs 1 5855bf1af4c8902c
1 components/server-agent-api/src/server/agent_api/account_actions.rs 1 9c3748b9d1c405a1
1 components/server-agent-api/src/server/agent_api/actions.rs 2 63b9c7cc74c8683b
1 components/server-agent-api/src/server/agent_api/actions/agent_target.rs 1 07170703458a0781
4 components/server-agent-api/src/server/agent_api/control.rs 1 63b1bdf6b4353645
1 components/server-agent-api/src/server/agent_api/control/delegate.rs 1 18969068c72507b7
4 components/server-agent-api/src/server/agent_api/control/spawn.rs 4 7c7bf6e1f6d7b140
5 components/server-agent-api/src/server/agent_api/event_reads.rs 1 7f894d75b40fec67
1 components/server-agent-api/src/server/agent_api/query/adapters.rs 2 99913d6f93f3fc80
1 components/server-agent-api/src/server/agent_api/query/schema.rs 2 1f999dd4cb9c16fd
5 components/server-agent-api/src/server/agent_api/session_reads.rs 7 c7275818199696dd
1 components/server-auth/src/server/admin_api.rs 5 37081a6b0527a66b
1 components/server-auth/src/server/http_policy.rs 10 174b6000da4020ed
1 components/server-auth/src/server/product_auth_api/credentials.rs 1 b3fe317f12e6adc2
1 components/server-auth/src/server/product_auth_api/login.rs 4 8c0514c8947449d4
1 components/server-auth/src/server/product_continuation/test_fixtures.rs 1 801b4ddf82c281ec
1 components/server-runtime/src/actor_runtime/guard/doubts.rs 2 59e8bef4e369248f
1 components/server-runtime/src/agent_api.rs 3 0b9b9bcc7889b1bb
1 components/server-runtime/src/server/actor_commands.rs 1 b0718fe2dce1f892
1 components/server-runtime/src/server/agent_tools.rs 2 d7ba524ba9f29b84
2 components/server-runtime/src/server/agent_tools/effort_store.rs 17 907909281d75546d
1 components/server-runtime/src/server/agents/policy/parity.rs 2 0c171a9b24f0d12f
1 components/server-runtime/src/server/agents_conformance.rs 9 a1cbf875cd064487
3 components/server-runtime/src/server/background_jobs.rs 5 4676a0f7ac4bcfa7
2 components/server-runtime/src/server/background_jobs/clear_settlement.rs 1 38d0d9aa0db6fff0
1 components/server-runtime/src/server/background_jobs/store_writer/passive.rs 1 c747746abc6982c2
1 components/server-runtime/src/server/background_tasks.rs 2 e32cf3b8aad3fc94
2 components/server-runtime/src/server/capability_exposure.rs 17 d0ecf8ee613ca6cb
2 components/server-runtime/src/server/config_revert.rs 5 5766f4be44b6554f
1 components/server-runtime/src/server/dormant_pins.rs 2 ecb01e63cf95a136
1 components/server-runtime/src/server/evals/exemplars.rs 4 95241e86f7bd9690
1 components/server-runtime/src/server/execution/recovery.rs 1 5f46774fd436afa1
1 components/server-runtime/src/server/local_operator.rs 1 64e5890d05fd8e72
1 components/server-runtime/src/server/machine_api.rs 1 f8eadcf20e5763e7
4 components/server-runtime/src/server/managed_calls/approval/durable.rs 3 694f76dbd75878fe
1 components/server-runtime/src/server/managed_calls/coordinator/context_only.rs 1 793e3a078bdeb869
4 components/server-runtime/src/server/managed_calls/coordinator/turn_budget.rs 2 568c3c7353eebeb4
4 components/server-runtime/src/server/managed_calls/coordinator/turn_budget/creator_grants.rs 14 1eea22e857a94a03
1 components/server-runtime/src/server/managed_calls/notice_delivery/s3.rs 1 718660e4990febb2
3 components/server-runtime/src/server/mcp_bindings.rs 7 2b0716c9d042d9a5
2 components/server-runtime/src/server/mcp_bindings/defaults.rs 7 dd483102fdf88dd2
1 components/server-runtime/src/server/peer_notices/inline.rs 1 1eef0a113adabd7f
4 components/server-runtime/src/server/peer_notices/pending.rs 2 fb247b50fa26e209
4 components/server-runtime/src/server/peer_notices/registry.rs 4 5980583a2e39ad24
1 components/server-runtime/src/server/pinned_docs/card.rs 1 e91d81c0790d1fc8
4 components/server-runtime/src/server/pinned_docs/delegation.rs 2 76d04d87f1e2bc37
4 components/server-runtime/src/server/send_delivery.rs 5 75e00d338ffaf45c
4 components/server-runtime/src/server/send_delivery/holds.rs 3 77f08392e7b7dff5
6 components/server-runtime/src/server/session_actor/deleting.rs 2 9747c38bd9e32260
2 components/server-runtime/src/server/session_actor/import/back.rs 2 f41780143e224e6d
2 components/server-runtime/src/server/session_actor/import/births.rs 4 6faa882e93f4f81c
2 components/server-runtime/src/server/session_actor/import/build.rs 8 487a0aa107ac2eae
1 components/server-runtime/src/server/session_actor/import/moves.rs 2 4a31c9574b836e93
1 components/server-runtime/src/server/session_actor/import/rehearsal.rs 3 757eca578ab9ea93
1 components/server-runtime/src/server/session_actor/returning.rs 2 1342908553eb1fbd
5 components/server-runtime/src/server/session_api.rs 1 5743c09d4bfd8031
5 components/server-runtime/src/server/session_api/delegation_creation.rs 7 050a8b6d75124bec
5 components/server-runtime/src/server/session_api/sidebar_detach.rs 3 43b1a483d22a456c
2 components/server-runtime/src/server/session_births/kind.rs 1 09d15d0041b4beee
2 components/server-runtime/src/server/session_context.rs 13 1721338ce9cc4705
2 components/server-runtime/src/server/session_context/changing.rs 1 8bfe45501131d45b
2 components/server-runtime/src/server/session_context/fork.rs 4 95c3e46dcadab59b
2 components/server-runtime/src/server/session_context/fork/copy_creation.rs 1 41e63e0f1a63716e
2 components/server-runtime/src/server/session_context/inheritance.rs 4 7d3d030014348433
2 components/server-runtime/src/server/session_context/preparation.rs 3 a45be24636dc8c5c
2 components/server-runtime/src/server/session_context/rollover.rs 4 fa8394e78aaeab42
3 components/server-runtime/src/server/session_maintenance.rs 8 13a24708d20f7ce8
3 components/server-runtime/src/server/session_provider_updates.rs 3 6e6a9f2996850d46
1 components/server-runtime/src/server/session_trash/origin.rs 3 b2c1edb0093ce4e2
4 components/server-runtime/src/server/sol_delegation.rs 9 6e3d8af7b4975a86
4 components/server-runtime/src/server/sol_delegation/delivery.rs 18 c10fe1e429b2d910
4 components/server-runtime/src/server/sol_delegation/gate.rs 2 a646b09362cb16bb
4 components/server-runtime/src/server/sol_delegation/gate/refusals.rs 9 eeed358243ab8634
1 components/server-runtime/src/server/startup_restore.rs 4 415636ac5cc23a0c
5 components/server-runtime/src/server/startup_restore/residency.rs 12 cf2c760a42921a32
1 components/server-runtime/src/server/subagents.rs 2 3153aaf0f916b435
1 components/server-runtime/src/server/superagent.rs 1 a75a138e79411ab9
1 components/server-runtime/src/server/superagent/sessions/mod.rs 1 0166197095a3db48
1 components/server/src/server/blueprints.rs 1 6f53378a690fb1e6
1 components/session-rules/src/session.rs 1 919a591304db7838
1 components/store/src/actor_ledger/delivery.rs 2 38650f4cf7879a86
1 components/store/src/actor_ledger/history.rs 2 dd7250970b0dc076
1 components/store/src/actor_ledger/ledger.rs 3 44713908c509b671
1 components/store/src/context_rollover.rs 1 a62adb6a04a2f8af
1 components/store/src/core_passkeys.rs 6 da4a671a5c54d66a
1 components/store/src/home_start.rs 3 67da698172417880
1 components/store/src/home_start/closure.rs 1 eacf89d89d05a089
1 components/store/src/ledger_format.rs 1 ee3191508409b726
1 components/store/src/managed_calls/host.rs 2 8df0c7810956066a
1 components/store/src/model/settings_keys.rs 156 5e42f48901cdcf87
1 components/store/src/plugin_storage.rs 5 3d89528f756782ce
3 components/store/src/session_binding.rs 5 a7195e0984f260dd
2 components/store/src/session_details.rs 38 03094d6dba40c7ba
2 components/store/src/session_details/rows.rs 4 402df6646723f40f
2 components/store/src/session_import.rs 49 3955028cf9145ef7
2 components/store/src/session_import/back.rs 4 017e58aa63a898d1
1 components/store/src/session_rows/purge.rs 1 eb21f885cfba4ff8
1 components/store/src/store.rs 40 271751f06e88201b
3 components/store/src/store/admission_ledger.rs 1 d7a116164cfe1ede
3 components/store/src/store/admission_ledger/atomic.rs 3 e8c0d38338676ad1
3 components/store/src/store/admission_shadow.rs 3 0512b5a107088717
4 components/store/src/store/agent_api_operations.rs 1 ec0f93fd429f4bca
4 components/store/src/store/agent_api_operations/ledger.rs 1 088e86dcd449f402
4 components/store/src/store/agent_api_operations/peer_watches.rs 7 2cc03c29e47813ea
4 components/store/src/store/agent_api_operations/prompt_evidence.rs 1 ddda65461533be93
2 components/store/src/store/agents.rs 4 9793888a3eae3f53
1 components/store/src/store/agents/home/copy.rs 3 43da4f7cfe5fcd6d
2 components/store/src/store/agents/home/restored.rs 1 95710c6f8484e733
1 components/store/src/store/agents/home/rows.rs 3 0cea6995e82a67c8
1 components/store/src/store/agents/sequence.rs 5 4de263457c9f40eb
1 components/store/src/store/agents/sequence/neighbours.rs 1 75efbd6bad1fad7e
1 components/store/src/store/agents/source.rs 5 449326b80c0a0d7d
1 components/store/src/store/agents/source/ledger.rs 1 435b52ece4d30699
1 components/store/src/store/auth/admin.rs 3 cf8fa8ce0013c834
1 components/store/src/store/auth/file.rs 1 8e669723b841fd8c
3 components/store/src/store/auth_generation_retention.rs 2 3c5900a4e03fe2f8
4 components/store/src/store/background_commands/queries.rs 1 b02d571aa2763bac
1 components/store/src/store/by_session.rs 2 90e71bf091b14837
1 components/store/src/store/by_session/session_context_home.rs 10 1ace160fce8c97e4
5 components/store/src/store/card_reads.rs 1 191272677ea273c8
3 components/store/src/store/colocated_binding.rs 3 c1f1b365688de0f0
3 components/store/src/store/colocated_recovery.rs 1 6b99ddc6ffd9e745
1 components/store/src/store/copy.rs 21 42750aa971faaee5
2 components/store/src/store/creation_receipts.rs 6 66229cdf80147297
1 components/store/src/store/creation_receipts/home.rs 3 db46428a2395b223
1 components/store/src/store/creation_receipts/home/settle.rs 1 907157e8fec2f8c9
2 components/store/src/store/draft_documents/atomic_transfers.rs 2 8ce46142962daad6
2 components/store/src/store/draft_documents/atomic_transfers/answers.rs 1 19eb934ca1b63bdc
5 components/store/src/store/eval_sources/events.rs 3 ab45db1c0d834824
1 components/store/src/store/eval_sources/mod.rs 1 0baa9bbd6de9e2c3
5 components/store/src/store/eval_sources/pre_delete.rs 3 729b5e0aa31cd918
5 components/store/src/store/experiments/queries.rs 5 32964b4029b320c7
5 components/store/src/store/experiments/queries_store.rs 1 7233a2cc88da9dab
1 components/store/src/store/experiments/telemetry_types.rs 1 ff637a1500846b70
1 components/store/src/store/fixtures.rs 2 dd905beb6d63c0c3
2 components/store/src/store/in_flight_prompts.rs 7 92b7308c56b5b9df
1 components/store/src/store/ledger_images.rs 2 08b56ba6fd79f21b
1 components/store/src/store/ledger_images/cas/movement.rs 1 4fb85a416d513749
1 components/store/src/store/ledger_place.rs 5 adbbcadd146775d0
1 components/store/src/store/ledger_place/settle.rs 3 53377dd5bcfa1bcf
1 components/store/src/store/ledger_place/together_back.rs 6 b8c337f2dcfac59d
2 components/store/src/store/library/fence.rs 4 994f16e913453940
2 components/store/src/store/library/folders.rs 1 6c7a5116f9d368b2
2 components/store/src/store/library/place.rs 2 2fefa3193c517a96
1 components/store/src/store/library/rows.rs 2 f032a0254d8ef2d8
4 components/store/src/store/managed_calls.rs 3 9523941c6bb459df
4 components/store/src/store/managed_calls/approvals.rs 3 fccbbdb45af89e50
4 components/store/src/store/managed_calls/ledger.rs 1 c475df93d9168320
2 components/store/src/store/managed_calls/notice_delivery.rs 11 d9ca2ce61e772f44
1 components/store/src/store/managed_calls/notice_delivery/moved.rs 2 26eeba9a95c09958
1 components/store/src/store/managed_calls/notice_delivery/projection.rs 9 35469eec0b182be9
1 components/store/src/store/managed_calls/notice_delivery/tables.rs 4 222e15a62cb8cf87
1 components/store/src/store/managed_calls/notice_delivery/told.rs 3 1e1ba81b15ea213c
1 components/store/src/store/managed_calls/notice_delivery/told/handing_over.rs 2 35969f0651392df7
2 components/store/src/store/managed_calls/peer_approval_notices.rs 8 7373270d7137ba1c
2 components/store/src/store/memory_settings_migration.rs 6 6546cb03e09b0463
6 components/store/src/store/native_conversation_purges/children.rs 2 57e0c2815080ab3f
6 components/store/src/store/native_conversation_purges/mod.rs 6 e9282c20584850c1
6 components/store/src/store/native_conversation_purges/queries.rs 11 ceead325238aba01
6 components/store/src/store/native_conversation_purges/writers.rs 32 ef0fc4c1433ae028
5 components/store/src/store/notices/conversation.rs 4 c1c654f56258572f
1 components/store/src/store/notices/ledger.rs 1 17dae4608e2b48b2
5 components/store/src/store/notices/open.rs 3 35cfd975c356a642
1 components/store/src/store/notices/open_for_test.rs 2 35e52f93d920459a
1 components/store/src/store/plugin_journals/rows.rs 1 64d5924361ee7735
3 components/store/src/store/plugin_operations.rs 5 f0499819d53009c4
5 components/store/src/store/policy_profiles/catalog.rs 7 9e84ed92141b4898
1 components/store/src/store/policy_profiles/defaults.rs 1 bb82477d985b2ca4
2 components/store/src/store/policy_profiles/fence.rs 17 c321913a3cb46bd2
2 components/store/src/store/policy_profiles/fence/batch.rs 3 87433ef229a0d7a4
1 components/store/src/store/policy_profiles/pins.rs 1 b7f3d89f92deb687
1 components/store/src/store/policy_profiles/registry.rs 4 fb6745546c1a18b6
1 components/store/src/store/portolan.rs 2 78eaa4996ec2ad76
1 components/store/src/store/portolan/baseline.rs 1 11a8f6c79183eebb
1 components/store/src/store/portolan/defaults.rs 5 85007de4cdbf8ee9
1 components/store/src/store/preferences/sequence.rs 1 5c8d0d92e5b5e6bc
5 components/store/src/store/preferences/session_supervisor.rs 8 3ce15151252b67a5
4 components/store/src/store/prompt_dispatches.rs 3 5aaaad359b8b8eb4
3 components/store/src/store/provider_accounts.rs 1 5c24173f609bb458
1 components/store/src/store/provider_accounts/home/operations.rs 5 698cce186583d398
1 components/store/src/store/provider_accounts/home/schema.rs 2 471a8c38ca554cb0
1 components/store/src/store/provider_accounts/home/transfer.rs 1 f4c263d05aa9d790
1 components/store/src/store/provider_accounts/identities/rows.rs 1 8846b5cbc1c9d553
3 components/store/src/store/provider_accounts/legacy_cleanup.rs 3 bf255ae2452a0ab7
3 components/store/src/store/provider_accounts/logins/native_admission.rs 5 9e7aa5e598a3cb81
3 components/store/src/store/provider_accounts/logins/native_selection.rs 1 6a6938084177d670
3 components/store/src/store/provider_accounts/portable.rs 3 238044e7967f1081
3 components/store/src/store/provider_accounts/revocation.rs 1 54d14112342120b9
3 components/store/src/store/provider_accounts/revocation/agent_stops.rs 3 ee956635e6bfde9a
3 components/store/src/store/provider_accounts/revocation/unknown_agents.rs 4 1b72062c62c2d2d0
3 components/store/src/store/provider_reload.rs 23 00b8587c853d06f3
3 components/store/src/store/provider_reload/binding.rs 8 4c08c5be0bbfc3ce
1 components/store/src/store/quota_admission.rs 2 351887f1c94b00b2
1 components/store/src/store/quota_admission/rows.rs 1 269458175146fde4
3 components/store/src/store/reader_floor.rs 1 4ab200fe3ae3c21a
5 components/store/src/store/restore.rs 3 56eff1b56e0e22dd
1 components/store/src/store/restored_resets.rs 3 825643eca64eeb91
5 components/store/src/store/runtime_incidents.rs 2 8286f8bae2476c9a
5 components/store/src/store/runtime_incidents/with_rows.rs 1 81551e6bdbeba772
2 components/store/src/store/serialized_requirements.rs 3 a94a106c27ee4782
2 components/store/src/store/session_active_spec.rs 3 af13d995a1fcb72a
2 components/store/src/store/session_agents.rs 15 bf9e47b91814639b
1 components/store/src/store/session_agents/advance.rs 21 f83a0c0e555d53bb
1 components/store/src/store/session_agents/advance/policy.rs 1 aa32c8491b3bec49
5 components/store/src/store/session_dimensions.rs 3 0688f5e314f5ef74
1 components/store/src/store/session_export.rs 16 5f8d5c6b8fd546a8
1 components/store/src/store/session_export/details.rs 1 8bb91001c7653cd8
2 components/store/src/store/session_export/give_back.rs 3 0c3ed5783585e1a9
1 components/store/src/store/session_fence.rs 6 0106671846100728
6 components/store/src/store/session_lineage/moved_purge.rs 15 5b44853ae1abe142
1 components/store/src/store/session_lineage/moved_purge/fixtures.rs 1 ab2c22ab022b66b3
1 components/store/src/store/session_lineage/pg.rs 15 6fd6a4dfa9bdaa24
6 components/store/src/store/session_lineage/sqlite.rs 17 a4dd61d8529a8558
6 components/store/src/store/session_lineage/taken_back.rs 5 c000e53af294a6f1
2 components/store/src/store/session_lineage/turns_and_receipts.rs 19 647374843931e695
6 components/store/src/store/session_lineage/worktree_deletions.rs 2 d873acb01eac654c
1 components/store/src/store/session_marks.rs 12 15c1d2a1c03b5580
3 components/store/src/store/session_marks/agents.rs 2 03d24c989e8c868a
2 components/store/src/store/session_marks/births.rs 6 4ad8edf55187276e
2 components/store/src/store/session_marks/births/keyed.rs 1 86ba91a438f77b6d
1 components/store/src/store/session_marks/hold.rs 5 e470859ea5e477d3
1 components/store/src/store/session_marks/settle.rs 9 a621745b41596047
2 components/store/src/store/session_metadata.rs 14 9b3121821acf45da
1 components/store/src/store/session_presence.rs 3 e7a7e235a0713aba
2 components/store/src/store/session_trash.rs 9 342f7a7d75803adc
2 components/store/src/store/session_trash/marks.rs 5 a869933b31d5fa3e
2 components/store/src/store/session_trash/reservations.rs 2 56334db3a02856aa
4 components/store/src/store/session_widgets.rs 5 8381b4fdbdf58ff5
4 components/store/src/store/session_widgets/clears.rs 1 f4608f6d2572b14c
4 components/store/src/store/session_widgets/delivery.rs 2 52586eae24b5856b
1 components/store/src/store/session_widgets/home.rs 1 6620a0788353e460
1 components/store/src/store/session_widgets/interactions.rs 1 437f624f2647d190
1 components/store/src/store/session_widgets/moving/settle.rs 1 b881730e7f45e6f9
4 components/store/src/store/session_work.rs 9 d41c024b66ed0a59
4 components/store/src/store/session_work/leases.rs 2 a9169c7e1d511f65
4 components/store/src/store/session_work/moved.rs 1 bccedbae577a461b
1 components/store/src/store/small_homes/evidence.rs 1 319a2758ec3213aa
3 components/store/src/store/sqlite.rs 34 0089bac08d37b7cf
2 components/store/src/store/sqlite/session_metadata.rs 10 d032e0c395edd9e8
5 components/store/src/store/sqlite/startup/index_reads.rs 3 da8d5f8ecaab4896
3 components/store/src/store/subagent_events.rs 1 30ae00586edf8066
1 components/store/src/store/subagent_events/home.rs 1 4887105530579a0e
4 components/store/src/store/subagents/queries.rs 2 bb395ed9a9ef3c26
1 components/store/src/store/supply.rs 3 07a781fc0761c8cd
1 components/store/src/store/supply/home/rows.rs 3 d17ffec7612267a5
4 components/store/src/store/swarm_workers/restore.rs 5 ce6ef9fee9377b2a
4 components/store/src/store/swarm_workers/rows.rs 2 08aea1ab2ba3725e
4 components/store/src/store/task_notifications.rs 3 c4fe8d96e3980759
1 components/store/src/store/task_notifications/ledger.rs 5 34c53d463b705b3d
4 components/store/src/store/task_notifications/outbox/access.rs 1 1940dd687e26c29e
4 components/store/src/store/task_notifications/outbox/rows.rs 3 0eb31a54839d8784
4 components/store/src/store/task_notifications/outbox/settle.rs 2 aef8b0bfbac94b21
5 components/store/src/store/transcript_anchors.rs 6 e1e5b7e6cfadf678
5 components/store/src/store/transcript_source.rs 7 cb9a05c113f34151
5 components/store/src/store/transcript_steps.rs 1 89686f6f8c0c723e
5 components/store/src/store/transcripts.rs 13 92eea2dea8c43c71
5 components/store/src/store/transcripts/abandoned.rs 5 5b4a69794a434fca
5 components/store/src/store/transcripts/clears.rs 5 6e9b10cbb1928838
5 components/store/src/store/transcripts/forks.rs 1 8503219f37d78009
3 components/store/src/store/transcripts/new_rows.rs 9 eb09d11b2a26f2d2
5 components/store/src/store/transcripts/purges.rs 3 b6a69bbf98038c84
5 components/store/src/store/transcripts/returns.rs 7 b511ad92f0293239
1 components/store/src/store/turn_cache_facts/place.rs 2 9e8e9a3bf306b906
5 components/store/src/store/turn_cache_facts/queries.rs 2 0630f4b43e0f6734
5 components/store/src/store/turn_cache_facts/turns.rs 3 273d0ee751a64d9a
1 components/store/src/store/usage/home.rs 1 bcacfc3e0b4c1e24
3 components/store/src/store/worker_tasks.rs 4 fb2c41bb70040776
1 components/store/src/store/workflows/ledger.rs 1 f9226523cf2e13e4
1 components/store/src/superagent.rs 1 90a80f292b006885
1 components/store/src/transcript/projection.rs 1 17ccb5aa356b456b
1 components/wire/src/machine_protocol/command.rs 1 ecba466be6b243f1
1 components/wire/src/project_environment.rs 1 212f6d595bbc6ebe
1 migrations/sqlite/0008_baseline.sql 15 dc03fbafbcd5147c
1 migrations/sqlite/0024_session_folders.sql 1 acdbbddad7b23f2e
1 migrations/sqlite/0027_session_execution_binding.sql 1 31a78036ca3d5da9
1 migrations/sqlite/0032_managed_agent_calls.sql 1 1bfab31e7df905a3
1 migrations/sqlite/0037_provider_accounts.sql 1 1982fdf5d2ca7d79
1 migrations/sqlite/0046_managed_review_inputs.sql 1 1bfab31e7df905a3
1 migrations/sqlite/0047_managed_review_sources.sql 1 1bfab31e7df905a3
1 migrations/sqlite/0048_session_trash.sql 1 a15d568e84a99fb3
1 migrations/sqlite/0050_transcript_anchors.sql 1 fcd34a5c9b9f4a68
1 migrations/sqlite/0051_task_notifications.sql 2 d3dce8bdf4411d05
1 migrations/sqlite/0052_session_widgets.sql 1 fcd34a5c9b9f4a68
1 migrations/sqlite/0057_session_last_usage.sql 1 bd5775cb530b7829
1 migrations/sqlite/0058_subagent_events.sql 1 fcd34a5c9b9f4a68
1 migrations/sqlite/0062_managed_call_notices.sql 1 1bfab31e7df905a3
1 migrations/sqlite/0068_fork_turns_and_receipts.sql 2 84ca2b5a71c49255
1 migrations/sqlite/0073_native_conversation_purges.sql 1 fcd34a5c9b9f4a68
1 migrations/sqlite/0076_session_widget_clears.sql 1 b00f34a8d27c122f
1 migrations/sqlite/0077_session_widget_html_stages.sql 1 fcd34a5c9b9f4a68
1 migrations/sqlite/0078_session_widget_html_stage_chunks.sql 2 d3dce8bdf4411d05
1 migrations/sqlite/0079_background_commands.sql 2 9519d10e3f98cfc4
1 migrations/sqlite/0080_subagents.sql 3 3a5f89b924aa3c6b
1 migrations/sqlite/0081_swarms.sql 3 258e2bba7e3ea1a2
1 migrations/sqlite/0082_automations.sql 1 814ce4fdf5350801
1 migrations/sqlite/0083_experiments.sql 2 d3dce8bdf4411d05
1 migrations/sqlite/0084_workflows.sql 2 e0b645dcaec57165
1 migrations/sqlite/0087_session_tasks.sql 1 fcd34a5c9b9f4a68
1 migrations/sqlite/0088_session_colocated_failure.sql 2 822c34ecf4763f36
1 migrations/sqlite/0089_serialized_account_requirements.sql 1 d97bc3b0739ff14d
1 migrations/sqlite/0092_session_active_spec.sql 1 33b58a8e1d2927a5
1 migrations/sqlite/0097_widget_delivery_settlement.sql 2 eafd77b6216a3e34
1 migrations/sqlite/0101_session_agents.sql 11 8d0e34f9ca6db027
1 migrations/sqlite/0104_agent_reader_floor.sql 3 b32c22aa64f790f1
1 migrations/sqlite/0108_session_owned_work.sql 13 044fb1b1c629df30
1 migrations/sqlite/0110_portolan.sql 1 e5821e2fa98fa037
1 migrations/sqlite/0115_identity_links.sql 1 6723c7261834bc6e
1 migrations/sqlite/0116_policy_profiles.sql 4 ce9066d4f458a883
1 migrations/sqlite/0125_session_reservations.sql 1 b00f34a8d27c122f
1 migrations/sqlite/0126_cleared_native_conversations.sql 1 b428de0dfb08c022
1 migrations/sqlite/0127_session_draft_transfers.sql 1 fcd34a5c9b9f4a68
1 migrations/sqlite/0128_session_work_leases.sql 10 e9c4de3c83ac5626
1 migrations/sqlite/0131_library_moved.sql 2 96ce6c8adf8fcef6
1 migrations/sqlite/0132_session_purges.sql 1 99879f16905d995c
1 src/acp_v2/oneshot.rs 1 848625893624cea6
1 src/analytical_query.rs 1 bb49e03677355cf5
1 src/code_review/git.rs 2 96bf912175f782e0
1 src/config.rs 3 6d1600fddc4c9c95
3 src/controller_hooks.rs 2 0e64436b0f3a16f9
1 src/core.rs 29 7006322fcd56e753
2 src/core/clear_conversation.rs 21 6b369ca6098d8a30
4 src/core/dispatch_wait.rs 1 e97554b39d94f3e0
1 src/core/hub_actor_settings.rs 1 6649f63dd60024ec
5 src/core/hub_events.rs 4 09dfab30d7a68b25
4 src/core/hub_in_flight.rs 14 a122f9c4e560d445
4 src/core/hub_peer_notice.rs 2 51ccd0f5a906c6bb
3 src/core/hub_provider_pins.rs 9 06b79c9642e39ac7
3 src/core/hub_provider_pins/reload_rollback.rs 8 c0bf938b3d654d28
1 src/core/hub_queue.rs 3 0c9094a85578eb71
1 src/core/hub_queue/automatic_restart.rs 2 b7998530207c2ec6
4 src/core/hub_queue/explicit_intent.rs 10 42cc96723938bb38
4 src/core/hub_queue/retry.rs 1 79c233a9b3a3d0ff
1 src/core/hub_queue/returned_cancels.rs 2 beea74cdc89af957
1 src/core/hub_queue/settled_pause.rs 1 d0b118882e2ed2c7
4 src/core/hub_queue/turn_lifecycle.rs 2 301a34cb52c06229
2 src/core/hub_subagents.rs 32 71228383d31435eb
1 src/core/hub_wakeup.rs 1 48f75ac79afacb60
4 src/core/lost_handoffs.rs 2 6ede07a1e320ce34
3 src/core/output_pause.rs 4 37d4d55535e6bf11
2 src/core/owner_turn_loss.rs 2 f188c319b7f30637
2 src/core/persistence_queue.rs 11 4ecc61361a5bff7b
1 src/core/product_permissions.rs 3 fb3360ca52033860
3 src/core/runtime_epoch_fence.rs 4 481737f1e98a1d69
3 src/core/runtime_reconciliation.rs 4 b9bff10b99cd9ed2
2 src/core/session_continuation.rs 27 676ff5690c5f4f3a
2 src/core/session_continuation/handoff_work.rs 4 6ecc2475feac4108
1 src/core/session_continuation/transfer_helpers.rs 1 6ef6808b0d9b1934
2 src/core/session_fork.rs 10 f8d659a6ceeb5bfd
1 src/core/session_leaving.rs 2 9edf79e405a2de11
2 src/core/session_parent.rs 14 1a90d4233a4ecec8
5 src/core/session_residency.rs 1 e82d95c552835b98
2 src/core/session_trash.rs 5 c5dcbfaafbfbfd3a
2 src/core/session_triggers.rs 5 525b63c6e514d19c
1 src/core/settings.rs 1 f6ae0561ac605b69
2 src/core/startup_failure.rs 9 9967cf1580735662
1 src/core/stored_queue.rs 2 4f5dce5f4f7d5904
1 src/lib.rs 1 ec736ebd42eb4fab
1 src/local_operator.rs 4 39c2760ecd094d58
1 src/local_operator/sessions.rs 3 d93979ea56ce87c6
1 src/migration_policy.rs 7 fd531237f5816ba2
1 src/plugin_process.rs 3 462f949d14c973df
1 src/portolan/inventory.rs 1 bfc87d596d0f544d
1 src/portolan/mirror/defaults.rs 2 db69addc270571ff
1 src/protocol_contract.rs 2 c718df7e843bc43c
1 src/provider/mod.rs 1 9ba50639cfea991f
1 src/remote_runtime/cache_events.rs 1 3d42e7518045a109
1 src/remote_runtime/deferred_notice_receipts.rs 3 f402da104d9ce83a
4 src/remote_runtime/prompt_tracking.rs 1 af1531facf857b67
1 src/remote_runtime/worker_tasks.rs 1 446a5374a7db6509
2 src/session_context.rs 13 f3f73963355b46b4
4 src/sol_delegation_delivery.rs 3 fc7476d38bf6652b
1 src/ui_logs/signal_rollup.rs 1 bce5ff81d15d6a6c
1 src/upgrade_overview.rs 1 61680f8abc495654
1 src/worker_telemetry.rs 1 4be23d69a1ef82f8
5 tools/agent_api_smoke.py 1 2bdbefefbe2442ef
5 tools/cdp-palette-acceptance.ts 1 ad0c9df071ac71bb
5 tools/cdp-pane-control-dock-conformance.ts 1 5a48495679630c11
5 tools/cdp-v4-keyboard-conformance.ts 2 15539f9e52c871d6
5 tools/cdp-v4-scale-audit.ts 1 6ee5c9dcf5d7c134
5 tools/claude_permission_replay.py 1 1d1fc3f1519e1ca1
5 tools/claude_permission_replay_test.py 3 158e86ff86dfbf65
5 tools/codex-storage-hygiene.ts 2 c2d7d48f8e7359e3
5 tools/context-rollover-report.ts 2 79ad20f2a6f432a0
1 tools/do-memory-mock/extreme-from-hub.sh 2 99c8bba908b559cf
1 tools/do-memory-mock/seed-from-hub.sh 1 4cbfbcc3a15d2726
1 tools/do-memory-mock/src/index.ts 4 bf7264e1630bd98a
5 tools/execution_session_conformance.py 1 c93573995929c6b5
5 tools/guard-load.py 2 0c5c60da98674170
5 tools/guard-replay.py 1 02239fc27bbd520a
5 tools/guard_load_test.py 5 92b24254079c4e5c
5 tools/main-store.ts 5 1d3f367d16138882
5 tools/pre-ledger-snapshot.sql 1 2b0656665f2525eb
5 tools/replay-supervisor-strategy.ts 1 8708174f4f762091
5 tools/report-events.ts 2 c930b0733e15ed83
5 tools/send-latency-browser.ts 4 376c5d8eb1073d83
5 tools/transcript-font-scale-browser.ts 1 0a9062414255e9a0
";

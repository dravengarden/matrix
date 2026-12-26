//! Guard the consolidated startup-migration contract.

#![warn(clippy::pedantic)]
#![allow(clippy::assert_is_empty)]
#![allow(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate
)]

use sha2::Digest as _;

const PUBLISHED_POSTGRES_MIGRATIONS: &[(&str, &str)] = &[
    (
        "0161_session_births.sql",
        "a851e9d378f54155e726d7c60c2cbd94e765ec94be29c75f9bed5d356e3c42a1",
    ),
    (
        "0160_session_purges.sql",
        "4d6ff53ec8d707d3a893ece1242a9d7fcfa5e70fb017de561924d0a16e90c01e",
    ),
    (
        "0159_library_moved.sql",
        "a52f555610f9e7a8b596cc4955e6361b7bbbd2a9ab8eb53c7cec863e181c3ea5",
    ),
    (
        "0158_provider_account_unobserved_files.sql",
        "c752bc224362b733fba772be20015b3f0471d3dd7331079cdcf667670dc601b9",
    ),
    (
        "0157_provider_account_restores.sql",
        "e8ec6e0f8ea3616af0e28ef3083655b6838cc86a290bed025586a7e1422546ad",
    ),
    (
        "0156_session_work_leases.sql",
        "97c603cab1531f55a25cad152051a32e3d7f720e3f6aa73be0988292a632dbdf",
    ),
    (
        "0155_evals_read_vela.sql",
        "d3d9e45a5e1551d56b8bec0fcef7c163206964545ed671389a7fbf3b1df3f40d",
    ),
    (
        "0154_session_draft_transfers.sql",
        "43606113396f02c1b6698ebce87bbe0288fbefe43f74d98dfe4e698f941fd328",
    ),
    (
        "0153_cleared_native_conversations.sql",
        "980fb1ae0ff5cb2853af804034855546e5ba401b1aa4d287dfa8f62100c9c0f4",
    ),
    (
        "0152_session_reservations.sql",
        "ff6ece83cbf22439e1fd36ed6c765c1abe54777ab7462d0d370e42df12dabb77",
    ),
    (
        "0151_cardea_v4_receipt_expiry.sql",
        "5d0d0df0f1f5311d8fe3868ca49b28fb5cc6b8bfaa4ea0eda27d762b994ab609",
    ),
    (
        "0150_project_environments.sql",
        "78b2357f29cd3e49d33ca6cb1f8bf757612544cad58f90e30fb280524c3b4887",
    ),
    (
        "0149_p10_management_plane.sql",
        "4c8f08b7a1d2764e96094cbdaff946a0059a30d182020541a588cd83b49a1234",
    ),
    (
        "0148_p10_admission_enforcement.sql",
        "d92ca1d1bbce12069d0eebbd630386278ad6b82f6928c1fc7532bf04a12b528c",
    ),
    (
        "0147_supply_p9b.sql",
        "0057983ae9f4f2f030736c3c3cbdeeff472c4f2e9e9d9e5914b96a6e81a94d2a",
    ),
    (
        "0146_pi_dispatch_reservations.sql",
        "0fd7ef0007772704acc2a7aef3d5f74ac05f5a94d040605e2c565ca4ad9b02b9",
    ),
    (
        "0145_model_supply.sql",
        "0831d4053e38febc302fc14a99bfb3b7718f6080204140e6821128556929cc54",
    ),
    (
        "0144_cardea_v4.sql",
        "8aa2a7611d6b276ff38d8e3e56c5800c0845d80823a3bbca8727554626abc947",
    ),
    (
        "0143_policy_profiles.sql",
        "6ac3858e1d3ce33c0ccc566be0de6c5ec71c298e0b80693b236e3c51f4d4088d",
    ),
    (
        "0142_identity_links.sql",
        "cebb9de8c4b41477278f265926f0b95ef131934f73a72a75240cae545ededf7c",
    ),
    (
        "0141_stable_agents.sql",
        "1ef063a228994e9388bf27a08c1d1ccf622c0f917308bc63a5a3f74f9214ecea",
    ),
    (
        "0140_portolan_approvals.sql",
        "fbceb176b33fc740b7271e1f133656746f7c654c050310958ecb96955b7a6681",
    ),
    (
        "0139_portolan_continuity.sql",
        "a097a1b19d0ddec9db6e6d785774433dd7764cf46e9d39ed6cbdbdfa2cb0a851",
    ),
    (
        "0138_portolan_proof.sql",
        "3373ffef2bda6891870d0fb9246a2869887883abaa2aaa1fb7384eaada1391e7",
    ),
    (
        "0137_portolan.sql",
        "ebe866e512e61866e9e85cef1dbdb23645d0fdd4b277a9b6e8494439f72caa17",
    ),
    (
        "0136_identity_entitlement_floor.sql",
        "0e7e8852d7d0d901d3e30a6be62c91eccefc2ce9aa803602a8349a102d39a872",
    ),
    (
        "0135_session_owned_work.sql",
        "e0cca429bbd60be0a7c8b57527b651d6539c99b090390a302623ec7548106d57",
    ),
    (
        "0134_account_agent_initiated_use.sql",
        "b5fa379c4dd08192e03b25c80531589d3b3929189723a7fcd7eb6a1cf4381500",
    ),
    (
        "0133_automation_agent_source.sql",
        "50c638ac50db87ed251c9b953b0ae0cc1c423f04f711106ca604d7f8032403f8",
    ),
    (
        "0132_agent_generation.sql",
        "5f331140627a98f24091055a589086effbd24b4b9908d4cd115b9136627a8ad5",
    ),
    (
        "0131_agent_reader_floor.sql",
        "5597553d7ad92ce2350cf5582ac3c317d934dcd8c9f47d4ab6829f6b32e29e1e",
    ),
    (
        "0130_worktree_deletions.sql",
        "0fcf6264b577118dddabb6fc46a5d4d17cf212518bfb93a39bb366668cdec233",
    ),
    (
        "0129_standalone_browsers.sql",
        "2d73238b9ef7ac2cefea4598f2e0d882ae3918d57ff75def7e23831df9e6c3e8",
    ),
    (
        "0128_eval_session_rollups.sql",
        "905c1a11f1541dc95c7f6b38e9c47efff5ef322c6b12ca6a2245441a77ea9e75",
    ),
    (
        "0127_eval_ledger.sql",
        "c15b5cda402ce6f5f10102bf25efad852fabad7d553f2e51e51c63691022f511",
    ),
    (
        "0126_session_agents.sql",
        "c56d0fa71002c5818236fae832676fbcdce35adbdd492724527746095b17d570",
    ),
    (
        "0125_pinned_doc_plugin_resource.sql",
        "c2c5e174fafa0f5c9fd76c915ee2a107be7c215d6edcaf1deb592664271bff43",
    ),
    (
        "0124_session_mutation_receipts.sql",
        "3ad222dd945e63ec55e96b4c9469dcdf14f8e72879add8bc537412b73fa0000a",
    ),
    (
        "0123_pinned_doc_request_feedback.sql",
        "783039f3320feff6ed539b7f2c7b2d0f7a1e44617eacb126b6570558814eb9c7",
    ),
    (
        "0122_widget_delivery_settlement.sql",
        "c8636437926a5808c399347a1688efd1729f74b4c01c91c4098edc6de069f25d",
    ),
    (
        "0121_route_receipts.sql",
        "2eec80941ae36d57fd906afcfc226158d2a4d6a4708d068ddbebc2e0aaee0140",
    ),
    (
        "0098_native_conversation_purges.sql",
        "fd2660a923b6315d603a280f0035da19766a42592c27081f49dcbe05014741cc",
    ),
    (
        "0099_turn_cache_resume_attribution.sql",
        "ac07178d5f5ccb00d0d3a659245bf7cf0b8e10305c7502300b5a2556771f25a7",
    ),
    (
        "0100_session_widget_html_versions.sql",
        "0c82d252251fb6fae8442d49c3a5dca977d6ea3c82357b7f312088b00046560a",
    ),
    (
        "0101_session_widget_clears.sql",
        "68e71549336555da0096d5ae3400743a27df04ac04e170d53c10061b6f13b051",
    ),
    (
        "0102_session_widget_html_stages.sql",
        "d9adfeecbb89427d583d82776490f142b14a4906f5e3d44d6961b6b88eb5b0b6",
    ),
    (
        "0103_session_widget_html_stage_chunks.sql",
        "ead793b97e4b61363277bb2ae17c667b6a3a64afa72c43339109746c1f2a31bf",
    ),
    (
        "0104_background_commands.sql",
        "fb0644cc7f7533bb8cf7f171d3b18523916c219e643329915d9bc9c9f9d36c70",
    ),
    (
        "0105_subagents.sql",
        "219d463a35e89ea72558ce2433aaafd5196a7da77cf5b32659c38cc49772733f",
    ),
    (
        "0106_swarms.sql",
        "017f27c12d28442ac566920cae96b8cf94266a5030ec4d4769a9cfd65c8090cd",
    ),
    (
        "0107_automations.sql",
        "06746e179a7819aac06ba0c883d98e541dfd9783a3037ab2815b94713406bad2",
    ),
    (
        "0108_experiments.sql",
        "9ad6621d6cb82dacba1a8ab36cb1cdb1530807df1881d39fcdd22fefa7b07e5e",
    ),
    (
        "0109_workflows.sql",
        "2752cbdfe820c54bc8d0963c6229deb23ee292acb2dc4e22aeb77ac6966c2c4a",
    ),
    (
        "0120_session_restore_projections.sql",
        "fbc06de638461332b55ae30eb951c5b5e07fc2250513188cc5b8f8bd9fbc2f65",
    ),
    (
        "0119_session_activity_index.sql",
        "18985031d443d7382c7f610372dac679faeade92d749dbb1107486be85a1a5e1",
    ),
    (
        "0118_session_pinned_docs.sql",
        "ac4e61ce9d2c1d6d7ab73cac790f5799aae0ce4ed681b5aa043682336895d62a",
    ),
    (
        "0117_session_active_spec.sql",
        "8902aa66df238c64498059b63bacf224c741abd938272ef17766fc8c55410f26",
    ),
    (
        "0116_doc_translation_cache.sql",
        "db62182d6e7841530cfc6e6a976f5682f90f2cc06b36bd1a008198f38bb3c092",
    ),
    (
        "0115_provider_native_login_renewals.sql",
        "af7cac8b381258942a3109f9c5975a1b686411d2e750434aea34aa109b19c7d4",
    ),
    (
        "0114_serialized_account_requirements.sql",
        "92e10d5a39453b3422bdfb38ac4bff56ac55469b8dedb2d209646cd34026af9d",
    ),
    (
        "0113_session_colocated_failure.sql",
        "2a86999980f6d38aa138a21fb6726680a8ec018b127749de13411a4a4d56114f",
    ),
    (
        "0112_session_tasks.sql",
        "0a0be11440d118238f699b5792f2db52e202023f99aac7d876ee8f3f7c6d7679",
    ),
    (
        "0111_session_cache_events.sql",
        "521af5b55ab9bc68f9dd3144b2440e14ccd243fad46a8b2a49214b60c6150987",
    ),
    (
        "0110_peer_watches.sql",
        "85d2df48e9d9c3e0a06dc526263d998766b1e9d9aeb17733223c7349ee3d9d38",
    ),
    (
        "0085_provider_account_controls.sql",
        "58e089b713ba517ecf6f0bc8e6548b82f1f2c581cdfb8fd870205c74f1358566",
    ),
    (
        "0084_subagent_events.sql",
        "b7df7fec0cc8868e53a1ee656fe73dbfdb421272efc21bd94ea14ab58683bf38",
    ),
    (
        "0083_session_last_usage.sql",
        "514f8a823ff1f5e1b08863de77637d916df99e6d7b76585dfd82b57bd5f2e636",
    ),
    (
        "0082_provider_browser_shares.sql",
        "2e0f0d1d919a8b3505d3125271a0782052694032e25a119590ddb84f68804e2a",
    ),
    (
        "0081_provider_legacy_browsers.sql",
        "85640d642370ac2d69786f53c61956b8e6085905b49f9f3c81cbf0919e9cc34a",
    ),
    (
        "0080_session_widget_interactions.sql",
        "8a58022763ca605bbcdddeba0063cbe94f1eeca1d90e0c3e00f4ca2cb971b76c",
    ),
    (
        "0079_browser_placements.sql",
        "f96b7ab49c205b034c3b13f0a074128058545a3750940845fd013cadddce7588",
    ),
    (
        "0078_session_widgets.sql",
        "7c646ab7bfe1a55b6869da986387229586ff788dfc58541ecef7b4ba728fe0fd",
    ),
    (
        "0077_task_notifications.sql",
        "03a0fd2dd1eecaef9e3f2ca412bce80d8a6a397163a163b374663c8ed7e7adcf",
    ),
    (
        "0076_transcript_anchors.sql",
        "78ec90e353c869baf29657f26636cf7e554816a05f1f1c0cdaa8410095c73d3e",
    ),
    (
        "0075_provider_usage_server_tools.sql",
        "aaace78ba47910f210bf07cecd85510c882263fded803ec2b8532c7ad241b150",
    ),
    (
        "0074_session_trash.sql",
        "ec31377c7d7c14b1c316991d7889485aed28215547e6719d01b6c4c2e0ec68f0",
    ),
    (
        "0073_managed_review_sources.sql",
        "06f7c99884728a386066c88dcb6e82dda92b430907ed8915171eb3510d6cca6f",
    ),
    (
        "0072_managed_review_inputs.sql",
        "0f5c7f70c832327e57637e9cd4187443487d03644acd052761c4fdee05890e99",
    ),
    (
        "0071_provider_session_transition_commits.sql",
        "a68327cd66f5b1784d80e920da95669f0870293be195d57346d7375ccfd6f66f",
    ),
    (
        "0070_provider_session_transition_stops.sql",
        "b854379d745dddfa54765bfb195c36ad2c3e83f5c66fadb6abd7e76c53b183b3",
    ),
    (
        "0069_provider_session_transitions.sql",
        "3b571504c09c7e2b257e7014beeee7ad7c6d48218651afd6a6182c521b043e66",
    ),
    (
        "0068_provider_account_stops.sql",
        "03a910155d73a25810f331d44bb15365ab55fc1f717ab7ac4d5b9eea44a8b981",
    ),
    (
        "0067_provider_native_generations.sql",
        "47fae9a93007ddf554e974b43425193db7baf97cfaaee09606a5096cd9980f2c",
    ),
    (
        "0066_provider_login_operations.sql",
        "1783f99fa0baf50fd7e6b8d80ab1029565362b27f956e837d10cd8b2dfeb8b90",
    ),
    (
        "0065_provider_grant_routes.sql",
        "020346acd973ca740e91eda5690999396f5a43bab6a30b102603db80fc757d0f",
    ),
    (
        "0064_provider_account_grants.sql",
        "47e6dc49c15aa0cf888c8421e374d4132889e3fb984584671da97f043d2213e7",
    ),
    (
        "0063_provider_accounts.sql",
        "8c0c4d522409af38789db6c4f9a8c0a122774064f1ce30a914e4a2432cae6d1d",
    ),
    (
        "0062_managed_call_dismissal.sql",
        "f18cbf45a51affa4822e79f1bdef8006784607082da5187f9507bd3d736cae07",
    ),
    (
        "0061_agent_api_operations.sql",
        "c44c52215b76d3cdc6577fba9c562feeec159bb4fb656df936b52cee78a1804c",
    ),
    (
        "0060_user_preferences.sql",
        "7c997785347c87aad5a87f6211b2cf43671820343a1bf15338cb99c4b2242d98",
    ),
    (
        "0059_folder_defaults.sql",
        "5dfb11b2dcc435496d69af7c415b8e7bb29f73d3f44b3aedb5f0469db9265234",
    ),
    (
        "0058_managed_agent_calls.sql",
        "1d564f001cc4faeef9222043c3ed73592a4ea9272933c322a9470ee4457d8c1e",
    ),
    (
        "0057_workspace_documents.sql",
        "b23f9731bfef6b54b9265c836e25c2f957699a81311ae91ed73b84103b1b0f51",
    ),
    (
        "0056_draft_documents.sql",
        "f2817b491ccde8364f2c4c397fc0a3db5f40794dbbad95dca98ff4b7122e659f",
    ),
    (
        "0055_cardea_operations.sql",
        "9cbfb5581f4d538b0af3d7961d67881f7011b96cfc8761f150d29b8a8e0709fd",
    ),
    (
        "0054_browser_device_bindings.sql",
        "0846d2bc278066331382cf207c354b1a9f02f86892079243ddda5b516adf3d8d",
    ),
    (
        "0053_session_execution_binding.sql",
        "182b8691a93a23d0a167f4534353c9e7f724eabf59b3b88250a4e00af33bc7a4",
    ),
    (
        "0052_usage_execution_machines.sql",
        "34ab51ebec1aebe9f3ff7e1f7fc0803cfb85c3c0cc33067bd8c8b3260a3dd408",
    ),
    (
        "0051_plugin_install_staging_resolutions.sql",
        "e831e04f9fc19633d25bdd01250db7b4297ac70f3beae58ae508c0b79b0f090c",
    ),
    (
        "0050_session_folders.sql",
        "a56258ad44f826b0500c52b58f6873c1dfac98e7832bf953b5b1febf3af8b948",
    ),
    (
        "0049_plugin_install_machine_receipts.sql",
        "ce8ee255ac026d5ff1afca688d7dc37b9b190e6e18644f0ad5f0ab9df5871890",
    ),
    (
        "0048_plugin_install_operations.sql",
        "24c92d06a18f32b3c107bf4e76447f3222feec55bc0ea62ba8a56fde78110fc5",
    ),
    (
        "0047_telemetry_binding_journal.sql",
        "28f07caec219a062912dbd70a8509bcbea61aaab37041c620209a5b7c8eab0e0",
    ),
    (
        "0046_core_security_authority.sql",
        "af17fd40ab38e2f56ce6d9eacbf1f6bc4c8a4031b46e81169ceff1c9a9704d49",
    ),
    (
        "0044_plugin_uninstall_operations.sql",
        "54740b9355908a0fc531258147cbe8a2ee201fe22c707fca7a8d0caea17b357a",
    ),
    (
        "0034_baseline.sql",
        "b66deb3964b2bd6ef80c81407caa76463ba2a7173e344b6219986fcc5868c373",
    ),
    (
        "0035_passkey_session_refresh.sql",
        "be13646b8368d1e519faf6a7d241a7f4b815a814e92ffd403fb34d58b0b86170",
    ),
    (
        "0036_passkey_reauth_interval.sql",
        "facb5411f50a2ca2f56032d89bfc50e1fb5dea59800d1957ba45b11ec18d59f5",
    ),
    (
        "0037_user_device_sessions.sql",
        "bd1cfc10078f7927d9e802fd6b9ec7dfaaa1151a66e5176e66636f9d99e25b27",
    ),
    (
        "0038_session_auth_deadlines.sql",
        "863dab2d644db009484c5a374b9e428e797f17bb7b2e831eb9ace6a5230c0796",
    ),
    (
        "0039_passkey_verification_frequency.sql",
        "45993509a173e58c7f3fdddef62e4246093375f0de1cf0006bc4475e555ac4c7",
    ),
    (
        "0040_session_primary_auth_method.sql",
        "17f7251986496f5f87ad514aaf37b8c770690d540b02d8f9ad92d9822b133865",
    ),
    (
        "0041_auth_capacity.sql",
        "de54f933e0868c9ee5a8c470dab5ebcda65d70cd28371062dca0c729b044741a",
    ),
    (
        "0042_external_passkey_ceremonies.sql",
        "35db4fea677f551e76fdf142909adaa13f9d575912bd5f91686b6d02cf60db2a",
    ),
    (
        "0043_generic_provider_actions.sql",
        "3bd9b415a7383131c7a86270678457c8dba7c17799f46058b588b0b557b60d44",
    ),
    (
        "0045_plugin_uninstall_resolutions.sql",
        "c8a058582dae2421c2997598ba6b49962bbf3214fc4648ecbd47b7dd83852a23",
    ),
    (
        "0086_wait_cache_observation.sql",
        "d67debb361744d49e23a5f901bb78d79c86376ce54f38f03915ffdf3ea8a71a1",
    ),
    (
        "0087_managed_call_owner_turn.sql",
        "bafc2413dfcc68927f37cc0a32d306377c447ccee7c9e1bc9be49318e0256927",
    ),
    (
        "0088_managed_call_notices.sql",
        "7e3ba0853af9988a1b2ae6d874f84ba206a06318c7d02b707a3ac0949c4f62e4",
    ),
    (
        "0089_prompt_dispatches.sql",
        "e8811cbc6138dd72447b9119f5d7695f8685370e0e6b94a70d0c1a805989d150",
    ),
    (
        "0090_provider_account_reset_schedules.sql",
        "7e6c0aa8017a34628f1698681f37de01f266ba4d38df4f6b53a675432cd6997e",
    ),
    (
        "0091_prompt_dispatches_undelivered_retired.sql",
        "674000faf46525ee375168b4945421a699d02ce6ab8308c81abeba3e99b67968",
    ),
    (
        "0092_browser_pending_navigations.sql",
        "759d4d29d8f7d02c5878c6fe345085b1f29f043c01f79c53f3dc095f9ea9a5fb",
    ),
    (
        "0093_session_lineage.sql",
        "7d619f1e981737083a24560cb2dd7eb45f439626dfddccdf0182acd35e99e482",
    ),
    (
        "0094_fork_turns_and_receipts.sql",
        "44e7a0b50fbf71727a791a2657841b81480768ce1c62e4bee5ef2482c4be99f7",
    ),
    (
        "0095_turn_cache_facts.sql",
        "033b43f1d4a0f9b4b1759e0d45a70570fadb25dbcbc8e8ad21be434884442ef2",
    ),
    (
        "0096_turn_cache_facts_null_unmetered_cache_write.sql",
        "ee3dc70be22a12dbd270a9531a8bba1cd3634500944846fce36c190386c7e882",
    ),
    (
        "0097_draft_trash_meta.sql",
        "a923f1f482d3161a9138c9977a433263c5f0cc5511814c62f0acb0e4e218ed00",
    ),
];
const PUBLISHED_SQLITE_MIGRATIONS: &[(&str, &str)] = &[
    (
        "0133_session_births.sql",
        "e0495864a2114e87224ec92c535429b60a658e532a18f29e0286817fe169f030",
    ),
    (
        "0132_session_purges.sql",
        "77f97dad156bc73d4aa6c99567ec9dad8f74244f6469726d254f75c2fe3f3cf0",
    ),
    (
        "0131_library_moved.sql",
        "3ed6d73166837412062a1ef5eae0e058362e5378bf01b6999cde076b8c6b2325",
    ),
    (
        "0130_provider_account_unobserved_files.sql",
        "c752bc224362b733fba772be20015b3f0471d3dd7331079cdcf667670dc601b9",
    ),
    (
        "0129_provider_account_restores.sql",
        "d601c1a04076868eebcc2170f381db3453690523a7c5775e3be953d8c2a078bd",
    ),
    (
        "0128_session_work_leases.sql",
        "2d35e294e541c905f9576bb786d459961b2dab2c499ad46079d2bfc9931c30ad",
    ),
    (
        "0127_session_draft_transfers.sql",
        "1195ed49b1b178afc9ffe07ac811679819e1a640c6f985605363c6ea1465d288",
    ),
    (
        "0126_cleared_native_conversations.sql",
        "d5d42d3a3bfc6df459e47def98a77bd3a9830e6a973fb13be7810bdf9ef53fb9",
    ),
    (
        "0125_session_reservations.sql",
        "090264ce0500abad98046f889ffa0637356dae2b645f8efe2626e001fb2e6db1",
    ),
    (
        "0124_cardea_v4_receipt_expiry.sql",
        "caad65d9af39994976fcc57a0314169c281ee475870481e908654cf2f6c3bf82",
    ),
    (
        "0123_project_environments.sql",
        "ca8d975373a9db64d53e28bb5f1e7f8f914c827d1e38df64e7d67754b6f8d472",
    ),
    (
        "0122_p10_management_plane.sql",
        "4c8f08b7a1d2764e96094cbdaff946a0059a30d182020541a588cd83b49a1234",
    ),
    (
        "0121_p10_admission_enforcement.sql",
        "d92ca1d1bbce12069d0eebbd630386278ad6b82f6928c1fc7532bf04a12b528c",
    ),
    (
        "0120_supply_p9b.sql",
        "0057983ae9f4f2f030736c3c3cbdeeff472c4f2e9e9d9e5914b96a6e81a94d2a",
    ),
    (
        "0119_pi_dispatch_reservations.sql",
        "0fd7ef0007772704acc2a7aef3d5f74ac05f5a94d040605e2c565ca4ad9b02b9",
    ),
    (
        "0118_model_supply.sql",
        "0831d4053e38febc302fc14a99bfb3b7718f6080204140e6821128556929cc54",
    ),
    (
        "0117_cardea_v4.sql",
        "984b6534290324ea08c228c83ae298be97753b0e9c3780c798e2f05b0270c292",
    ),
    (
        "0116_policy_profiles.sql",
        "6ac3858e1d3ce33c0ccc566be0de6c5ec71c298e0b80693b236e3c51f4d4088d",
    ),
    (
        "0115_identity_links.sql",
        "fc6fb4c3b494ce295e947895bda99ed7c91171245e9f2e709948be03ac091a1e",
    ),
    (
        "0114_stable_agents.sql",
        "2cba9eb35829dec8a60cb7377a9b17cf76e40249f51b67a547aeaa1d228bf278",
    ),
    (
        "0113_portolan_approvals.sql",
        "fbceb176b33fc740b7271e1f133656746f7c654c050310958ecb96955b7a6681",
    ),
    (
        "0112_portolan_continuity.sql",
        "a097a1b19d0ddec9db6e6d785774433dd7764cf46e9d39ed6cbdbdfa2cb0a851",
    ),
    (
        "0111_portolan_proof.sql",
        "3373ffef2bda6891870d0fb9246a2869887883abaa2aaa1fb7384eaada1391e7",
    ),
    (
        "0110_portolan.sql",
        "ebe866e512e61866e9e85cef1dbdb23645d0fdd4b277a9b6e8494439f72caa17",
    ),
    (
        "0109_identity_entitlement_floor.sql",
        "b4dce0a80308870c47220825431e273ea085e4fb15a56b10e38bab6c20a69dfb",
    ),
    (
        "0108_session_owned_work.sql",
        "700ec7e69db854d2579038679e63e7d486cf2bb1895aa98cb71d1a8d8e9ddf69",
    ),
    (
        "0107_account_agent_initiated_use.sql",
        "b5fa379c4dd08192e03b25c80531589d3b3929189723a7fcd7eb6a1cf4381500",
    ),
    (
        "0106_automation_agent_source.sql",
        "50c638ac50db87ed251c9b953b0ae0cc1c423f04f711106ca604d7f8032403f8",
    ),
    (
        "0105_agent_generation.sql",
        "5f331140627a98f24091055a589086effbd24b4b9908d4cd115b9136627a8ad5",
    ),
    (
        "0104_agent_reader_floor.sql",
        "b1d977bed903f7850f7de8f6bb58f61bb887ff232ed2b0994ac90836d58f7e09",
    ),
    (
        "0103_worktree_deletions.sql",
        "0fcf6264b577118dddabb6fc46a5d4d17cf212518bfb93a39bb366668cdec233",
    ),
    (
        "0102_standalone_browsers.sql",
        "2d73238b9ef7ac2cefea4598f2e0d882ae3918d57ff75def7e23831df9e6c3e8",
    ),
    (
        "0101_session_agents.sql",
        "b0d505ca74e9bb84443a43917eaf6e9749b5d8659548331d7bb66637eae8e272",
    ),
    (
        "0100_pinned_doc_plugin_resource.sql",
        "4c5f71f3213144817abe0ff2e30dcdcf62c0be2c268fdc92e671a7e02d750ea1",
    ),
    (
        "0099_session_mutation_receipts.sql",
        "3ad222dd945e63ec55e96b4c9469dcdf14f8e72879add8bc537412b73fa0000a",
    ),
    (
        "0098_pinned_doc_request_feedback.sql",
        "783039f3320feff6ed539b7f2c7b2d0f7a1e44617eacb126b6570558814eb9c7",
    ),
    (
        "0097_widget_delivery_settlement.sql",
        "506f5732468af1cf44fef9015d98e6f7da7d996a00c3fc2ed35d7e627f34a458",
    ),
    (
        "0096_route_receipts.sql",
        "0200a303046dc1971cf3869044099fbf03bfd439ecc0e209bc136039ecd05671",
    ),
    (
        "0073_native_conversation_purges.sql",
        "62a841253ad8c028272846d53d82f85806269b885d8829f0d48a6546917ac10f",
    ),
    (
        "0074_turn_cache_resume_attribution.sql",
        "39b7c0957042f723a276b1ff9d90ec5c4dd03cbe8242a182bcc89bebe1ab39d9",
    ),
    (
        "0075_session_widget_html_versions.sql",
        "a5ab75445f6fe644a412b23a4c2fe57098eb97f9b35522bf94ee7fc8b3b98142",
    ),
    (
        "0076_session_widget_clears.sql",
        "7e09a622a1f84509463432dd6f298adadfe3a89001ace5cb71505b14abfbd2e5",
    ),
    (
        "0077_session_widget_html_stages.sql",
        "cbdc1e577a513cb94f1c6fe2374f4276ad2dbae991f662c6a316b79cadbeedd3",
    ),
    (
        "0078_session_widget_html_stage_chunks.sql",
        "133408810211c59c6f25bedd9cdda2b09ea81a7ed16b71decb83f782a67591a6",
    ),
    (
        "0079_background_commands.sql",
        "2c38a0b3d5bde61caea16489391e0c800df7673c2c02b82eb268651db067123b",
    ),
    (
        "0080_subagents.sql",
        "efbacceb2759a179a0437128c2968b9ca1b54c5697f9904a0f60c5b785954c60",
    ),
    (
        "0081_swarms.sql",
        "231a00ca04cafaf387db7a23fb66d767c6771160d6fa8acd276f31041e38206c",
    ),
    (
        "0082_automations.sql",
        "06746e179a7819aac06ba0c883d98e541dfd9783a3037ab2815b94713406bad2",
    ),
    (
        "0083_experiments.sql",
        "ecf900843c92535e2e8502606deeb5c98e5583099da6a60a8b4da4be69231295",
    ),
    (
        "0084_workflows.sql",
        "417f562e5ff894f4f8f45a472e0d8d62019a9edb759ef21a0f0abc3d76bd159d",
    ),
    (
        "0095_session_restore_projections.sql",
        "499a4dfe12d7ba9f65c3d2f6631427c6f151d364693cede6eac03713025b3d94",
    ),
    (
        "0094_session_activity_index.sql",
        "31e7caafb7c05ed6c6eec94ddebb3de1f73c2b1ed4b2ef4bad8e8699afd90fb5",
    ),
    (
        "0093_session_pinned_docs.sql",
        "cd6b9fc83c4356e2b5d51549dbfa084aa5105ee7b079d4725fd3f924786f706f",
    ),
    (
        "0092_session_active_spec.sql",
        "632d3d0193493466576196db4a19e2e345717a737ed033756f8da94161e5047a",
    ),
    (
        "0091_doc_translation_cache.sql",
        "55b75c3f9b80925894ba07fcd2164ebe5a691ef9bf906ef0854c6aca3382aa6d",
    ),
    (
        "0090_provider_native_login_renewals.sql",
        "0e27e1eb9b35e7f714914b922148fd724abc861911d3455b9754f3f610a58c62",
    ),
    (
        "0089_serialized_account_requirements.sql",
        "92e10d5a39453b3422bdfb38ac4bff56ac55469b8dedb2d209646cd34026af9d",
    ),
    (
        "0088_session_colocated_failure.sql",
        "29e89b9913a501dc291e20e5bce8eebc3a7eb692d7846156fed66116bd35e55a",
    ),
    (
        "0087_session_tasks.sql",
        "e36b77ed744097e614bfb80c3cc7bbc4bd68e38f3b8174f02e852fc8fc3b825d",
    ),
    (
        "0086_session_cache_events.sql",
        "4c5b66714c944601ce43bfe8bcedd51de761b9e6201eea358a706ee51635a7e4",
    ),
    (
        "0085_peer_watches.sql",
        "5e349a1ba63020865e0849d7708701ee60365bf553c28c7af84db4632086a16d",
    ),
    (
        "0059_provider_account_controls.sql",
        "5644e9b47d55e1e1d054e1c0f8f9460047e9161d9a3b3218c94971315da8a4f6",
    ),
    (
        "0058_subagent_events.sql",
        "7d989793ebfe1eeedf3ff74460e2c0cdb23c88806e587eea73ba99bb19b362b3",
    ),
    (
        "0057_session_last_usage.sql",
        "b2df2236d34f48e1dd64e42df7c3746f781ace0912eefa8002523c6dbedd2771",
    ),
    (
        "0056_provider_browser_shares.sql",
        "2e0f0d1d919a8b3505d3125271a0782052694032e25a119590ddb84f68804e2a",
    ),
    (
        "0055_provider_legacy_browsers.sql",
        "85640d642370ac2d69786f53c61956b8e6085905b49f9f3c81cbf0919e9cc34a",
    ),
    (
        "0054_session_widget_interactions.sql",
        "8a58022763ca605bbcdddeba0063cbe94f1eeca1d90e0c3e00f4ca2cb971b76c",
    ),
    (
        "0053_browser_placements.sql",
        "f96b7ab49c205b034c3b13f0a074128058545a3750940845fd013cadddce7588",
    ),
    (
        "0052_session_widgets.sql",
        "7c646ab7bfe1a55b6869da986387229586ff788dfc58541ecef7b4ba728fe0fd",
    ),
    (
        "0051_task_notifications.sql",
        "03a0fd2dd1eecaef9e3f2ca412bce80d8a6a397163a163b374663c8ed7e7adcf",
    ),
    (
        "0050_transcript_anchors.sql",
        "6a688157c22f7a265e334213480271fdae3f20432398cfc84f51a2d129fe4d2b",
    ),
    (
        "0049_provider_usage_server_tools.sql",
        "f0f66d435da4bb21ce700d8fc4d2d632bad40fa90ba36c3dd9ff87a77f3f7435",
    ),
    (
        "0048_session_trash.sql",
        "ebfd2b894af41f0d3af6ac5c041cc15e7bc9f1a0e39d3adc862903372d502727",
    ),
    (
        "0047_managed_review_sources.sql",
        "38f5bece4914eb33fe8e99d2c69415c6a40dc94f4a2f4f45ce748051f8131cc8",
    ),
    (
        "0046_managed_review_inputs.sql",
        "ad40e8a846def07cdac7d2a32d9b416e39315ddae40ae77d91773ca8dbbf6983",
    ),
    (
        "0045_provider_session_transition_commits.sql",
        "a68327cd66f5b1784d80e920da95669f0870293be195d57346d7375ccfd6f66f",
    ),
    (
        "0044_provider_session_transition_stops.sql",
        "b854379d745dddfa54765bfb195c36ad2c3e83f5c66fadb6abd7e76c53b183b3",
    ),
    (
        "0043_provider_session_transitions.sql",
        "3b571504c09c7e2b257e7014beeee7ad7c6d48218651afd6a6182c521b043e66",
    ),
    (
        "0042_provider_account_stops.sql",
        "03a910155d73a25810f331d44bb15365ab55fc1f717ab7ac4d5b9eea44a8b981",
    ),
    (
        "0041_provider_native_generations.sql",
        "2267eeba8fd59adaeee25898e0936156241cb269078636c577117536f92a422d",
    ),
    (
        "0040_provider_login_operations.sql",
        "1783f99fa0baf50fd7e6b8d80ab1029565362b27f956e837d10cd8b2dfeb8b90",
    ),
    (
        "0039_provider_grant_routes.sql",
        "020346acd973ca740e91eda5690999396f5a43bab6a30b102603db80fc757d0f",
    ),
    (
        "0038_provider_account_grants.sql",
        "47e6dc49c15aa0cf888c8421e374d4132889e3fb984584671da97f043d2213e7",
    ),
    (
        "0037_provider_accounts.sql",
        "8c0c4d522409af38789db6c4f9a8c0a122774064f1ce30a914e4a2432cae6d1d",
    ),
    (
        "0036_managed_call_dismissal.sql",
        "f18cbf45a51affa4822e79f1bdef8006784607082da5187f9507bd3d736cae07",
    ),
    (
        "0035_agent_api_operations.sql",
        "2f11dadc50d2b88f370c28d461b7d92699ed189e58f909bd4ce52fc5d2ab150e",
    ),
    (
        "0034_user_preferences.sql",
        "7c997785347c87aad5a87f6211b2cf43671820343a1bf15338cb99c4b2242d98",
    ),
    (
        "0033_folder_defaults.sql",
        "5dfb11b2dcc435496d69af7c415b8e7bb29f73d3f44b3aedb5f0469db9265234",
    ),
    (
        "0032_managed_agent_calls.sql",
        "d0299feae5d5716bd3838f885a00b8070bf1a975cf6f04cd63b4978b68c55e30",
    ),
    (
        "0031_workspace_documents.sql",
        "b23f9731bfef6b54b9265c836e25c2f957699a81311ae91ed73b84103b1b0f51",
    ),
    (
        "0030_draft_documents.sql",
        "f2817b491ccde8364f2c4c397fc0a3db5f40794dbbad95dca98ff4b7122e659f",
    ),
    (
        "0029_cardea_operations.sql",
        "401a6dfb9f62d8907dc38a2cc7e20d07ebc3ced2bbb60cc8822b0f542d09e33a",
    ),
    (
        "0028_browser_device_bindings.sql",
        "77922dd8099157fc80e56cd719af7ca356ec55059876dbb40482c15f7d058b77",
    ),
    (
        "0027_session_execution_binding.sql",
        "8f8e3e2f9170eccf55359217fbbb1a7ff71813a66b9af5e25a5b98b71e2d5cc5",
    ),
    (
        "0026_usage_execution_machines.sql",
        "34ab51ebec1aebe9f3ff7e1f7fc0803cfb85c3c0cc33067bd8c8b3260a3dd408",
    ),
    (
        "0025_plugin_install_staging_resolutions.sql",
        "4822724e2224261c10cadd2aca504f97510aacf6b12694f6ebd1588b2f6b6196",
    ),
    (
        "0024_session_folders.sql",
        "8035a0697405d131aa7601517f1fbfa2fb30590d78abe20d54ae1adbbd0c92ea",
    ),
    (
        "0023_plugin_install_machine_receipts.sql",
        "643ba9c1d35f94a25a7a419c098e914b8dae781e9b5658dc51fe6b1204eeb631",
    ),
    (
        "0022_plugin_install_operations.sql",
        "9e83dcda212742624a60120f2f16e395dd0ed4bfd5a87153c9e8a48a67bf9665",
    ),
    (
        "0021_telemetry_binding_journal.sql",
        "ddb740044b79fdcd98339009c4f50b558cf485ece35ab716382b5bda42180b73",
    ),
    (
        "0020_core_security_authority.sql",
        "524e1685797be55ce50241c509c655848d56d7f25175a2368364ce7af3c9d30e",
    ),
    (
        "0018_plugin_uninstall_operations.sql",
        "6ca6c33124de0fbaef4cae876008541273247ee5faab565a22b87bd6844199a9",
    ),
    (
        "0008_baseline.sql",
        "07b0d27ab6eeb8b8ece01505b387abc4bbb28fc36ee977f92820589cce4f7da9",
    ),
    (
        "0009_passkey_session_refresh.sql",
        "17721aa588d1e06bcfc903b5773755584edf640858e5ec591c00c3eb0f90f104",
    ),
    (
        "0010_passkey_reauth_interval.sql",
        "6d1bf69955046a8fbe8a5115ad192a089019a7b663249b941847682d926b740c",
    ),
    (
        "0011_user_device_sessions.sql",
        "e678ec9e58f7266c615b33094636077e7b963b8098e1725e7314774d5028b7ca",
    ),
    (
        "0012_session_auth_deadlines.sql",
        "528c9e20def9be826e7176e16301a4c1dfcb7d1131bf22902738ce664254b740",
    ),
    (
        "0013_passkey_verification_frequency.sql",
        "4abb3409463377fa4422113a82601cb0080f7bff2b94ab8ef7a82e39dc1d86eb",
    ),
    (
        "0014_session_primary_auth_method.sql",
        "83171f8df96ec003b2447643cd67b698370cc06af338f64d1e2ac0e6587ceb31",
    ),
    (
        "0015_auth_capacity.sql",
        "18267cbafe8c1b633bd91938739c5098a71e0a8f11fccee226022de074e832bb",
    ),
    (
        "0016_external_passkey_ceremonies.sql",
        "86158d233ffb5a5e4764defee6599d5262ae2a6b07c56fa52261589cb342e2ae",
    ),
    (
        "0017_generic_provider_actions.sql",
        "88f5de5cf290331ba2974ac2051a85a40cb2ffbef644c46f582f4e13a1038226",
    ),
    (
        "0019_plugin_uninstall_resolutions.sql",
        "2b9901c8d32101fbea07bb21d7830ae2af88dc6c22ab2102dd1ee5635d30424b",
    ),
    (
        "0060_wait_cache_observation.sql",
        "c70b72caff417816f62e944d902bf16bae0a036083708f1b8776f2e8f219ff77",
    ),
    (
        "0061_managed_call_owner_turn.sql",
        "14af0d5850ecd5cfafbe9c3d9c7ec548f72dc184c8fe3b10e10475f574437e30",
    ),
    (
        "0062_managed_call_notices.sql",
        "d4dc23eb023ab29ff0f44105add12a0aa9f42b4730b571a061c23ab6cd5e50a4",
    ),
    (
        "0063_prompt_dispatches.sql",
        "e8811cbc6138dd72447b9119f5d7695f8685370e0e6b94a70d0c1a805989d150",
    ),
    (
        "0064_provider_account_reset_schedules.sql",
        "1efb1b8c501e20fb330707ba74ef130d306d2b00c2453202a20390f9a77b8bac",
    ),
    (
        "0065_prompt_dispatches_undelivered_retired.sql",
        "27e1ec4c6f7f9033f22ebaa67fda77176783e4675ae1f636d2b664f8295ab64b",
    ),
    (
        "0066_browser_pending_navigations.sql",
        "759d4d29d8f7d02c5878c6fe345085b1f29f043c01f79c53f3dc095f9ea9a5fb",
    ),
    (
        "0067_session_lineage.sql",
        "e25ccbd0603dab2d178aa714a799ba0d89e6fbfa40aaeb1ee45e89e84e05659e",
    ),
    (
        "0068_fork_turns_and_receipts.sql",
        "ee65a44aa66366f78f022f81044e7ca1600ce3596a69d751feedff677becaf50",
    ),
    (
        "0069_turn_cache_facts.sql",
        "12abb2a5ccf9978b9fcb432498e83ba3cb1f15cde1548fe3707ee636d6e50720",
    ),
    (
        "0070_turn_cache_facts_null_unmetered_cache_write.sql",
        "ee3dc70be22a12dbd270a9531a8bba1cd3634500944846fce36c190386c7e882",
    ),
    (
        "0071_draft_trash_meta.sql",
        "456266d0e5fd03b7c9e1f828831ff21a60231ed1f2757f44e221655c304b39c4",
    ),
    (
        "0072_events_count_index.sql",
        "396992081e1b311e438e3b5c2e5dfb156e412b338b43bffd82c9da6b8330f155",
    ),
];

fn assert_published_migrations_are_immutable(
    directory: &std::path::Path,
    published: &[(&str, &str)],
) {
    let mut seen = 0;
    for entry in std::fs::read_dir(directory).expect("read migrations") {
        let entry = entry.expect("migration entry");
        if entry.path().extension() != Some(std::ffi::OsStr::new("sql")) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let expected = published
            .iter()
            .find_map(|(candidate, digest)| (*candidate == name).then_some(*digest))
            .unwrap_or_else(|| {
                panic!("{name} has no published checksum; register it before deploy")
            });
        let bytes = std::fs::read(entry.path()).expect("read migration");
        let actual = format!("{:x}", sha2::Sha256::digest(bytes));
        assert_eq!(actual, expected, "published migration {name} was modified");
        seen += 1;
    }
    assert_eq!(seen, published.len(), "a registered migration is missing");
}

#[test]
fn published_postgres_migrations_are_immutable() {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    assert_published_migrations_are_immutable(&directory, PUBLISHED_POSTGRES_MIGRATIONS);
}

#[test]
fn published_sqlite_migrations_are_immutable() {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations/sqlite");
    assert_published_migrations_are_immutable(&directory, PUBLISHED_SQLITE_MIGRATIONS);
}

#[test]
fn doc_translation_cache_and_session_active_spec_migrations_have_backend_parity() {
    for (postgres, sqlite) in [
        (
            include_str!("../migrations/0116_doc_translation_cache.sql"),
            include_str!("../migrations/sqlite/0091_doc_translation_cache.sql"),
        ),
        (
            include_str!("../migrations/0117_session_active_spec.sql"),
            include_str!("../migrations/sqlite/0092_session_active_spec.sql"),
        ),
        (
            include_str!("../migrations/0157_provider_account_restores.sql"),
            include_str!("../migrations/sqlite/0129_provider_account_restores.sql"),
        ),
        (
            include_str!("../migrations/0158_provider_account_unobserved_files.sql"),
            include_str!("../migrations/sqlite/0130_provider_account_unobserved_files.sql"),
        ),
    ] {
        // SQLite's INTEGER (including timestamps) is 64-bit.
        assert_eq!(postgres.replace("BIGINT", "INTEGER"), sqlite);
    }
}

#[test]
#[allow(clippy::too_many_lines)] // One migration fixture verifies preservation and both new constraints.
fn sqlite_generic_provider_actions_migration_preserves_rows_and_accepts_plugin_ids() {
    let connection = rusqlite::Connection::open_in_memory().expect("open SQLite database");
    connection
        .execute_batch(
            r"
            CREATE TABLE scheduled_provider_actions (
                provider TEXT PRIMARY KEY CHECK (provider IN ('codex', 'xai')),
                action TEXT NOT NULL CHECK (action = 'rate_limit_reset'),
                fire_at_ms INTEGER NOT NULL,
                idempotency_key TEXT NOT NULL,
                attempt_count INTEGER NOT NULL DEFAULT 0,
                next_attempt_at_ms INTEGER
            );
            CREATE TABLE provider_action_logs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                provider TEXT NOT NULL CHECK (provider IN ('codex', 'xai')),
                action TEXT NOT NULL CHECK (action = 'rate_limit_reset'),
                trigger TEXT NOT NULL CHECK (trigger IN ('manual', 'scheduled')),
                status TEXT NOT NULL CHECK (
                    status IN ('scheduled', 'started', 'retrying', 'succeeded', 'failed', 'unknown', 'cancelled')
                ),
                phase TEXT NOT NULL,
                message TEXT NOT NULL,
                credit_id TEXT,
                idempotency_suffix TEXT,
                created_at_ms INTEGER NOT NULL
            );
            CREATE INDEX provider_action_logs_created_idx
                ON provider_action_logs(created_at_ms DESC);
            INSERT INTO scheduled_provider_actions VALUES
                ('codex', 'rate_limit_reset', 100, 'codex-reset', 2, 200);
            INSERT INTO provider_action_logs
                (id, provider, action, trigger, status, phase, message, created_at_ms)
            VALUES (41, 'xai', 'rate_limit_reset', 'scheduled', 'succeeded', 'done', 'ok', 100);
            ",
        )
        .expect("create predecessor Provider-action schema");
    connection
        .execute_batch(include_str!(
            "../migrations/sqlite/0017_generic_provider_actions.sql"
        ))
        .expect("apply generic Provider-action migration");

    let preserved: (String, i64) = connection
        .query_row(
            "SELECT idempotency_key, attempt_count FROM scheduled_provider_actions \
             WHERE provider = 'codex'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("read preserved scheduled Provider action");
    assert_eq!(preserved, ("codex-reset".to_owned(), 2));
    let preserved_log: String = connection
        .query_row(
            "SELECT provider FROM provider_action_logs WHERE id = 41",
            [],
            |row| row.get(0),
        )
        .expect("read preserved Provider action log");
    assert_eq!(preserved_log, "xai");

    connection
        .execute(
            "INSERT INTO scheduled_provider_actions \
             (provider, action, fire_at_ms, idempotency_key, next_attempt_at_ms) \
             VALUES ('future-reset', 'rate_limit_reset', 300, 'future-reset', 300)",
            [],
        )
        .expect("insert a plugin-declared reset provider");
    connection
        .execute(
            "INSERT INTO provider_action_logs \
             (provider, action, trigger, status, phase, message, created_at_ms) \
             VALUES ('future-reset', 'rate_limit_reset', 'scheduled', 'scheduled', 'queued', 'ok', 300)",
            [],
        )
        .expect("insert a plugin-declared Provider action log");
    let next_log_id: i64 = connection
        .query_row(
            "SELECT id FROM provider_action_logs WHERE provider = 'future-reset'",
            [],
            |row| row.get(0),
        )
        .expect("read plugin-declared Provider action log");
    assert_eq!(
        next_log_id, 42,
        "AUTOINCREMENT sequence must survive rebuild"
    );

    for provider in [
        "",
        "Future",
        "-future",
        "future-",
        "future--reset",
        "future_reset",
    ] {
        assert!(
            connection
                .execute(
                    "INSERT INTO scheduled_provider_actions \
                     (provider, action, fire_at_ms, idempotency_key, next_attempt_at_ms) \
                     VALUES (?1, 'rate_limit_reset', 400, ?1, 400)",
                    [provider],
                )
                .is_err(),
            "database accepted invalid Provider action id {provider:?}"
        );
    }
    let oversized_provider = "a".repeat(65);
    assert!(
        connection
            .execute(
                "INSERT INTO provider_action_logs \
                 (provider, action, trigger, status, phase, message, created_at_ms) \
                 VALUES (?1, 'rate_limit_reset', 'scheduled', 'scheduled', 'queued', 'bad', 400)",
                [&oversized_provider],
            )
            .is_err(),
        "database accepted an oversized Provider action id"
    );
}

#[test]
fn sqlite_passkey_frequency_migration_tightens_retired_values() {
    let connection = rusqlite::Connection::open_in_memory().expect("open SQLite database");
    connection
        .execute_batch(
            "CREATE TABLE users (id TEXT PRIMARY KEY, passkey_reauth_interval_ms INTEGER NOT NULL);\
             INSERT INTO users VALUES\
             ('a', 14400000), ('b', 28800000), ('c', 43200000),\
             ('d', 86400000), ('e', 259200000), ('f', 604800000),\
             ('g', 1209600000);",
        )
        .expect("create predecessor Passkey schema");
    connection
        .execute_batch(include_str!(
            "../migrations/sqlite/0013_passkey_verification_frequency.sql"
        ))
        .expect("apply Passkey verification frequency migration");

    let mut statement = connection
        .prepare("SELECT passkey_verification_interval_ms FROM users ORDER BY id")
        .expect("prepare migrated interval query");
    let values = statement
        .query_map([], |row| row.get::<_, i64>(0))
        .expect("query migrated intervals")
        .collect::<Result<Vec<_>, _>>()
        .expect("read migrated intervals");
    assert_eq!(
        values,
        vec![
            14_400_000,
            21_600_000,
            43_200_000,
            86_400_000,
            259_200_000,
            86_400_000,
            86_400_000,
        ]
    );
    assert!(
        connection
            .execute(
                "UPDATE users SET passkey_verification_interval_ms = 604800000 WHERE id = 'a'",
                [],
            )
            .is_err(),
        "retired seven-day values must fail the new database constraint"
    );
}

#[test]
fn sqlite_session_auth_method_migration_preserves_legacy_sessions() {
    let connection = rusqlite::Connection::open_in_memory().expect("open SQLite database");
    connection
        .execute_batch(
            "CREATE TABLE user_sessions (token_hash TEXT PRIMARY KEY);\
             INSERT INTO user_sessions VALUES ('legacy');",
        )
        .expect("create predecessor session schema");
    connection
        .execute_batch(include_str!(
            "../migrations/sqlite/0014_session_primary_auth_method.sql"
        ))
        .expect("apply session authentication method migration");

    let legacy: Option<String> = connection
        .query_row(
            "SELECT primary_auth_method FROM user_sessions WHERE token_hash = 'legacy'",
            [],
            |row| row.get(0),
        )
        .expect("read legacy authentication method");
    assert_eq!(legacy, None);
    connection
        .execute(
            "UPDATE user_sessions SET primary_auth_method = 'cardea' WHERE token_hash = 'legacy'",
            [],
        )
        .expect("bind legacy session to a provider");
    assert!(
        connection
            .execute(
                "UPDATE user_sessions SET primary_auth_method = 'Cardea' WHERE token_hash = 'legacy'",
                [],
            )
            .is_err(),
        "provider IDs must retain the canonical login-method shape"
    );
}

#[test]
fn baselines_preserve_predecessor_rollback_ledgers() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let postgres = std::fs::read_to_string(root.join("migrations/0034_baseline.sql"))
        .expect("read PostgreSQL baseline");
    let sqlite = std::fs::read_to_string(root.join("migrations/sqlite/0008_baseline.sql"))
        .expect("read SQLite baseline");
    assert!(postgres.contains("Preserve predecessor rollback compatibility"));
    assert!(sqlite.contains("Preserve predecessor rollback compatibility"));
    assert_eq!(postgres.matches("'legacy compatibility'").count(), 33);
    assert_eq!(sqlite.matches("'legacy compatibility'").count(), 7);
}

#[test]
#[allow(clippy::too_many_lines)] // Keep the populated fixture and its preservation checks together.
fn sqlite_pinned_doc_plugin_resource_migration_preserves_rows_and_enforces_constraint() {
    use rusqlite::types::Value;
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    db.execute_batch(include_str!(
        "../migrations/sqlite/0093_session_pinned_docs.sql"
    ))
    .unwrap();
    db.execute_batch(include_str!(
        "../migrations/sqlite/0098_pinned_doc_request_feedback.sql"
    ))
    .unwrap();
    db.execute_batch(
        "INSERT INTO session_doc_snapshots VALUES
            ('owner', 'current', X'61', 1, 0, 1),
            ('owner', 'previous', X'62', 1, 0, 2);
         INSERT INTO session_pinned_docs VALUES
            ('doc', 'owner', 'session', 'agent', 'unpinned', 'vasco_spec',
             'title', 'agent', 'summary', 'change', 'path', 'message', 'draft',
             'machine', 'branch', 'head', 'closed', 'revision', 'digest',
             'current', 'previous', 1, 'folder', 3, 'card', 4, 5, 6, 1);
         INSERT INTO session_pinned_docs
            (id, owner_user_id, presented_by, source_kind, title, title_source,
             revision_label, snapshot_sha, created_at_ms, updated_at_ms)
            VALUES ('detached', 'owner', 'human', 'draft_ref', 'draft', 'human',
                    'revision', 'previous', 7, 8);",
    )
    .unwrap();
    let rows = |columns: usize| {
        let mut stmt = db
            .prepare("SELECT * FROM session_pinned_docs ORDER BY id")
            .unwrap();
        stmt.query_map([], |row| {
            (0..columns)
                .map(|index| row.get::<_, Value>(index))
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
    };
    let indexes = || {
        let mut stmt = db.prepare("SELECT name, sql FROM sqlite_master WHERE type = 'index' AND tbl_name = 'session_pinned_docs' AND sql IS NOT NULL ORDER BY name").unwrap();
        stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
    };
    let before = rows(29);
    let before_indexes = indexes();
    db.execute_batch(include_str!(
        "../migrations/sqlite/0100_pinned_doc_plugin_resource.sql"
    ))
    .unwrap();
    assert_eq!(rows(29), before);
    assert_eq!(indexes(), before_indexes);
    assert!(
        rows(33)
            .iter()
            .all(|row| row[29..].iter().all(|v| *v == Value::Null))
    );
    assert!(
        db.execute(
            "UPDATE session_pinned_docs SET source_kind = 'plugin_resource' WHERE id = 'doc'",
            []
        )
        .is_err()
    );
    db.execute("UPDATE session_pinned_docs SET source_kind = 'plugin_resource', resource_plugin_id = 'plugin', resource_kind = 'issue', resource_uri = 'uri', resource_key = 'key' WHERE id = 'doc'", []).unwrap();
    for column in [
        "resource_plugin_id",
        "resource_kind",
        "resource_uri",
        "resource_key",
        "title",
        "snapshot_sha",
    ] {
        assert!(
            db.execute(
                &format!("UPDATE session_pinned_docs SET {column} = NULL WHERE id = 'doc'"),
                []
            )
            .is_err()
        );
    }
    for update in [
        "source_kind = 'unknown'",
        "status = 'unknown'",
        "presented_by = 'unknown'",
        "title_source = 'unknown'",
        "snapshot_sha = 'missing'",
        "previous_snapshot_sha = 'missing'",
    ] {
        assert!(
            db.execute(
                &format!("UPDATE session_pinned_docs SET {update} WHERE id = 'doc'"),
                []
            )
            .is_err()
        );
    }
}

#[test]
fn sqlite_session_agents_preserves_predecessor_rows_and_conflict_targets() {
    let c = rusqlite::Connection::open_in_memory().unwrap();
    c.execute_batch("PRAGMA foreign_keys=ON;
       CREATE TABLE sessions(id TEXT PRIMARY KEY,provider TEXT NOT NULL,provider_account_id TEXT NOT NULL,provider_version TEXT NOT NULL,provider_generation_digest TEXT NOT NULL,provider_auth_generation INTEGER,provider_behavior TEXT,config_preferences TEXT,execution_binding TEXT,agent_session_id TEXT,created_at_ms INTEGER);
       CREATE TABLE provider_account_operations(owner_user_id TEXT,operation_id TEXT,PRIMARY KEY(owner_user_id,operation_id));
       CREATE TABLE session_native_conversations(session_id TEXT,native_conversation_id TEXT,PRIMARY KEY(session_id,native_conversation_id));
       CREATE TABLE subagent_events(session_id TEXT);
       CREATE TABLE transcript_anchors(session_id TEXT);
       CREATE TABLE session_experiment_assignments(session_id TEXT,session_created_at_ms INTEGER,experiment_id TEXT,layer TEXT,arm_id TEXT,PRIMARY KEY(session_id,session_created_at_ms,experiment_id));
       CREATE UNIQUE INDEX idx_sea_one_effective_per_layer ON session_experiment_assignments(session_id,session_created_at_ms,layer) WHERE arm_id IS NOT NULL;
       CREATE TABLE experiment_mcp_call_facts(session_id TEXT);
       CREATE TABLE turn_cache_facts(session_id TEXT);
       CREATE TABLE session_cache_events(session_id TEXT);
       CREATE TABLE events(session_id TEXT,seq INTEGER,payload TEXT);
       CREATE INDEX events_context_boundary_idx ON events(session_id,seq DESC) WHERE json_extract(payload,'$.update.sessionUpdate') IN ('context_cleared','context_rolled_over');
       CREATE INDEX events_session_context_marker_idx ON events(session_id,seq DESC,json_extract(payload,'$.update.sessionUpdate')) WHERE json_extract(payload,'$.kind')='update' AND json_extract(payload,'$.update.sessionUpdate') IN ('user_message_chunk','cowboy_fork_origin','context_cleared','context_rolled_over');
       INSERT INTO sessions VALUES ('legacy','codex','default','1','digest',7,NULL,'{}',NULL,'native',5);
       INSERT INTO session_native_conversations VALUES ('legacy','native');
       INSERT INTO session_experiment_assignments VALUES ('legacy',5,'e','prompt','a');").unwrap();
    c.execute_batch(include_str!("../migrations/sqlite/0101_session_agents.sql"))
        .unwrap();
    let agent: (i64,String,i64,String)=c.query_row("SELECT agent_no,provider,provider_auth_generation,agent_session_id FROM session_agents WHERE session_id='legacy'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    assert_eq!(agent, (1, "codex".into(), 7, "native".into()));
    let segment: (i64, i64) = c
        .query_row(
            "SELECT start_seq,agent_no FROM session_agent_segments WHERE session_id='legacy'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(segment, (0, 1));
    c.execute_batch("INSERT INTO session_native_conversations(session_id,native_conversation_id) VALUES ('legacy','native') ON CONFLICT(session_id,native_conversation_id) DO NOTHING;
       INSERT INTO session_experiment_assignments(session_id,session_created_at_ms,experiment_id,layer,arm_id) VALUES ('legacy',5,'e','prompt','a') ON CONFLICT(session_id,session_created_at_ms,experiment_id) DO NOTHING;
       SELECT seq FROM events INDEXED BY events_context_boundary_idx WHERE session_id='legacy' AND json_extract(payload,'$.update.sessionUpdate') IN ('context_cleared','context_rolled_over');
       SELECT seq FROM events INDEXED BY events_session_context_marker_idx WHERE session_id='legacy' AND json_extract(payload,'$.kind')='update' AND json_extract(payload,'$.update.sessionUpdate') IN ('user_message_chunk','cowboy_fork_origin','context_cleared','context_rolled_over');").unwrap();
}

const PUBLISHED_EVALS_SQLITE_MIGRATIONS: &[(&str, &str)] = &[
    (
        "0001_eval_ledger.sql",
        "bbd712aca3755549283c44076fcf1ff44aea3975994bb1ad2e3b0ef75231be9a",
    ),
    (
        "0002_eval_session_rollups.sql",
        "fa6b901d1612d9a88bcf925b779d3182e3e79b2b9e51ccb7c9fda69bcb3ffb63",
    ),
    (
        "0003_evals_read_vela.sql",
        "e9d7eb9a284ada132f04f3aaf854eccf134090eca6dcf0166392311a7fcae056",
    ),
    (
        "0004_session_cache_events.sql",
        "d4de81c498f8451fc7ec180a9a467f76e52ca4172d3c270ee56ed1bfb318f144",
    ),
    (
        "0005_turn_facts.sql",
        "b8fde943236b956c246624b75d2058d50b9c2af719d2725cc279c16f45ca8c1a",
    ),
];

#[test]
fn published_evals_sqlite_migrations_are_immutable() {
    let directory =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations/evals_sqlite");
    assert_published_migrations_are_immutable(&directory, PUBLISHED_EVALS_SQLITE_MIGRATIONS);
}

#[test]
fn eval_ledger_migrations_have_backend_parity() {
    assert_eq!(
        include_str!("../migrations/0127_eval_ledger.sql").replace("BIGINT", "INTEGER"),
        include_str!("../migrations/evals_sqlite/0001_eval_ledger.sql"),
    );
    // The schema is portable. The capture hooks use each backend's trigger
    // syntax and are exercised by the corresponding store tests.
    let schema = |migration: &'static str| {
        migration
            .split_once("-- Backend-specific capture hooks.")
            .unwrap()
            .0
    };
    assert_eq!(
        schema(include_str!("../migrations/0128_eval_session_rollups.sql"))
            .replace("BIGINT", "INTEGER"),
        schema(include_str!(
            "../migrations/evals_sqlite/0002_eval_session_rollups.sql"
        )),
    );
}

#[test]
fn identity_entitlement_floor_has_backend_parity() {
    assert_eq!(
        include_str!("../migrations/0136_identity_entitlement_floor.sql")
            .replace("BIGINT", "INTEGER"),
        include_str!("../migrations/sqlite/0109_identity_entitlement_floor.sql"),
    );
}

#[test]
fn cardea_v4_receipt_expiry_migrations_have_backend_parity() {
    assert_eq!(
        include_str!("../migrations/0151_cardea_v4_receipt_expiry.sql")
            .replace("BIGINT", "INTEGER"),
        include_str!("../migrations/sqlite/0124_cardea_v4_receipt_expiry.sql"),
    );
}

#[test]
fn cardea_v4_migrations_have_backend_parity() {
    assert_eq!(
        include_str!("../migrations/0144_cardea_v4.sql").replace("BIGINT", "INTEGER"),
        include_str!("../migrations/sqlite/0117_cardea_v4.sql")
    );
}

#[test]
fn p10_admission_enforcement_migrations_have_identical_bytes() {
    assert_eq!(
        include_bytes!("../migrations/0148_p10_admission_enforcement.sql"),
        include_bytes!("../migrations/sqlite/0121_p10_admission_enforcement.sql"),
    );
}

#[test]
fn p10_management_plane_migrations_have_identical_bytes() {
    assert_eq!(
        include_bytes!("../migrations/0149_p10_management_plane.sql"),
        include_bytes!("../migrations/sqlite/0122_p10_management_plane.sql"),
    );
}

#[test]
fn sqlite_project_environments_migration_preserves_profiles_and_bindings() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    db.execute_batch(include_str!(
        "../migrations/sqlite/0122_p10_management_plane.sql"
    ))
    .unwrap();
    let digest = "a".repeat(64);
    let insert = |kind: &str, operation: &str| {
        db.execute(
            "INSERT INTO p10_management_profiles VALUES ('owner', ?1, 'slug', 1, '{}', '[]', ?2, FALSE, '', 1, ?3)",
            [kind, &digest, operation],
        )
    };
    insert("call_policy", "one").unwrap();
    assert!(insert("project_environment", "two").is_err());
    let bind = "INSERT INTO p10_profile_bindings VALUES ('owner', 'agent', ?1, 1, 'call_policy', ?2, 1, ?3, 1)";
    db.execute(bind, ["agent", "slug", &digest]).unwrap();
    let indexes = || {
        let mut stmt = db.prepare("SELECT name, sql FROM sqlite_master WHERE type = 'index' AND tbl_name IN ('p10_management_profiles', 'p10_profile_bindings') AND sql IS NOT NULL ORDER BY name").unwrap();
        stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
    };
    let before = indexes();
    db.execute_batch(include_str!(
        "../migrations/sqlite/0123_project_environments.sql"
    ))
    .unwrap();
    assert_eq!(indexes(), before);
    let rows: (i64, i64) = db
        .query_row(
            "SELECT (SELECT COUNT(*) FROM p10_management_profiles WHERE kind = 'call_policy' AND operation_id = 'one'), (SELECT COUNT(*) FROM p10_profile_bindings WHERE target_id = 'agent')",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(rows, (1, 1));
    insert("project_environment", "two").unwrap();
    assert!(insert("unknown", "three").is_err());
    // The moved bindings still reference the profiles table by its name.
    assert!(db.execute(bind, ["other", "missing", &digest]).is_err());
}

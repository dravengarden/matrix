use crate::store::observed_sql as sql;
use std::collections::HashMap;

use serde_json::json;

use super::*;
use crate::agent_model::{Event, Status, TurnUsage};
use crate::model::{Envelope, SessionMeta, SessionOrigin};
use crate::provider_account::ProviderAccountId;
use crate::store::{ProductUser, Store};

fn sample_user(id: &str, username: &str) -> ProductUser {
    ProductUser {
        id: id.to_owned(),
        username: username.to_owned(),
        password_algo: "argon2id".to_owned(),
        password_hash: "test-hash".to_owned(),
        created_at_ms: 1_000,
        updated_at_ms: 1_000,
        disabled_at_ms: None,
    }
}

fn sample_meta(id: &str, owner: &str, provider: &str, account: &str) -> SessionMeta {
    SessionMeta {
        active_agent_no: 1,
        agent_count: 1,
        continued_from: None,
        handoff_resumed: false,
        forked_from: None,
        parent_session_id: None,
        sidebar_parent_id: None,
        trashed_with: None,
        trash_kept: false,
        parent_relation: None,
        delegation_task_id: None,
        startup_failed: false,
        history_unavailable: None,
        sidebar_detached: false,
        trigger: None,
        id: id.to_owned(),
        created_at_ms: None,
        provider: provider.to_owned(),
        provider_version: "1.2.3".to_owned(),
        provider_generation_digest: "gen-digest".to_owned(),
        provider_auth_generation: None,
        provider_account_id: account.parse::<ProviderAccountId>().expect("account id"),
        provider_behavior: None,
        machine_id: "hawk".to_owned(),
        workspace_id: None,
        workspace_name: None,
        workspace_source_path: None,
        execution_binding: None,
        cwd: "/tmp/work".to_owned(),
        title: "Cache test".to_owned(),
        status: Status::Running,
        origin: SessionOrigin::Web,
        agent_session_id: None,
        system: false,
        subagent_parent_id: None,
        subagent_policy: None,
        swarm_id: None,
        swarm_coordinator_id: None,
        swarm_member_id: None,
        swarm_member_name: None,
        swarm_policy: None,
        workflow_id: None,
        workflow_parent_id: None,
        workflow_agent_id: None,
        workflow_agent_policy: None,
        paused: false,
        closing: false,
        context_used: 0,
        context_size: 0,
        usage: None,
        awaiting: None,
        attention: crate::model::SessionAttention::default(),
        background_tasks: 0,
        passive_background_tasks: 0,
        worker_pinned: false,
        supports_current_turn: false,
        btw: None,
        wrap_up_steering: false,
        recoverable_live_worker: false,
        provider_update: None,
        provider_update_available: None,
        resource_wait: None,
        resource_wait_kind: None,
        resource_wait_action: None,
        prompts_held_since_ms: None,
        next_schedule_ms: None,
        owner_user_id: Some(owner.to_owned()),
        owner_username: Some("owner".to_owned()),
        trashed_at_ms: None,
    }
}

async fn sqlite_test_store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"))
        .await
        .expect("connect sqlite");
    store.migrate().await.expect("migrate sqlite");
    (dir, store)
}

#[test]
fn normalize_turn_usage_enforces_disjoint_breakdown_and_preserves_unknowns() {
    let claude = TurnUsage {
        total_tokens: 105_000,
        input_tokens: 100_000,
        output_tokens: 5_000,
        cached_input_tokens: Some(80_000),
        uncached_input_tokens: Some(20_000),
        cache_write_tokens: Some(18_000),
        reasoning_tokens: None,
    };
    let norm = normalize_turn_usage(Some(&claude)).expect("valid claude usage");
    assert_eq!(norm.inclusive_input_tokens, 100_000);
    assert_eq!(norm.cached_read_tokens, Some(80_000));
    assert_eq!(norm.cache_write_tokens, Some(18_000));
    assert_eq!(norm.other_uncached_input_tokens, Some(2_000));
    assert_eq!(
        norm.cached_read_tokens.unwrap()
            + norm.cache_write_tokens.unwrap()
            + norm.other_uncached_input_tokens.unwrap(),
        norm.inclusive_input_tokens
    );

    let unknown = TurnUsage {
        total_tokens: 1_100,
        input_tokens: 1_000,
        output_tokens: 100,
        cached_input_tokens: None,
        uncached_input_tokens: None,
        cache_write_tokens: None,
        reasoning_tokens: None,
    };
    let norm = normalize_turn_usage(Some(&unknown)).expect("valid unknown cache usage");
    assert_eq!(norm.cached_read_tokens, None);
    assert_eq!(norm.cache_write_tokens, None);
    assert_eq!(norm.other_uncached_input_tokens, None);

    let bad = TurnUsage {
        total_tokens: 1_100,
        input_tokens: 1_000,
        output_tokens: 100,
        cached_input_tokens: Some(800),
        uncached_input_tokens: Some(200),
        cache_write_tokens: Some(250),
        reasoning_tokens: None,
    };
    assert_eq!(normalize_turn_usage(Some(&bad)), None);

    let zero_write = TurnUsage {
        total_tokens: 1_100,
        input_tokens: 1_000,
        output_tokens: 100,
        cached_input_tokens: Some(800),
        uncached_input_tokens: Some(200),
        cache_write_tokens: Some(0),
        reasoning_tokens: None,
    };
    let claude_zero =
        normalize_turn_usage_for_provider("claude-code", Some(&zero_write)).expect("claude zero");
    assert_eq!(claude_zero.cache_write_tokens, Some(0));
    assert_eq!(claude_zero.other_uncached_input_tokens, Some(200));

    for provider in [
        "codex",
        "antigravity",
        "claude-deepseek",
        "codex-deepseek",
        "deepseek-harness",
        "grok",
    ] {
        let norm = normalize_turn_usage_for_provider(provider, Some(&zero_write))
            .expect("valid provider usage");
        assert_eq!(norm.cached_read_tokens, Some(800), "{provider}");
        assert_eq!(norm.cache_write_tokens, None, "{provider}");
        assert_eq!(norm.other_uncached_input_tokens, None, "{provider}");
    }
}

fn model_usage_fixture(rows: &Value, meta: Option<Value>) -> Value {
    let mut raw = serde_json::Map::new();
    if let Some(meta) = meta {
        raw.insert("_meta".into(), meta);
    }
    raw.insert("_cowboy".into(), json!({ "modelUsage": rows }));
    json!({ "raw": raw })
}

#[test]
fn extract_session_model_uses_exact_and_provider_declared_equivalences_only() {
    let fable_51_usage = model_usage_fixture(&json!([{ "model": "claude-fable-5-1" }]), None);
    let fable_52_usage = model_usage_fixture(&json!([{ "model": "claude-fable-5-2" }]), None);
    let multi_usage = model_usage_fixture(
        &json!([
            { "model": "claude-fable-5-1", "totalTokens": 500_000 },
            { "model": "claude-fable-5-2", "totalTokens": 50_000 }
        ]),
        None,
    );
    let fable_prefs = json!({ "model": "fable" });
    let fable_options = json!([{
        "id": "model",
        "currentValue": "fable",
        "_meta": {
            "cowboy.dev/configuration-equivalence": {
                "schema": 1,
                "value": "fable",
                "equivalent_values": ["claude-fable-5-2", "claude-fable-5-2[1m]"]
            }
        }
    }]);
    let dsh_options = json!([{
        "id": "model",
        "currentValue": "[\"deepseek-official\",\"deepseek-v4-flash\"]"
    }]);

    assert_eq!(
        extract_session_model(Some(&fable_52_usage), None, None).as_deref(),
        Some("claude-fable-5-2")
    );
    assert_eq!(
        extract_session_model(
            Some(&fable_52_usage),
            Some(&fable_prefs),
            Some(&fable_options)
        )
        .as_deref(),
        Some("claude-fable-5-2")
    );
    // R3-M3: Stale cumulative claude-fable-5-1 MUST NOT match alias "fable".
    assert_eq!(
        extract_session_model(
            Some(&fable_51_usage),
            Some(&fable_prefs),
            Some(&fable_options)
        ),
        None
    );
    assert_eq!(
        extract_session_model(Some(&fable_52_usage), Some(&fable_prefs), None),
        None
    );
    assert_eq!(
        extract_session_model(Some(&multi_usage), Some(&fable_prefs), Some(&fable_options))
            .as_deref(),
        Some("claude-fable-5-2")
    );
    assert_eq!(extract_session_model(Some(&multi_usage), None, None), None);
    assert_eq!(
        extract_session_model(None, None, Some(&dsh_options)).as_deref(),
        Some("deepseek-v4-flash")
    );
    // F17: Unconfirmed user config_preferences alone NEVER establish a turn-time model,
    // and a preference diverging from worker-confirmed config_options leaves model unknown.
    assert_eq!(
        extract_session_model(None, Some(&json!({"model": "model-b"})), None),
        None
    );
    let model_a_options = json!([{ "id": "model", "currentValue": "model-a" }]);
    assert_eq!(
        extract_session_model(
            None,
            Some(&json!({"model": "model-b"})),
            Some(&model_a_options)
        ),
        None
    );
    assert_eq!(
        extract_session_model(
            None,
            Some(&json!({"model": "model-a"})),
            Some(&model_a_options)
        )
        .as_deref(),
        Some("model-a")
    );
}

#[test]
fn extract_session_model_resolves_claude_meta_and_builtin_aliases() {
    // Claude Code live sessions report alias `default` / `opus` in `config_options`
    // while `usage_update._meta["_claude/model"]` carries the exact turn billing model.
    let claude_rows = json!([
        { "model": "claude-opus-5-6", "totalTokens": 500_000 },
        { "model": "claude-haiku-5-5", "totalTokens": 12_000 }
    ]);
    let claude_meta_usage = model_usage_fixture(
        &claude_rows,
        Some(json!({ "_claude/model": "claude-opus-5-6" })),
    );
    let claude_usage_only = model_usage_fixture(&claude_rows, None);
    let claude_default_opts = json!([{ "id": "model", "currentValue": "default" }]);
    let claude_opus_opts = json!([{ "id": "model", "currentValue": "opus[1m]" }]);
    assert_eq!(
        extract_session_model(Some(&claude_meta_usage), None, Some(&claude_default_opts))
            .as_deref(),
        Some("claude-opus-5-6")
    );
    assert_eq!(
        extract_session_model(
            Some(&claude_meta_usage),
            Some(&json!({"model": "opus[1m]"})),
            Some(&claude_opus_opts)
        )
        .as_deref(),
        Some("claude-opus-5-6")
    );
    // Multi-model usage with subagent Haiku still resolves unambiguously to Opus.
    assert_eq!(
        extract_session_model(
            Some(&claude_usage_only),
            Some(&json!({"model": "opus[1m]"})),
            Some(&claude_opus_opts)
        )
        .as_deref(),
        Some("claude-opus-5-6")
    );
    // Conflicting user preference or contradictory family alias still stays None.
    assert_eq!(
        extract_session_model(
            Some(&claude_meta_usage),
            Some(&json!({"model": "sonnet"})),
            Some(&claude_opus_opts)
        ),
        None
    );
    assert_eq!(
        extract_session_model(
            Some(&claude_meta_usage),
            None,
            Some(&json!([{ "id": "model", "currentValue": "sonnet" }]))
        ),
        None
    );
}

#[test]
fn normalize_stop_reason_maps_to_closed_nul_free_set() {
    assert_eq!(normalize_stop_reason("EndTurn"), "end_turn");
    assert_eq!(normalize_stop_reason("Cancelled"), "cancelled");
    assert_eq!(
        normalize_stop_reason("error: antigravity_backend_refusal:rate_limited: { ... }"),
        "error"
    );
    assert_eq!(normalize_stop_reason("weird\0custom\0reason"), "other");
    assert_eq!(normalize_stop_reason("   \0  "), "unknown");
}

#[allow(clippy::too_many_lines)]
async fn assert_projection_contract(store: &Store) {
    let owner_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let owner_b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    store
        .insert_user(&sample_user(owner_a, "alice"))
        .await
        .expect("owner-a");
    store
        .insert_user(&sample_user(owner_b, "bob"))
        .await
        .expect("owner-b");
    let acct_a = "11111111-1111-1111-1111-111111111111";
    let acct_b = "22222222-2222-2222-2222-222222222222";

    let s1 = sample_meta("sess-100", owner_a, "claude-code", acct_a);
    let s2 = sample_meta("sess-200", owner_b, "claude-code", acct_b);
    let s_unobs = sample_meta("sess-300", owner_b, "codex", acct_b);
    store.insert_session(&s1).await.expect("insert s1");
    store.insert_session(&s2).await.expect("insert s2");
    store
        .insert_session(&s_unobs)
        .await
        .expect("insert s_unobs");
    store
        .update_config_options(
            "sess-100",
            &json!([{ "id": "model", "currentValue": "claude-opus-4-6" }]),
        )
        .await
        .expect("prefs s1");

    let batch = vec![
        Envelope {
            session_id: "sess-100".into(),
            seq: 1,
            event: Event::Update {
                update: json!({
                    "sessionUpdate": "user_message_chunk",
                    "promptOrigin": { "actor": "human" },
                    "content": { "type": "text", "text": "hello" }
                }),
            },
            cmid: None,
        },
        Envelope {
            session_id: "sess-100".into(),
            seq: 2,
            event: Event::TurnEnd {
                // Embedded NUL in stop_reason must never break PG or SQLite writes.
                stop_reason: "EndTurn\0".into(),
                usage: Some(TurnUsage {
                    total_tokens: 105_000,
                    input_tokens: 100_000,
                    output_tokens: 5_000,
                    cached_input_tokens: Some(80_000),
                    uncached_input_tokens: Some(20_000),
                    cache_write_tokens: Some(18_000),
                    reasoning_tokens: None,
                }),
            },
            cmid: None,
        },
        Envelope {
            session_id: "sess-100".into(),
            seq: 3,
            event: Event::Update {
                update: json!({ "sessionUpdate": "context_rolled_over" }),
            },
            cmid: None,
        },
        Envelope {
            session_id: "sess-100".into(),
            seq: 4,
            event: Event::Update {
                update: json!({
                    "sessionUpdate": "user_message_chunk",
                    "promptOrigin": { "actor": "human" },
                    "content": { "type": "text", "text": "continue" }
                }),
            },
            cmid: None,
        },
        Envelope {
            session_id: "sess-100".into(),
            seq: 5,
            event: Event::TurnEnd {
                stop_reason: "custom\0reason".into(),
                usage: Some(TurnUsage {
                    total_tokens: 11_000,
                    input_tokens: 10_000,
                    output_tokens: 1_000,
                    cached_input_tokens: None,
                    uncached_input_tokens: None,
                    cache_write_tokens: None,
                    reasoning_tokens: None,
                }),
            },
            cmid: None,
        },
        Envelope {
            session_id: "sess-200".into(),
            seq: 1,
            event: Event::TurnEnd {
                stop_reason: "EndTurn".into(),
                usage: Some(TurnUsage {
                    total_tokens: 51_000,
                    input_tokens: 50_000,
                    output_tokens: 1_000,
                    cached_input_tokens: Some(25_000),
                    uncached_input_tokens: Some(25_000),
                    cache_write_tokens: None,
                    reasoning_tokens: None,
                }),
            },
            cmid: None,
        },
        // Eligible turn with NO usage reported: totals must stay None, not 0.
        Envelope {
            session_id: "sess-300".into(),
            seq: 1,
            event: Event::TurnEnd {
                stop_reason: "EndTurn".into(),
                usage: None,
            },
            cmid: None,
        },
    ];
    let highwaters = HashMap::from([
        ("sess-100".into(), 6),
        ("sess-200".into(), 2),
        ("sess-300".into(), 2),
    ]);
    store
        .upsert_event_batch(&batch, &highwaters)
        .await
        .expect("upsert batch");

    let now = chrono::Utc::now().timestamp_millis();
    let acct_metrics = store
        .account_cache_metrics(
            owner_a,
            "claude-code",
            acct_a,
            now - 86_400_000,
            now + 60_000,
            "24h",
        )
        .await
        .expect("account metrics");
    assert_eq!(acct_metrics.totals.total_turns, 2);
    assert_eq!(acct_metrics.totals.eligible_turns, 2);
    assert_eq!(acct_metrics.totals.observed_usage_turns, 2);
    assert_eq!(acct_metrics.totals.observed_cache_turns, 1);
    assert_eq!(acct_metrics.totals.renewed_turns, 1);
    assert_eq!(acct_metrics.totals.inclusive_input_tokens, Some(110_000));
    assert_eq!(
        acct_metrics.totals.observed_cache_input_tokens,
        Some(100_000)
    );
    assert_eq!(acct_metrics.totals.cached_read_tokens, Some(80_000));
    assert_eq!(acct_metrics.totals.cache_write_tokens, Some(18_000));
    assert_eq!(acct_metrics.totals.uncached_input_tokens, Some(20_000));
    assert_eq!(acct_metrics.totals.other_uncached_input_tokens, Some(2_000));
    assert!((acct_metrics.totals.cached_input_share.unwrap() - 0.8).abs() < 1e-9);
    assert_eq!(acct_metrics.by_model[0].model, "claude-opus-4-6");
    assert!(acct_metrics.coverage.oldest_fact_ms.is_some());
    assert!(acct_metrics.coverage.newest_fact_ms.is_some());

    // Unreported usage totals stay None rather than 0.
    let unobs_metrics = store
        .session_cache_metrics("sess-300", Some(owner_b), "codex", acct_b, 10)
        .await
        .expect("unobserved session");
    assert_eq!(unobs_metrics.totals.eligible_turns, 1);
    assert_eq!(unobs_metrics.totals.observed_usage_turns, 0);
    assert_eq!(unobs_metrics.totals.inclusive_input_tokens, None);
    assert_eq!(unobs_metrics.totals.output_tokens, None);

    // Owner isolation: owner_a querying acct_b sees zero rows and NO timestamps from owner_b.
    let cross = store
        .account_cache_metrics(
            owner_a,
            "claude-code",
            acct_b,
            now - 86_400_000,
            now + 60_000,
            "24h",
        )
        .await
        .expect("cross owner");
    assert_eq!(cross.totals.total_turns, 0);
    assert_eq!(cross.coverage.oldest_fact_ms, None);
    assert_eq!(cross.coverage.newest_fact_ms, None);

    // Owner-scoped session query cannot see another owner's retained facts.
    let wrong_owner_session = store
        .session_cache_metrics("sess-100", Some(owner_b), "claude-code", acct_a, 10)
        .await
        .expect("wrong owner session");
    assert_eq!(wrong_owner_session.totals.total_turns, 0);
    assert!(wrong_owner_session.recent_turns.is_empty());

    // Backfill must NOT overwrite live-projected attribution (e.g. model on sess-100)
    // and must count only newly inserted rows.
    store
        .begin_turn_cache_reconcile()
        .await
        .expect("begin reconcile");
    let p1 = store
        .backfill_turn_cache_facts_batch(50, DEFAULT_RETENTION_DAYS)
        .await
        .expect("reconcile batch");
    assert!(p1.completed);
    assert_eq!(p1.rows_projected, 0, "all live rows already projected");

    // Clear preserves facts AND live model attribution survives.
    store
        .clear_events("sess-100", now + 10)
        .await
        .expect("clear sess-100");
    let after_clear = store
        .session_cache_metrics("sess-100", Some(owner_a), "claude-code", acct_a, 1)
        .await
        .expect("session metrics after clear");
    assert_eq!(after_clear.totals.total_turns, 2);
    assert_eq!(after_clear.recent_turns.len(), 1, "honors indexed LIMIT");
    assert!(after_clear.recent_turns[0].renewed);
    assert_eq!(after_clear.recent_turns[0].stop_reason, "other");
    assert_eq!(after_clear.by_model[0].model, "claude-opus-4-6");

    // Soft-delete + purge sess-200: its retained turn_cache_facts must still
    // reserve sess-200 in next_session_number() so IDs are never reused across owners.
    store.delete_session("sess-200").await.expect("delete s2");
    assert_eq!(store.purge_deleted(0).await.expect("purge s2"), 1);
    let floor = store.next_session_number().await.expect("floor");
    assert!(
        floor > 300,
        "next_session_number must stay above retained turn_cache_facts IDs (got {floor})"
    );
    let after_purge = store
        .account_cache_metrics(
            owner_b,
            "claude-code",
            acct_b,
            now - 86_400_000,
            now + 60_000,
            "24h",
        )
        .await
        .expect("account b after purge");
    assert_eq!(after_purge.totals.total_turns, 1);

    // Default account isolation across providers.
    let s_ds = sample_meta("sess-400", owner_a, "claude-deepseek", "default");
    let s_cx = sample_meta("sess-401", owner_a, "codex", "default");
    store.insert_session(&s_ds).await.expect("insert s_ds");
    store.insert_session(&s_cx).await.expect("insert s_cx");
    store
        .upsert_event_batch(
            &[
                Envelope {
                    session_id: "sess-400".into(),
                    seq: 1,
                    event: Event::TurnEnd {
                        stop_reason: "EndTurn".into(),
                        usage: Some(TurnUsage {
                            total_tokens: 1_200,
                            input_tokens: 1_000,
                            output_tokens: 200,
                            cached_input_tokens: Some(600),
                            uncached_input_tokens: Some(400),
                            cache_write_tokens: None,
                            reasoning_tokens: None,
                        }),
                    },
                    cmid: None,
                },
                Envelope {
                    session_id: "sess-401".into(),
                    seq: 1,
                    event: Event::TurnEnd {
                        stop_reason: "EndTurn".into(),
                        usage: Some(TurnUsage {
                            total_tokens: 2_200,
                            input_tokens: 2_000,
                            output_tokens: 200,
                            cached_input_tokens: Some(1_800),
                            uncached_input_tokens: Some(200),
                            cache_write_tokens: None,
                            reasoning_tokens: None,
                        }),
                    },
                    cmid: None,
                },
            ],
            &HashMap::from([("sess-400".into(), 2), ("sess-401".into(), 2)]),
        )
        .await
        .expect("upsert default sessions");
    let ds_default = store
        .account_cache_metrics(
            owner_a,
            "claude-deepseek",
            "default",
            now - 86_400_000,
            now + 60_000,
            "24h",
        )
        .await
        .expect("ds default");
    assert_eq!(ds_default.totals.total_turns, 1);
    assert_eq!(ds_default.totals.inclusive_input_tokens, Some(1_000));
    assert_eq!(ds_default.totals.cached_read_tokens, Some(600));

    assert_eq!(
        store
            .prune_turn_cache_facts(DEFAULT_RETENTION_DAYS)
            .await
            .expect("prune"),
        0
    );
}

#[tokio::test]
async fn sqlite_projection_survives_clear_isolates_accounts_and_backfills() {
    let (_dir, store) = sqlite_test_store().await;
    assert_projection_contract(&store).await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_projection_survives_clear_isolates_accounts_and_backfills() {
    let url = std::env::var("COWBOY_TEST_POSTGRES_URL")
        .expect("COWBOY_TEST_POSTGRES_URL must name an isolated empty database");
    let dir = tempfile::tempdir().expect("tempdir");
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .expect("connect postgres");
    store.migrate().await.expect("migrate postgres");
    assert_projection_contract(&store).await;
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn sqlite_pre_delete_and_startup_reconcile_preserve_unprojected_turns() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("reconcile.sqlite3");
    let url = format!("sqlite://{}?mode=rwc", db_path.display());
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .expect("connect sqlite");
    store.migrate().await.expect("migrate sqlite");

    let owner = "cccccccccccccccccccccccccccccccc";
    let acct = "33333333-3333-3333-3333-333333333333";
    store
        .insert_user(&sample_user(owner, "carol"))
        .await
        .expect("owner");
    store
        .insert_session(&sample_meta("sess-500", owner, "claude-code", acct))
        .await
        .expect("s500");
    store
        .insert_session(&sample_meta("sess-501", owner, "claude-code", acct))
        .await
        .expect("s501");
    store
        .insert_session(&sample_meta("sess-502", owner, "claude-code", acct))
        .await
        .expect("s502");
    store
        .update_config_options(
            "sess-502",
            &json!([{ "id": "model", "currentValue": "claude-opus-4-6" }]),
        )
        .await
        .expect("prefs s502");

    // Live-project sess-502 seq=1 so we can verify startup reconcile does NOT
    // overwrite live attribution when it scans missing keys.
    store
        .upsert_event_batch(
            &[Envelope {
                session_id: "sess-502".into(),
                seq: 1,
                event: Event::TurnEnd {
                    stop_reason: "EndTurn".into(),
                    usage: Some(TurnUsage {
                        total_tokens: 1_100,
                        input_tokens: 1_000,
                        output_tokens: 100,
                        cached_input_tokens: Some(800),
                        uncached_input_tokens: Some(200),
                        cache_write_tokens: None,
                        reasoning_tokens: None,
                    }),
                },
                cmid: None,
            }],
            &HashMap::from([("sess-502".into(), 2)]),
        )
        .await
        .expect("live s502");

    // Complete backfill cursor past all current sessions.
    let done = store
        .backfill_turn_cache_facts_batch(50, DEFAULT_RETENTION_DAYS)
        .await
        .expect("initial backfill");
    assert!(done.completed);

    // Insert raw TurnEnd events directly (simulating pre-upgrade / rollback
    // unprojected rows) behind the completed backfill cursor:
    // - sess-500: will be cleared before backfill runs (H1 clear path)
    // - sess-501: will be deleted + purged before backfill runs (H1 purge path)
    // - sess-502 seq=2: sits behind cursor, recovered by begin_turn_cache_reconcile (M1)
    let raw = sqlx::SqlitePool::connect(&url).await.expect("raw sqlite");
    let now = chrono::Utc::now().timestamp_millis();
    let payload = serde_json::to_string(&Event::TurnEnd {
        stop_reason: "EndTurn".into(),
        usage: Some(TurnUsage {
            total_tokens: 2_200,
            input_tokens: 2_000,
            output_tokens: 200,
            cached_input_tokens: Some(1_500),
            uncached_input_tokens: Some(500),
            cache_write_tokens: None,
            reasoning_tokens: None,
        }),
    })
    .expect("serialize");
    for (sid, seq) in [
        ("sess-500", 1_i64),
        ("sess-501", 1_i64),
        ("sess-502", 2_i64),
    ] {
        sql::query("INSERT INTO events (session_id, seq, payload, ts_ms) VALUES (?, ?, ?, ?)")
            .bind(sid)
            .bind(seq)
            .bind(&payload)
            .bind(now)
            .execute(&raw)
            .await
            .expect("raw event insert");
    }
    raw.close().await;

    // H1a: Clear sess-500 BEFORE any backfill -> unprojected turn must survive.
    store
        .clear_events("sess-500", now + 10)
        .await
        .expect("clear s500");
    let m500 = store
        .session_cache_metrics("sess-500", Some(owner), "claude-code", acct, 10)
        .await
        .expect("m500");
    assert_eq!(m500.totals.total_turns, 1);
    assert_eq!(m500.totals.cached_read_tokens, Some(1_500));
    assert_eq!(
        m500.by_model[0].model, "unknown",
        "pre-clear backfill must not fabricate historical model"
    );

    // H1b: Delete + purge sess-501 BEFORE any backfill -> unprojected turn must survive.
    store.delete_session("sess-501").await.expect("delete s501");
    assert_eq!(store.purge_deleted(0).await.expect("purge s501"), 1);
    let m501 = store
        .session_cache_metrics("sess-501", Some(owner), "claude-code", acct, 10)
        .await
        .expect("m501");
    assert_eq!(m501.totals.total_turns, 1);
    assert_eq!(m501.totals.cached_read_tokens, Some(1_500));

    // M1: Startup reconcile resets cursor and projects sess-502 seq=2 without
    // overwriting live seq=1 attribution (claude-opus-4-6).
    store
        .begin_turn_cache_reconcile()
        .await
        .expect("begin reconcile");
    let rec = store
        .backfill_turn_cache_facts_batch(50, DEFAULT_RETENTION_DAYS)
        .await
        .expect("reconcile");
    assert!(rec.completed);
    assert_eq!(rec.rows_projected, 1, "only missing seq=2 should insert");
    let m502 = store
        .session_cache_metrics("sess-502", Some(owner), "claude-code", acct, 10)
        .await
        .expect("m502");
    assert_eq!(m502.totals.total_turns, 2);
    assert!(
        m502.by_model.iter().any(|m| m.model == "claude-opus-4-6"),
        "live attribution on seq=1 must survive reconcile"
    );
    assert!(
        m502.by_model.iter().any(|m| m.model == "unknown"),
        "reconciled historical seq=2 must leave model unknown"
    );
}

#[tokio::test]
async fn sqlite_independent_cache_write_and_large_token_sums_never_overflow() {
    let (_dir, store) = sqlite_test_store().await;
    let owner = "dddddddddddddddddddddddddddddddd";
    let acct = "44444444-4444-4444-4444-444444444444";
    store
        .insert_user(&sample_user(owner, "dave"))
        .await
        .expect("owner");
    store
        .insert_session(&sample_meta("sess-600", owner, "claude-code", acct))
        .await
        .expect("s600");
    store
        .insert_session(&sample_meta("sess-601", owner, "claude-code", acct))
        .await
        .expect("s601");

    // R2-M5: Turn reporting cache_write_tokens WITHOUT cached_read_tokens must
    // still report observed_cache_write_turns and cache_write_tokens cleanly
    // while keeping other_uncached_input_tokens None (no mismatched 3-way bar).
    store
        .upsert_event_batch(
            &[Envelope {
                session_id: "sess-600".into(),
                seq: 1,
                event: Event::TurnEnd {
                    stop_reason: "EndTurn".into(),
                    usage: Some(TurnUsage {
                        total_tokens: 1_100,
                        input_tokens: 1_000,
                        output_tokens: 100,
                        cached_input_tokens: None,
                        uncached_input_tokens: None,
                        cache_write_tokens: Some(400),
                        reasoning_tokens: None,
                    }),
                },
                cmid: None,
            }],
            &HashMap::from([("sess-600".into(), 2)]),
        )
        .await
        .expect("write-only turn");
    let m600 = store
        .session_cache_metrics("sess-600", Some(owner), "claude-code", acct, 10)
        .await
        .expect("m600");
    assert_eq!(m600.totals.observed_cache_turns, 0);
    assert_eq!(m600.totals.observed_cache_write_turns, 1);
    assert_eq!(m600.totals.cache_write_tokens, Some(400));
    assert_eq!(m600.totals.other_uncached_input_tokens, None);
    assert!(!m600.totals.totals_saturated);

    // R2-L3: 1,030 turns at MAX_SAFE_TOKENS (2^53 - 1) would overflow SQLite
    // 64-bit SUM (> 2^63 - 1). Two-limb accumulation must succeed without 500,
    // compute exact cached_input_share, and set totals_saturated = true.
    let per_turn_input = MAX_SAFE_TOKENS - 1_000;
    let per_turn_cached = per_turn_input / 2;
    let per_turn_uncached = per_turn_input - per_turn_cached;
    let mut envelopes = Vec::with_capacity(1_030);
    for seq in 1..=1_030_u64 {
        envelopes.push(Envelope {
            session_id: "sess-601".into(),
            seq,
            event: Event::TurnEnd {
                stop_reason: "EndTurn".into(),
                usage: Some(TurnUsage {
                    total_tokens: per_turn_input + 1_000,
                    input_tokens: per_turn_input,
                    output_tokens: 1_000,
                    cached_input_tokens: Some(per_turn_cached),
                    uncached_input_tokens: Some(per_turn_uncached),
                    cache_write_tokens: None,
                    reasoning_tokens: None,
                }),
            },
            cmid: None,
        });
    }
    store
        .upsert_event_batch(&envelopes, &HashMap::from([("sess-601".into(), 1_031)]))
        .await
        .expect("1030 huge turns");
    let m601 = store
        .session_cache_metrics("sess-601", Some(owner), "claude-code", acct, 5)
        .await
        .expect("m601 no overflow");
    assert_eq!(m601.totals.total_turns, 1_030);
    assert!(m601.totals.totals_saturated);
    assert_eq!(m601.totals.inclusive_input_tokens, Some(MAX_SAFE_TOKENS));
    assert!((m601.totals.cached_input_share.unwrap() - 0.5).abs() < 1e-9);
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn sqlite_reused_session_id_incarnations_and_pre_clear_rollover_stay_isolated() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("incarnations.sqlite3");
    let url = format!("sqlite://{}?mode=rwc", db_path.display());
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .expect("connect sqlite");
    store.migrate().await.expect("migrate sqlite");

    let owner = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
    let acct = "55555555-5555-5555-5555-555555555555";
    store
        .insert_user(&sample_user(owner, "erin"))
        .await
        .expect("owner");
    store
        .insert_session(&sample_meta("sess-700", owner, "claude-code", acct))
        .await
        .expect("s700-1");
    store
        .update_config_options(
            "sess-700",
            &json!([{ "id": "model", "currentValue": "claude-opus-4-6" }]),
        )
        .await
        .expect("prefs 1");
    store
        .upsert_event_batch(
            &[Envelope {
                session_id: "sess-700".into(),
                seq: 1,
                event: Event::TurnEnd {
                    stop_reason: "EndTurn".into(),
                    usage: Some(TurnUsage {
                        total_tokens: 1_100,
                        input_tokens: 1_000,
                        output_tokens: 100,
                        cached_input_tokens: Some(800),
                        uncached_input_tokens: Some(200),
                        cache_write_tokens: None,
                        reasoning_tokens: None,
                    }),
                },
                cmid: None,
            }],
            &HashMap::from([("sess-700".into(), 2)]),
        )
        .await
        .expect("turn inc1");
    store.delete_session("sess-700").await.expect("delete inc1");
    assert_eq!(store.purge_deleted(0).await.expect("purge inc1"), 1);

    // Rolled-back predecessor reuses sess-700 at a strictly newer created_at_ms (T2)
    store
        .insert_session(&sample_meta("sess-700", owner, "claude-code", acct))
        .await
        .expect("s700-2");
    let raw = sqlx::SqlitePool::connect(&url).await.expect("raw sqlite");
    let now = chrono::Utc::now().timestamp_millis();
    sql::query("UPDATE sessions SET created_at_ms = created_at_ms + 5000 WHERE id = 'sess-700'")
        .execute(&raw)
        .await
        .expect("bump created_at_ms");
    let raw_turn1 = serde_json::to_string(&Event::TurnEnd {
        stop_reason: "EndTurn".into(),
        usage: Some(TurnUsage {
            total_tokens: 2_200,
            input_tokens: 2_000,
            output_tokens: 200,
            cached_input_tokens: Some(1_000),
            uncached_input_tokens: Some(1_000),
            cache_write_tokens: None,
            reasoning_tokens: None,
        }),
    })
    .expect("ser");
    sql::query("INSERT INTO events (session_id, seq, payload, ts_ms) VALUES ('sess-700', 1, ?, ?)")
        .bind(&raw_turn1)
        .bind(now - 2_000)
        .execute(&raw)
        .await
        .expect("raw inc2 turn1");
    raw.close().await;

    store
        .begin_turn_cache_reconcile()
        .await
        .expect("begin reconcile");
    let progress = store
        .backfill_turn_cache_facts_batch(50, DEFAULT_RETENTION_DAYS)
        .await
        .expect("reconcile inc2");
    assert!(progress.completed);
    assert_eq!(progress.rows_projected, 1);

    // R3-L2: Pre-clear rollover followed by context_cleared before TurnEnd -> renewed=false
    store
        .upsert_event_batch(
            &[
                Envelope {
                    session_id: "sess-700".into(),
                    seq: 2,
                    event: Event::Update {
                        update: json!({ "sessionUpdate": "context_rolled_over" }),
                    },
                    cmid: None,
                },
                Envelope {
                    session_id: "sess-700".into(),
                    seq: 3,
                    event: Event::Update {
                        update: json!({ "sessionUpdate": "context_cleared" }),
                    },
                    cmid: None,
                },
                Envelope {
                    session_id: "sess-700".into(),
                    seq: 4,
                    event: Event::Update {
                        update: json!({
                            "sessionUpdate": "user_message_chunk",
                            "promptOrigin": { "actor": "human" },
                            "content": { "type": "text", "text": "fresh after clear" }
                        }),
                    },
                    cmid: None,
                },
                Envelope {
                    session_id: "sess-700".into(),
                    seq: 5,
                    event: Event::TurnEnd {
                        stop_reason: "EndTurn".into(),
                        usage: Some(TurnUsage {
                            total_tokens: 3_300,
                            input_tokens: 3_000,
                            output_tokens: 300,
                            cached_input_tokens: Some(2_700),
                            uncached_input_tokens: Some(300),
                            cache_write_tokens: None,
                            reasoning_tokens: None,
                        }),
                    },
                    cmid: None,
                },
            ],
            &HashMap::from([("sess-700".into(), 6)]),
        )
        .await
        .expect("post-clear turn");

    let live_sess = store
        .session_cache_metrics("sess-700", Some(owner), "claude-code", acct, 10)
        .await
        .expect("live sess");
    assert_eq!(live_sess.totals.total_turns, 2);
    assert_eq!(live_sess.totals.renewed_turns, 0);
    assert_eq!(live_sess.totals.inclusive_input_tokens, Some(5_000));
    assert!(
        live_sess
            .by_model
            .iter()
            .all(|m| m.model != "claude-opus-4-6")
    );
    assert_eq!(live_sess.recent_turns[0].turn_end_seq, 5);
    assert!(!live_sess.recent_turns[0].renewed);
    assert_eq!(live_sess.recent_turns[0].idle_gap_ms, None);

    let acct_metrics = store
        .account_cache_metrics(
            owner,
            "claude-code",
            acct,
            now - 86_400_000,
            now + 60_000,
            "24h",
        )
        .await
        .expect("acct metrics");
    assert_eq!(acct_metrics.totals.total_turns, 3);
    assert_eq!(acct_metrics.totals.inclusive_input_tokens, Some(6_000));
}

#[tokio::test]
async fn startup_reconcile_repairs_rollback_inserted_unmetered_zero_cache_writes() {
    use crate::store::StorageBackend;
    let dir = tempfile::tempdir().expect("dir");
    let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"))
        .await
        .expect("store");
    store.migrate().await.expect("migrate");
    let owner = "owner-rb-1";
    let acct = "00000000-0000-0000-0000-000000000099";
    let now = chrono::Utc::now().timestamp_millis();

    // Simulate a predecessor Controller during a temporary rollback writing
    // cache_write_tokens = 0 for codex, claude-code, third-party-acp, and positive codex.
    for (idx, (provider, write_val)) in [
        ("codex", 0_i64),
        ("claude-code", 0_i64),
        ("third-party-acp", 0_i64),
        ("codex", 120_i64),
    ]
    .into_iter()
    .enumerate()
    {
        let seq = i64::try_from(idx + 1).unwrap();
        let sid = format!("sess-rb-{idx}");
        let StorageBackend::Sqlite(db) = &store.backend else {
            unreachable!();
        };
        sql::query(
            "INSERT INTO turn_cache_facts (session_id, session_created_at_ms, turn_end_seq, occurred_at_ms, owner_user_id, provider, provider_account_id, provider_version, provider_generation_digest, model, stop_reason, prompt_origin, idle_gap_ms, renewed, usage_observed, total_tokens, inclusive_input_tokens, output_tokens, cached_read_tokens, cache_write_tokens, other_uncached_input_tokens, reasoning_tokens) VALUES ($1, 0, $2, $3, $4, $5, $6, '1.0.0', 'gen', 'model', 'EndTurn', 'human', NULL, 0, 1, 1000, 900, 100, 500, $7, 400 - $7, 0)",
        )
        .bind(&sid)
        .bind(seq)
        .bind(now)
        .bind(owner.to_string())
        .bind(provider)
        .bind(acct.to_string())
        .bind(write_val)
        .execute(&db.pool)
        .await
        .expect("insert rollback fixture");
    }

    store
        .begin_turn_cache_reconcile()
        .await
        .expect("startup reconcile");

    let StorageBackend::Sqlite(db) = &store.backend else {
        unreachable!();
    };
    let rows: Vec<(String, Option<i64>, Option<i64>)> = sql::query_as(
        "SELECT session_id, cache_write_tokens, other_uncached_input_tokens
         FROM turn_cache_facts ORDER BY session_id",
    )
    .fetch_all(&db.pool)
    .await
    .expect("read repaired rows");

    assert_eq!(rows[0], ("sess-rb-0".into(), None, None)); // codex 0 -> repaired to NULL
    assert_eq!(rows[1], ("sess-rb-1".into(), Some(0), Some(400))); // claude-code 0 preserved
    assert_eq!(rows[2], ("sess-rb-2".into(), Some(0), Some(400))); // third-party-acp 0 preserved
    assert_eq!(rows[3], ("sess-rb-3".into(), Some(120), Some(280))); // codex positive preserved
}

#[test]
#[allow(clippy::too_many_lines)]
fn phase4c_classify_resume_cause_distinguishes_all_boundaries_without_guessing() {
    let warm_miss = NormalizedTurnCacheUsage {
        total_tokens: 2_200,
        inclusive_input_tokens: 2_000,
        cached_read_tokens: Some(0),
        cache_write_tokens: Some(2_000),
        other_uncached_input_tokens: Some(0),
        output_tokens: 200,
        reasoning_tokens: None,
    };
    let warm_hit = NormalizedTurnCacheUsage {
        cached_read_tokens: Some(1_500),
        cache_write_tokens: Some(500),
        ..warm_miss
    };
    let small_miss = NormalizedTurnCacheUsage {
        total_tokens: 700,
        inclusive_input_tokens: 500,
        cached_read_tokens: Some(0),
        cache_write_tokens: Some(500),
        other_uncached_input_tokens: Some(0),
        output_tokens: 200,
        reasoning_tokens: None,
    };
    let unreported_cache = NormalizedTurnCacheUsage {
        cached_read_tokens: None,
        cache_write_tokens: None,
        other_uncached_input_tokens: None,
        ..warm_miss
    };

    let base = ResumeCauseInput {
        agent_switched: false,
        has_prior_turn: true,
        renewed: false,
        compacted: false,
        prev_compacted: false,
        hibernated_between: false,
        worker_restarted_between: false,
        live_correlation: true,
        prev_agent_session_id: Some("native-1"),
        curr_agent_session_id: Some("native-1"),
        prev_generation_digest: Some("gen-1"),
        curr_generation_digest: Some("gen-1"),
        prev_model: Some("claude-opus-4-6"),
        curr_model: Some("claude-opus-4-6"),
        prev_usage_observed: true,
        usage: Some(warm_miss),
    };

    // First turn never gets a resume cause even if flags are set.
    assert_eq!(
        classify_resume_cause(&ResumeCauseInput {
            has_prior_turn: false,
            renewed: true,
            hibernated_between: true,
            ..base
        }),
        None
    );

    // Priority order: context_renewal > hibernation_resume > worker_epoch_change
    // > native_resume > unknown_vendor_retention.
    assert_eq!(
        classify_resume_cause(&ResumeCauseInput {
            renewed: true,
            hibernated_between: true,
            curr_generation_digest: Some("gen-2"),
            ..base
        }),
        Some(ResumeCause::ContextRenewal)
    );
    assert_eq!(
        classify_resume_cause(&ResumeCauseInput {
            hibernated_between: true,
            worker_restarted_between: true,
            curr_generation_digest: Some("gen-2"),
            ..base
        }),
        Some(ResumeCause::HibernationResume)
    );
    assert_eq!(
        classify_resume_cause(&ResumeCauseInput {
            curr_generation_digest: Some("gen-2"),
            worker_restarted_between: true,
            ..base
        }),
        Some(ResumeCause::WorkerEpochChange)
    );
    assert_eq!(
        classify_resume_cause(&ResumeCauseInput {
            worker_restarted_between: true,
            ..base
        }),
        Some(ResumeCause::NativeResume)
    );
    assert_eq!(
        classify_resume_cause(&ResumeCauseInput {
            worker_restarted_between: true,
            prev_agent_session_id: None,
            ..base
        }),
        Some(ResumeCause::WorkerEpochChange)
    );
    assert_eq!(
        classify_resume_cause(&ResumeCauseInput {
            curr_agent_session_id: Some("native-2"),
            ..base
        }),
        Some(ResumeCause::NativeResume)
    );

    // Continuous warm worker with zero cached reads -> unknown_vendor_retention.
    assert_eq!(
        classify_resume_cause(&base),
        Some(ResumeCause::UnknownVendorRetention)
    );
    // Warm cache hit, small input, unreported cache, or post-compaction rewrite -> None.
    assert_eq!(
        classify_resume_cause(&ResumeCauseInput {
            usage: Some(warm_hit),
            ..base
        }),
        None
    );
    assert_eq!(
        classify_resume_cause(&ResumeCauseInput {
            usage: Some(small_miss),
            ..base
        }),
        None
    );
    assert_eq!(
        classify_resume_cause(&ResumeCauseInput {
            usage: Some(unreported_cache),
            ..base
        }),
        None
    );
    assert_eq!(
        classify_resume_cause(&ResumeCauseInput {
            compacted: true,
            ..base
        }),
        None
    );
    // M27: Predecessor turn emitted compaction_update before TurnEnd -> next prompt is NOT vendor retention.
    assert_eq!(
        classify_resume_cause(&ResumeCauseInput {
            prev_compacted: true,
            ..base
        }),
        None
    );
    // M25: Missing predecessor continuity (e.g. pre-migration historical row or model switch) -> None.
    assert_eq!(
        classify_resume_cause(&ResumeCauseInput {
            prev_agent_session_id: None,
            ..base
        }),
        None
    );
    assert_eq!(
        classify_resume_cause(&ResumeCauseInput {
            prev_generation_digest: None,
            ..base
        }),
        None
    );
    assert_eq!(
        classify_resume_cause(&ResumeCauseInput {
            prev_model: Some("claude-sonnet-4-6"),
            curr_model: Some("claude-opus-4-6"),
            ..base
        }),
        None
    );
    assert_eq!(
        classify_resume_cause(&ResumeCauseInput {
            prev_model: None,
            ..base
        }),
        None
    );

    // Historical backfill only emits event-proved causes.
    assert_eq!(
        classify_resume_cause(&ResumeCauseInput {
            live_correlation: false,
            hibernated_between: true,
            ..base
        }),
        Some(ResumeCause::HibernationResume)
    );
    assert_eq!(
        classify_resume_cause(&ResumeCauseInput {
            live_correlation: false,
            worker_restarted_between: true,
            ..base
        }),
        None
    );
    assert_eq!(
        classify_resume_cause(&ResumeCauseInput {
            live_correlation: false,
            ..base
        }),
        None
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn sqlite_phase4c_resume_cause_attribution_and_aggregation() {
    use crate::store::StorageBackend;

    let (_dir, store) = sqlite_test_store().await;
    let owner = "ffffffffffffffffffffffffffffffff";
    let acct = "66666666-6666-6666-6666-666666666666";
    let now = chrono::Utc::now().timestamp_millis();
    store
        .insert_user(&sample_user(owner, "frank"))
        .await
        .expect("owner");

    let mut meta = sample_meta("sess-800", owner, "claude-code", acct);
    meta.provider_generation_digest = "gen-1".to_owned();
    store.insert_session(&meta).await.expect("insert s800");
    store
        .update_agent_session_id("sess-800", Some("native-a"))
        .await
        .expect("set native-a");
    store
        .update_config_options(
            "sess-800",
            &json!([{ "id": "model", "currentValue": "claude-opus-4-6" }]),
        )
        .await
        .expect("set model");

    let usage_miss = || {
        Some(TurnUsage {
            total_tokens: 2_200,
            input_tokens: 2_000,
            output_tokens: 200,
            cached_input_tokens: Some(0),
            uncached_input_tokens: Some(2_000),
            cache_write_tokens: Some(2_000),
            reasoning_tokens: None,
        })
    };
    let usage_hit = || {
        Some(TurnUsage {
            total_tokens: 2_200,
            input_tokens: 2_000,
            output_tokens: 200,
            cached_input_tokens: Some(1_800),
            uncached_input_tokens: Some(200),
            cache_write_tokens: Some(200),
            reasoning_tokens: None,
        })
    };

    // Turn 1 (seq 1): first turn -> None.
    // Turn 2 (seq 2): warm cache hit -> None.
    // Turn 3 (seq 3): warm zero-cached-read miss -> unknown_vendor_retention.
    // Turn 4 (seq 5): after completed compaction -> None (not mislabeled).
    // Turn 5 (seq 8): after hibernated exit + starting -> hibernation_resume.
    // Turn 6 (seq 11): after crashed + starting on same native-a/gen-1 -> native_resume.
    store
        .upsert_event_batch(
            &[
                Envelope {
                    session_id: "sess-800".into(),
                    seq: 1,
                    event: Event::TurnEnd {
                        stop_reason: "EndTurn".into(),
                        usage: usage_miss(),
                    },
                    cmid: None,
                },
                Envelope {
                    session_id: "sess-800".into(),
                    seq: 2,
                    event: Event::TurnEnd {
                        stop_reason: "EndTurn".into(),
                        usage: usage_hit(),
                    },
                    cmid: None,
                },
                Envelope {
                    session_id: "sess-800".into(),
                    seq: 3,
                    event: Event::TurnEnd {
                        stop_reason: "EndTurn".into(),
                        usage: usage_miss(),
                    },
                    cmid: None,
                },
                Envelope {
                    session_id: "sess-800".into(),
                    seq: 4,
                    event: Event::Update {
                        update: json!({
                            "sessionUpdate": "compaction_update",
                            "status": "completed"
                        }),
                    },
                    cmid: None,
                },
                Envelope {
                    session_id: "sess-800".into(),
                    seq: 5,
                    event: Event::TurnEnd {
                        stop_reason: "EndTurn".into(),
                        usage: usage_miss(),
                    },
                    cmid: None,
                },
                Envelope {
                    session_id: "sess-800".into(),
                    seq: 6,
                    event: Event::Lifecycle {
                        status: Status::Exited,
                        detail: Some("hibernated".to_owned()),
                    },
                    cmid: None,
                },
                Envelope {
                    session_id: "sess-800".into(),
                    seq: 7,
                    event: Event::Lifecycle {
                        status: Status::Starting,
                        detail: None,
                    },
                    cmid: None,
                },
                Envelope {
                    session_id: "sess-800".into(),
                    seq: 8,
                    event: Event::TurnEnd {
                        stop_reason: "EndTurn".into(),
                        usage: usage_miss(),
                    },
                    cmid: None,
                },
                Envelope {
                    session_id: "sess-800".into(),
                    seq: 9,
                    event: Event::Lifecycle {
                        status: Status::Crashed,
                        detail: Some("signal 9".to_owned()),
                    },
                    cmid: None,
                },
                Envelope {
                    session_id: "sess-800".into(),
                    seq: 10,
                    event: Event::Lifecycle {
                        status: Status::Starting,
                        detail: None,
                    },
                    cmid: None,
                },
                Envelope {
                    session_id: "sess-800".into(),
                    seq: 11,
                    event: Event::TurnEnd {
                        stop_reason: "EndTurn".into(),
                        usage: usage_hit(),
                    },
                    cmid: None,
                },
            ],
            &HashMap::from([("sess-800".into(), 12)]),
        )
        .await
        .expect("turns 1..6");

    // Turn 7 (seq 13): provider generation rolls gen-1 -> gen-2 -> worker_epoch_change.
    meta.provider_generation_digest = "gen-2".to_owned();
    store.reload_provider(&meta).await.expect("bump generation");
    store
        .upsert_event_batch(
            &[
                Envelope {
                    session_id: "sess-800".into(),
                    seq: 12,
                    event: Event::Lifecycle {
                        status: Status::Starting,
                        detail: None,
                    },
                    cmid: None,
                },
                Envelope {
                    session_id: "sess-800".into(),
                    seq: 13,
                    event: Event::TurnEnd {
                        stop_reason: "EndTurn".into(),
                        usage: usage_miss(),
                    },
                    cmid: None,
                },
            ],
            &HashMap::from([("sess-800".into(), 14)]),
        )
        .await
        .expect("turn 7");

    // Turn 8 (seq 15): context rollover -> context_renewal.
    // Turn 9 (seq 17): after context_cleared -> None (fresh baseline).
    store
        .update_agent_session_id("sess-800", Some("native-b"))
        .await
        .expect("set native-b");
    store
        .upsert_event_batch(
            &[
                Envelope {
                    session_id: "sess-800".into(),
                    seq: 14,
                    event: Event::Update {
                        update: json!({
                            "sessionUpdate": "context_rolled_over"
                        }),
                    },
                    cmid: None,
                },
                Envelope {
                    session_id: "sess-800".into(),
                    seq: 15,
                    event: Event::TurnEnd {
                        stop_reason: "EndTurn".into(),
                        usage: usage_miss(),
                    },
                    cmid: None,
                },
                Envelope {
                    session_id: "sess-800".into(),
                    seq: 16,
                    event: Event::Update {
                        update: json!({
                            "sessionUpdate": "context_cleared"
                        }),
                    },
                    cmid: None,
                },
                Envelope {
                    session_id: "sess-800".into(),
                    seq: 17,
                    event: Event::TurnEnd {
                        stop_reason: "EndTurn".into(),
                        usage: usage_miss(),
                    },
                    cmid: None,
                },
            ],
            &HashMap::from([("sess-800".into(), 18)]),
        )
        .await
        .expect("turns 8..9");

    let sess = store
        .session_cache_metrics("sess-800", Some(owner), "claude-code", acct, 20)
        .await
        .expect("session metrics");
    assert_eq!(sess.totals.total_turns, 9);

    let by_seq: HashMap<u64, Option<&str>> = sess
        .recent_turns
        .iter()
        .map(|t| (t.turn_end_seq, t.resume_cause.as_deref()))
        .collect();
    assert_eq!(by_seq.get(&1), Some(&None));
    assert_eq!(by_seq.get(&2), Some(&None));
    assert_eq!(by_seq.get(&3), Some(&Some("unknown_vendor_retention")));
    assert_eq!(by_seq.get(&5), Some(&None));
    assert_eq!(by_seq.get(&8), Some(&Some("hibernation_resume")));
    assert_eq!(by_seq.get(&11), Some(&Some("native_resume")));
    assert_eq!(by_seq.get(&13), Some(&Some("worker_epoch_change")));
    assert_eq!(by_seq.get(&15), Some(&Some("context_renewal")));
    assert_eq!(by_seq.get(&17), Some(&None));

    let expected_causes = BTreeMap::from([
        ("context_renewal".to_owned(), 1_u64),
        ("hibernation_resume".to_owned(), 1_u64),
        ("native_resume".to_owned(), 1_u64),
        ("unknown_vendor_retention".to_owned(), 1_u64),
        ("worker_epoch_change".to_owned(), 1_u64),
    ]);
    assert_eq!(sess.resume_causes, expected_causes);

    let acct_metrics = store
        .account_cache_metrics(
            owner,
            "claude-code",
            acct,
            now - 86_400_000,
            now + 60_000,
            "24h",
        )
        .await
        .expect("account metrics");
    assert_eq!(acct_metrics.resume_causes, expected_causes);

    // M27: Turn after a compacting turn (seq 5 had compaction_update before TurnEnd;
    // test a fresh session where seq 2 is compacted and seq 3 is next metered zero-cache turn).
    let mut meta2 = sample_meta("sess-801", owner, "antigravity", acct);
    meta2.provider_generation_digest = "gen-a".to_owned();
    store.insert_session(&meta2).await.expect("insert s801");
    store
        .update_agent_session_id("sess-801", Some("agy-native-1"))
        .await
        .expect("set agy-native-1");
    store
        .update_config_options(
            "sess-801",
            &json!([{ "id": "model", "currentValue": "gemini-4-neon" }]),
        )
        .await
        .expect("set agy model");
    store
        .upsert_event_batch(
            &[
                Envelope {
                    session_id: "sess-801".into(),
                    seq: 1,
                    event: Event::TurnEnd {
                        stop_reason: "EndTurn".into(),
                        usage: usage_hit(),
                    },
                    cmid: None,
                },
                Envelope {
                    session_id: "sess-801".into(),
                    seq: 2,
                    event: Event::Update {
                        update: json!({"sessionUpdate": "compaction_update", "status": "completed"}),
                    },
                    cmid: None,
                },
                Envelope {
                    session_id: "sess-801".into(),
                    seq: 3,
                    event: Event::TurnEnd {
                        stop_reason: "EndTurn".into(),
                        usage: usage_hit(),
                    },
                    cmid: None,
                },
                // M26: Controller restart writes Lifecycle::Interrupted without worker exit.
                Envelope {
                    session_id: "sess-801".into(),
                    seq: 4,
                    event: Event::Lifecycle {
                        status: Status::Interrupted,
                        detail: Some("controller restarted".to_owned()),
                    },
                    cmid: None,
                },
                // Next metered zero-cache turn after compacting turn seq=3 & Controller Interrupted seq=4 -> None!
                Envelope {
                    session_id: "sess-801".into(),
                    seq: 5,
                    event: Event::TurnEnd {
                        stop_reason: "EndTurn".into(),
                        usage: usage_miss(),
                    },
                    cmid: None,
                },
            ],
            &HashMap::from([("sess-801".into(), 6)]),
        )
        .await
        .expect("s801 turns");
    let m801 = store
        .session_cache_metrics("sess-801", Some(owner), "antigravity", acct, 10)
        .await
        .expect("m801");
    assert!(
        m801.resume_causes.is_empty(),
        "compacting predecessor + Controller Interrupted must not invent causes: {:?}",
        m801.resume_causes
    );

    // M28: Replaying an older TurnEnd (seq 1 on sess-800) AFTER thread, generation,
    // and model changed MUST preserve seq 1's established attribution!
    store
        .update_config_options(
            "sess-800",
            &json!([{ "id": "model", "currentValue": "claude-sonnet-4-6" }]),
        )
        .await
        .expect("switch model on s800");
    store
        .upsert_event_batch(
            &[Envelope {
                session_id: "sess-800".into(),
                seq: 1,
                event: Event::TurnEnd {
                    stop_reason: "EndTurn".into(),
                    usage: usage_miss(),
                },
                cmid: None,
            }],
            &HashMap::from([("sess-800".into(), 18)]),
        )
        .await
        .expect("replay seq 1");
    let StorageBackend::Sqlite(db) = &store.backend else {
        unreachable!();
    };
    let (replayed_thread, replayed_gen, replayed_model, replayed_cause): (
        Option<String>,
        String,
        Option<String>,
        Option<String>,
    ) = sql::query_as(
        "SELECT agent_session_id, provider_generation_digest, model, resume_cause          FROM turn_cache_facts WHERE session_id = 'sess-800' AND turn_end_seq = 1",
    )
    .fetch_one(&db.pool)
    .await
    .expect("read replayed seq 1");
    assert_eq!(replayed_thread.as_deref(), Some("native-a"));
    assert_eq!(replayed_gen, "gen-1");
    assert_eq!(replayed_model.as_deref(), Some("claude-opus-4-6"));
    assert_eq!(replayed_cause, None);
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn r2_f17_f18_f19_preference_switch_live_refusal_and_null_replay_safety() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = Store::connect(
        &format!(
            "sqlite://{}?mode=rwc",
            dir.path().join("tcf-r2.db").display()
        ),
        dir.path().join("artifacts"),
    )
    .await
    .expect("connect sqlite");
    store.migrate().await.expect("migrate");

    let owner = "11111111111111111111111111111111";
    let acct = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
    store
        .insert_user(&sample_user(owner, "r2"))
        .await
        .expect("owner");

    let mut meta = sample_meta("sess-r2-tcf", owner, "claude-code", acct);
    meta.provider_generation_digest = "gen-1".to_owned();
    store.insert_session(&meta).await.expect("insert");
    store
        .update_agent_session_id("sess-r2-tcf", Some("native-1"))
        .await
        .expect("set native-1");
    store
        .update_config_options(
            "sess-r2-tcf",
            &json!([{ "id": "model", "currentValue": "model-a" }]),
        )
        .await
        .expect("worker confirms model-a");

    let usage_hit = || {
        Some(TurnUsage {
            total_tokens: 2_200,
            input_tokens: 2_000,
            output_tokens: 200,
            cached_input_tokens: Some(1_800),
            uncached_input_tokens: Some(200),
            cache_write_tokens: Some(200),
            reasoning_tokens: None,
        })
    };
    let usage_miss = || {
        Some(TurnUsage {
            total_tokens: 2_200,
            input_tokens: 2_000,
            output_tokens: 200,
            cached_input_tokens: Some(0),
            uncached_input_tokens: Some(2_000),
            cache_write_tokens: Some(2_000),
            reasoning_tokens: None,
        })
    };

    // F17: User selects model-b in config_preferences while model-a is still running
    // (no modelUsage in last_usage). Turn 1 must record model = None, NOT model-b!
    store
        .update_config_preferences("sess-r2-tcf", &json!({"model": "model-b"}))
        .await
        .expect("pending user pref switch");
    store
        .upsert_event_batch(
            &[Envelope {
                session_id: "sess-r2-tcf".into(),
                seq: 1,
                event: Event::TurnEnd {
                    stop_reason: "EndTurn".into(),
                    usage: usage_hit(),
                },
                cmid: None,
            }],
            &HashMap::from([("sess-r2-tcf".into(), 2)]),
        )
        .await
        .expect("turn 1");

    // Now worker confirms switch to model-b and Turn 2 sees zero cached reads
    // (expected after a real model switch!). Continuity must stay unknown (None),
    // NEVER unknown_vendor_retention!
    store
        .update_config_options(
            "sess-r2-tcf",
            &json!([{ "id": "model", "currentValue": "model-b" }]),
        )
        .await
        .expect("worker confirms model-b");
    store
        .upsert_event_batch(
            &[Envelope {
                session_id: "sess-r2-tcf".into(),
                seq: 2,
                event: Event::TurnEnd {
                    stop_reason: "EndTurn".into(),
                    usage: usage_miss(),
                },
                cmid: None,
            }],
            &HashMap::from([("sess-r2-tcf".into(), 3)]),
        )
        .await
        .expect("turn 2");

    // F18: Live-worker model refusal emits Lifecycle { Crashed } WITHOUT
    // `exited` or `starting` (worker stays alive!). Explicit retry Turn 3 on
    // the same warm worker must NOT be labeled `native_resume`!
    store
        .upsert_event_batch(
            &[
                Envelope {
                    session_id: "sess-r2-tcf".into(),
                    seq: 3,
                    event: Event::Lifecycle {
                        status: Status::Crashed,
                        detail: Some("The model refused to respond to this prompt.".to_owned()),
                    },
                    cmid: None,
                },
                Envelope {
                    session_id: "sess-r2-tcf".into(),
                    seq: 4,
                    event: Event::TurnEnd {
                        stop_reason: "EndTurn".into(),
                        usage: usage_hit(),
                    },
                    cmid: None,
                },
            ],
            &HashMap::from([("sess-r2-tcf".into(), 5)]),
        )
        .await
        .expect("refusal + retry turn 3");

    let metrics = store
        .session_cache_metrics("sess-r2-tcf", Some(owner), "claude-code", acct, 10)
        .await
        .expect("session metrics");
    let turn1 = metrics
        .recent_turns
        .iter()
        .find(|t| t.turn_end_seq == 1)
        .unwrap();
    let turn2 = metrics
        .recent_turns
        .iter()
        .find(|t| t.turn_end_seq == 2)
        .unwrap();
    let turn3 = metrics
        .recent_turns
        .iter()
        .find(|t| t.turn_end_seq == 4)
        .unwrap();
    assert_eq!(
        turn1.model, None,
        "F17: mid-turn pref change must leave turn 1 model unknown"
    );
    assert_eq!(turn2.model.as_deref(), Some("model-b"));
    assert_eq!(
        turn2.resume_cause, None,
        "F17: real model switch must not emit unknown_vendor_retention"
    );
    assert_eq!(
        turn3.resume_cause, None,
        "F18: live-worker refusal without worker exit/start must not be labeled native_resume"
    );

    // F19: Simulate a pre-migration row whose agent_session_id IS NULL while
    // provider_generation_digest and model are populated, then change the
    // session's current thread & model and replay seq 1's TurnEnd!
    let crate::store::StorageBackend::Sqlite(db) = &store.backend else {
        unreachable!();
    };
    sql::query(
        "UPDATE turn_cache_facts SET agent_session_id = NULL, model = 'model-legacy' \
         WHERE session_id = 'sess-r2-tcf' AND turn_end_seq = 1",
    )
    .execute(&db.pool)
    .await
    .expect("seed pre-migration null agent_session_id");

    store
        .update_agent_session_id("sess-r2-tcf", Some("native-2"))
        .await
        .expect("switch native thread");
    store
        .update_config_options(
            "sess-r2-tcf",
            &json!([{ "id": "model", "currentValue": "model-c" }]),
        )
        .await
        .expect("switch worker model");
    store
        .update_config_preferences("sess-r2-tcf", &json!({"model": "model-c"}))
        .await
        .expect("switch pref model");

    store
        .upsert_event_batch(
            &[Envelope {
                session_id: "sess-r2-tcf".into(),
                seq: 1,
                event: Event::TurnEnd {
                    stop_reason: "EndTurn".into(),
                    usage: usage_hit(),
                },
                cmid: None,
            }],
            &HashMap::from([("sess-r2-tcf".into(), 5)]),
        )
        .await
        .expect("replay seq 1");

    let (replayed_thread, replayed_gen, replayed_model, replayed_cause): (
        Option<String>,
        String,
        Option<String>,
        Option<String>,
    ) = sql::query_as(
        "SELECT agent_session_id, provider_generation_digest, model, resume_cause \
         FROM turn_cache_facts WHERE session_id = 'sess-r2-tcf' AND turn_end_seq = 1",
    )
    .fetch_one(&db.pool)
    .await
    .expect("read replayed row");
    assert_eq!(
        replayed_thread, None,
        "F19: replay must preserve historical NULL agent_session_id instead of filling current thread"
    );
    assert_eq!(replayed_gen, "gen-1");
    assert_eq!(replayed_model.as_deref(), Some("model-legacy"));
    assert_eq!(replayed_cause, None);

    // R3-F12: Worker selection `fable` with declared alias `claude-fable-5-2`,
    // sole usage row `claude-fable-5-2`, and conflicting pending user preference
    // `sonnet` must return None (never accept old model via worker alias list).
    let fable_opts = json!([{
        "id": "model",
        "currentValue": "fable",
        "_meta": {
            "cowboy.dev/configuration-equivalence": {
                "schema": 1,
                "value": "fable",
                "equivalent_values": ["claude-fable-5-2"]
            }
        }
    }]);
    let fable_usage = json!({
        "raw": { "_cowboy": { "modelUsage": [{ "model": "claude-fable-5-2" }] } }
    });
    assert_eq!(
        extract_session_model(
            Some(&fable_usage),
            Some(&json!({ "model": "sonnet" })),
            Some(&fable_opts),
        ),
        None,
        "R3-F12: conflicting user preference must override worker alias match"
    );
    assert_eq!(
        extract_session_model(
            Some(&fable_usage),
            Some(&json!({ "model": "fable" })),
            Some(&fable_opts),
        )
        .as_deref(),
        Some("claude-fable-5-2"),
        "R3-F12: matching worker preference must still accept declared alias usage"
    );
    assert_eq!(
        extract_session_model(
            Some(&fable_usage),
            Some(&json!({ "model": "claude-fable-5-2" })),
            Some(&fable_opts),
        )
        .as_deref(),
        Some("claude-fable-5-2"),
        "R3-F12: preference naming declared alias itself must still match"
    );

    // R3-F13: Replaying an already-persisted TurnEnd that has NO row in
    // `turn_cache_facts` yet (e.g. unprojected historical turn before backfill)
    // must create the fact using historical (unknown) attribution, NOT stamping
    // today's current model, native thread, or generation!
    sql::query(
        "DELETE FROM turn_cache_facts WHERE session_id = 'sess-r2-tcf' AND turn_end_seq = 1",
    )
    .execute(&db.pool)
    .await
    .expect("simulate unprojected historical TurnEnd");
    store
        .upsert_event_batch(
            &[Envelope {
                session_id: "sess-r2-tcf".into(),
                seq: 1,
                event: Event::TurnEnd {
                    stop_reason: "EndTurn".into(),
                    usage: usage_hit(),
                },
                cmid: None,
            }],
            &HashMap::from([("sess-r2-tcf".into(), 5)]),
        )
        .await
        .expect("replay unprojected historical TurnEnd");
    let (hist_ver, hist_gen, hist_model, hist_thread, hist_cause): (
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
    ) = sql::query_as(
        "SELECT provider_version, provider_generation_digest, model, agent_session_id, resume_cause \
         FROM turn_cache_facts WHERE session_id = 'sess-r2-tcf' AND turn_end_seq = 1",
    )
    .fetch_one(&db.pool)
    .await
    .expect("read unprojected replayed row");
    assert_eq!(
        hist_ver, "",
        "R3-F13: replay of unprojected TurnEnd must not stamp live provider_version"
    );
    assert_eq!(
        hist_gen, "",
        "R3-F13: replay of unprojected TurnEnd must not stamp live generation"
    );
    assert_eq!(
        hist_model, None,
        "R3-F13: replay of unprojected TurnEnd must not stamp live model"
    );
    assert_eq!(
        hist_thread, None,
        "R3-F13: replay of unprojected TurnEnd must not stamp live thread"
    );
    assert_eq!(hist_cause, None);
}

#[test]
fn break_segment_thresholds_and_boundaries() {
    let usage = NormalizedTurnCacheUsage {
        total_tokens: 30_000,
        inclusive_input_tokens: 30_000,
        cached_read_tokens: Some(0),
        cache_write_tokens: None,
        other_uncached_input_tokens: None,
        output_tokens: 0,
        reasoning_tokens: None,
    };
    let base = BreakSegmentInput {
        has_prior_turn: true,
        renewed: false,
        compacted: false,
        prev_compacted: false,
        usage: Some(usage),
    };
    for (cached, expected) in [
        (Some(0), Some(CacheBreakSegment::Tools)),
        (Some(511), Some(CacheBreakSegment::Tools)),
        (Some(512), Some(CacheBreakSegment::Instructions)),
        (Some(16_383), Some(CacheBreakSegment::Instructions)),
        (Some(16_384), Some(CacheBreakSegment::History)),
        (Some(21_000), None),
        (Some(30_000), None),
        (None, None),
    ] {
        assert_eq!(
            classify_break_segment(&BreakSegmentInput {
                usage: Some(NormalizedTurnCacheUsage {
                    cached_read_tokens: cached,
                    ..usage
                }),
                ..base
            }),
            expected
        );
    }
    for input in [
        BreakSegmentInput {
            has_prior_turn: false,
            ..base
        },
        BreakSegmentInput {
            renewed: true,
            ..base
        },
        BreakSegmentInput {
            compacted: true,
            ..base
        },
        BreakSegmentInput {
            prev_compacted: true,
            ..base
        },
        BreakSegmentInput {
            usage: Some(NormalizedTurnCacheUsage {
                inclusive_input_tokens: 4095,
                ..usage
            }),
            ..base
        },
        BreakSegmentInput {
            usage: None,
            ..base
        },
        BreakSegmentInput {
            usage: Some(NormalizedTurnCacheUsage {
                inclusive_input_tokens: 4096,
                cached_read_tokens: Some(2049),
                ..usage
            }),
            ..base
        },
    ] {
        assert_eq!(classify_break_segment(&input), None);
    }
}

#[tokio::test]
async fn sqlite_break_segments_include_prior_outside_recent_limit() {
    let (_dir, store) = sqlite_test_store().await;
    let owner = "ffffffffffffffffffffffffffffffff";
    let acct = "66666666-6666-6666-6666-666666666666";
    store
        .insert_user(&sample_user(owner, "frank"))
        .await
        .unwrap();
    store
        .insert_session(&sample_meta("sess-break", owner, "codex", acct))
        .await
        .unwrap();
    let events = [
        (30_000, 0),
        (30_000, 0),
        (30_000, 512),
        (30_000, 16_384),
        (10_000_000, 10_000_000),
        (500_000, 498_000),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (input, cached))| Envelope {
        session_id: "sess-break".into(),
        seq: i as u64 + 1,
        event: Event::TurnEnd {
            stop_reason: "EndTurn".into(),
            usage: Some(TurnUsage {
                total_tokens: input + 200,
                input_tokens: input,
                output_tokens: 200,
                cached_input_tokens: Some(cached),
                uncached_input_tokens: Some(input - cached),
                cache_write_tokens: None,
                reasoning_tokens: None,
            }),
        },
        cmid: None,
    })
    .collect::<Vec<_>>();
    store
        .upsert_event_batch(&events, &HashMap::from([("sess-break".into(), 6)]))
        .await
        .unwrap();
    let metrics = store
        .session_cache_metrics("sess-break", Some(owner), "codex", acct, 3)
        .await
        .unwrap();
    assert_eq!(
        metrics.break_segments,
        BTreeMap::from([
            ("tools".into(), 1),
            ("instructions".into(), 1),
            ("history".into(), 1),
        ])
    );
    assert_eq!(metrics.recent_turns.len(), 3);
    assert_eq!(metrics.recent_turns[0].break_segment, None);
    assert_eq!(metrics.recent_turns[1].break_segment, None);
    assert_eq!(
        metrics.recent_turns[2].break_segment.as_deref(),
        Some("history")
    );
}

async fn resume_attribution_compares_turns_of_the_same_agent_contract(url: &str) {
    type Observed = (
        i64,
        i32,
        String,
        Option<String>,
        Option<String>,
        Option<i64>,
    );
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect(url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let id = "switched-turns";
    let turn = |seq| Envelope {
        session_id: id.into(),
        seq,
        cmid: None,
        event: Event::TurnEnd {
            stop_reason: "end_turn".into(),
            usage: None,
        },
    };
    store
        .insert_session(&crate::store::fixtures::session(id))
        .await
        .unwrap();
    store
        .update_agent_session_id(id, Some("native-one"))
        .await
        .unwrap();
    store
        .upsert_event_batch(&[turn(0)], &HashMap::from([(id.into(), 1)]))
        .await
        .unwrap();
    crate::store::fixtures::advance_agent(&store, id, 2, "claude-code", "default", None).await;
    store
        .upsert_event_batch(&[turn(2)], &HashMap::from([(id.into(), 3)]))
        .await
        .unwrap();
    crate::store::fixtures::advance_agent(&store, id, 1, "codex", "default", Some("native-one"))
        .await;
    store
        .upsert_event_batch(&[turn(4)], &HashMap::from([(id.into(), 5)]))
        .await
        .unwrap();
    store.execute_for_test("UPDATE session_agents SET agent_id='archived',agent_revision=7 WHERE session_id='switched-turns' AND agent_no=1").await.unwrap();
    store
        .upsert_event_batch(&[turn(6)], &HashMap::from([(id.into(), 7)]))
        .await
        .unwrap();
    let query = "SELECT turn_end_seq,agent_no,provider,resume_cause,agent_id,agent_revision FROM turn_cache_facts WHERE session_id=$1 ORDER BY turn_end_seq";
    let rows: Vec<Observed> = match &store.backend {
        crate::store::StorageBackend::Postgres(db) => sql::query_as(query)
            .bind(id)
            .fetch_all(&db.pool)
            .await
            .unwrap(),
        crate::store::StorageBackend::Sqlite(db) => sql::query_as(query)
            .bind(id)
            .fetch_all(&db.pool)
            .await
            .unwrap(),
    };
    assert_eq!(
        rows,
        vec![
            (0, 1, "codex".into(), None, None, None),
            (2, 2, "claude-code".into(), None, None, None),
            (
                4,
                1,
                "codex".into(),
                Some("agent_switch".into()),
                None,
                None
            ),
            (6, 1, "codex".into(), None, Some("archived".into()), Some(7))
        ]
    );
}

#[tokio::test]
async fn resume_attribution_compares_turns_of_the_same_agent() {
    resume_attribution_compares_turns_of_the_same_agent_contract("sqlite::memory:").await;
}
#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture; just test-postgres"]
async fn postgres_resume_attribution_compares_turns_of_the_same_agent() {
    resume_attribution_compares_turns_of_the_same_agent_contract(
        &std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap(),
    )
    .await;
}

#[tokio::test]
async fn break_segments_never_compare_across_agents_or_context_reset() {
    let (_dir, store) = sqlite_test_store().await;
    let id = "break-agent";
    let meta = crate::store::fixtures::session(id);
    store.insert_session(&meta).await.unwrap();
    let turn = |seq, cached| Envelope {
        session_id: id.into(),
        seq,
        cmid: None,
        event: Event::TurnEnd {
            stop_reason: "end_turn".into(),
            usage: Some(TurnUsage {
                total_tokens: 30_200,
                input_tokens: 30_000,
                output_tokens: 200,
                cached_input_tokens: Some(cached),
                uncached_input_tokens: Some(30_000 - cached),
                cache_write_tokens: None,
                reasoning_tokens: None,
            }),
        },
    };
    store
        .upsert_event_batch(&[turn(0, 0)], &HashMap::from([(id.into(), 1)]))
        .await
        .unwrap();
    crate::store::fixtures::advance_agent(&store, id, 2, "codex", "default", None).await;
    store
        .upsert_event_batch(&[turn(2, 0), turn(3, 0)], &HashMap::from([(id.into(), 4)]))
        .await
        .unwrap();
    let reset = Envelope {
        session_id: id.into(),
        seq: 4,
        cmid: None,
        event: Event::Update {
            update: serde_json::json!({"sessionUpdate":crate::context_rollover::CLEAR_UPDATE}),
        },
    };
    store
        .upsert_event_batch(&[reset, turn(5, 0)], &HashMap::from([(id.into(), 6)]))
        .await
        .unwrap();
    let metrics = store
        .session_cache_metrics(id, meta.owner_user_id.as_deref(), "codex", "default", 10)
        .await
        .unwrap();
    assert_eq!(metrics.recent_turns.len(), 4);
    assert_eq!(metrics.recent_turns[0].break_segment, None);
    assert!(metrics.recent_turns[1].break_segment.is_some());
    assert_eq!(metrics.recent_turns[2].break_segment, None);
    assert_eq!(metrics.recent_turns[3].break_segment, None);
}

use super::*;

const NOW: i64 = 1_797_249_600_000; // December 2026
const ANTHROPIC: &str = "matrix-pi-anthropic";

fn quota() -> Value {
    json!({"model_usage":[
        {"model":"anthropic/claude-opus-5-5","token_count":{"inputTokens":1000,"cachedInputTokens":500,"cache_write_5m_tokens":100,"cache_write_1h_tokens":200,"outputTokens":100,"totalTokens":1100}},
        {"model":"anthropic/claude-sonnet-5-5","token_count":{"inputTokens":500,"cachedInputTokens":100,"cache_write_5m_tokens":0,"cache_write_1h_tokens":0,"outputTokens":50}}
    ],"rate_limit":{"provider":"anthropic","status":429,"observed_at":"2026-12-13T10:00:00Z","headers":{
        "anthropic-ratelimit-requests-remaining":"0","anthropic-ratelimit-input-tokens-limit":"4000","retry-after":"60",
        "authorization":"private","anthropic-ratelimit-tokens-reset":"secret","x-ratelimit-remaining-requests":"99"
    }}})
}

async fn contract(url: &str, artifacts: &std::path::Path) {
    let store = Store::connect(url, artifacts.to_owned()).await.unwrap();
    store.migrate().await.unwrap();
    let insert="INSERT INTO turn_cache_facts(session_id,session_created_at_ms,turn_end_seq,owner_user_id,provider,provider_account_id,occurred_at_ms,model,stop_reason,usage_observed,inclusive_input_tokens,cached_read_tokens,cache_write_tokens,output_tokens)
    VALUES ('pi-session',11,$1,'owner',$2,$3,$4,'unpriced','EndTurn',TRUE,1500,600,300,150)";
    for (index, (account, at)) in [
        ("a", NOW),
        ("a", NOW - 7 * DAY),
        ("a", NOW - 30 * DAY),
        ("a", NOW - 30 * DAY - 1),
        ("a", NOW + 1),
        ("b", NOW),
    ]
    .into_iter()
    .enumerate()
    {
        let seq = i64::try_from(index).unwrap() + 1;
        macro_rules! write {
            ($pool:expr) => {
                sql::query(insert)
                    .bind(seq)
                    .bind(ANTHROPIC)
                    .bind(account)
                    .bind(at)
                    .execute(&$pool)
                    .await
                    .unwrap()
            };
        }
        match &store.backend {
            StorageBackend::Postgres(db) => {
                write!(db.pool);
            }
            StorageBackend::Sqlite(db) => {
                write!(db.pool);
            }
        }
        let mut evidence = quota();
        if index == 1 {
            evidence["rate_limit"] = json!({"provider":"anthropic","status":200,"observed_at":"2026-12-13T11:00:00Z","headers":{"anthropic-ratelimit-requests-remaining":"10"}});
        }
        if account == "a" {
            store
                .capture_passive_quota("pi-session", u64::try_from(seq).unwrap(), &evidence)
                .await
                .unwrap();
        }
    }
    store
        .capture_passive_quota("pi-session", 1, &quota())
        .await
        .unwrap();
    check_identity_usage(&store).await;
    let view = store
        .passive_usage("owner", ANTHROPIC, "a", NOW)
        .await
        .unwrap();
    assert_eq!(view["today"]["turns"], 1);
    assert_eq!(view["days_7"]["turns"], 2);
    assert_eq!(view["days_30"]["turns"], 3);
    assert_eq!(view["today"]["input"], 1500);
    assert_eq!(view["today"]["cached_read"], 600);
    assert_eq!(view["today"]["uncached_input"], 600);
    assert_eq!(view["today"]["write_5m"], 100);
    assert_eq!(view["today"]["write_1h"], 200);
    assert_eq!(view["today"]["cache_share_pct"], 40.0);
    // Opus 200*4 + 500*.2 + 100*5 + 200*8 + 100*20, Sonnet 400*2 + 100*.1 + 50*10.
    assert_eq!(view["today"]["estimated_usd"], 0.00631);
    assert_eq!(view["days_30"]["estimated_usd"], 0.01893);
    assert_eq!(view["rate_limit"]["status"], 200);
    assert_eq!(view["last_429"]["retry_after"], "60");
    let other = store
        .passive_usage("owner", ANTHROPIC, "b", NOW)
        .await
        .unwrap();
    assert_eq!(other["today"]["turns"], 1);
    assert!(other["today"]["estimated_usd"].is_null());
    assert!(other["rate_limit"].is_null());
    assert_eq!(
        store
            .passive_usage("stranger", ANTHROPIC, "a", NOW)
            .await
            .unwrap()["days_30"]["turns"],
        0
    );
}

async fn check_identity_usage(store: &Store) {
    store.execute_for_test("UPDATE turn_cache_facts SET agent_id=CASE WHEN turn_end_seq=3 THEN 'archived' ELSE 'one' END,agent_revision=turn_end_seq WHERE turn_end_seq<=3").await.unwrap();
    store.execute_for_test("INSERT INTO turn_cache_facts(session_id,session_created_at_ms,turn_end_seq,owner_user_id,provider,provider_account_id,occurred_at_ms,stop_reason,usage_observed,inclusive_input_tokens,output_tokens,agent_id,agent_revision)
        SELECT session_id,12,turn_end_seq,owner_user_id,'sibling-runtime',provider_account_id,occurred_at_ms,stop_reason,TRUE,12,2,agent_id,8
        FROM turn_cache_facts WHERE turn_end_seq=1").await.unwrap();
    let report = store
        .identity_usage(
            "owner",
            &[
                (ANTHROPIC, "a"),
                (ANTHROPIC, "b"),
                (ANTHROPIC, "a"),
                ("sibling-runtime", "a"),
            ],
            NOW,
        )
        .await
        .unwrap();
    assert_eq!(report["all"]["days_30"]["turns"], 5);
    assert_eq!(report["agents"]["one"]["days_30"]["turns"], 3);
    assert_eq!(report["agents"]["archived"]["days_30"]["turns"], 1);
    assert_eq!(report["unattributed"]["days_30"]["turns"], 1);
    assert!(report["all"]["days_30"]["estimated_usd"].is_null());
    assert_eq!(report["credentials"]["a"]["last_429"]["retry_after"], "60");
}

#[tokio::test]
async fn sqlite_passive_usage() {
    let dir = tempfile::tempdir().unwrap();
    contract("sqlite::memory:", dir.path()).await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres"]
async fn postgres_passive_usage() {
    let dir = tempfile::tempdir().unwrap();
    contract(
        &std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap(),
        dir.path(),
    )
    .await;
}

#[test]
fn passive_headers_validate_budget_provider_time_and_status() {
    let raw = quota()["rate_limit"].clone();
    let value = serde_json::to_value(limits::Snapshot::parse(ANTHROPIC, &raw)).unwrap();
    assert_eq!(
        value["headers"],
        json!({"anthropic-ratelimit-requests-remaining":"0","anthropic-ratelimit-input-tokens-limit":"4000","retry-after":"60"})
    );
    assert!(limits::Snapshot::parse("matrix-pi-openai", &raw).is_none());
    let mut open = json!({"provider":"openai","status":503,"observed_at":"2026-12-12T00:00:00.001Z","headers":{"x-ratelimit-reset-requests":"2m3.5s","x-ratelimit-remaining-tokens":"0","x-ratelimit-reset-input-tokens":"2026-12-12T00:01:00Z"}});
    assert_eq!(
        serde_json::to_value(limits::Snapshot::parse("matrix-pi-openai", &open)).unwrap()["headers"],
        open["headers"]
    );
    open["status"] = json!(401);
    assert!(limits::Snapshot::parse("matrix-pi-openai", &open).is_none());
    open["status"] = json!(429);
    open["observed_at"] = json!("yesterday");
    assert!(limits::Snapshot::parse("matrix-pi-openai", &open).is_none());
}

#[test]
fn passive_pricing_preserves_unknowns_and_zeros() {
    let mut row = Fact {
        agent_id: None,
        at_ms: NOW,
        model: Some("openai/gpt-6.2-sol".into()),
        input: Some(1000),
        cached: Some(500),
        writes: Some(0),
        output: Some(100),
        session_id: String::new(),
        event_id: String::new(),
    };
    assert_eq!(
        Turn::from_fact("matrix-pi-openai", &row, None).cost,
        Some(2_050_000_000)
    );
    assert!(
        Turn::from_fact("matrix-pi-gemini", &row, None)
            .cost
            .is_none()
    );
    row.at_ms = 0;
    assert!(
        Turn::from_fact("matrix-pi-openai", &row, None)
            .cost
            .is_none()
    );
    row.at_ms = NOW;
    row.model = Some("anthropic/claude-opus-5-5".into());
    row.writes = Some(300);
    assert!(Turn::from_fact(ANTHROPIC, &row, None).cost.is_none());
    let first = || ModelRow::parse(&quota()["model_usage"][0]).unwrap();
    row.writes = None;
    assert_eq!(
        Turn::from_fact(ANTHROPIC, &row, Some(vec![first()])).fresh,
        Some(200)
    );
    row.writes = Some(299);
    assert!(
        Turn::from_fact(ANTHROPIC, &row, Some(vec![first()]))
            .cost
            .is_none()
    );
    let zero = ModelRow::parse(&quota()["model_usage"][1]).unwrap();
    assert_eq!((zero.write_5m, zero.write_1h), (Some(0), Some(0)));
}

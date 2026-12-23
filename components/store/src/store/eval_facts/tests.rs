use serde_json::json;

use super::*;
use crate::store::observed_sql as sql;

pub(super) async fn fixture(url: &str) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect(url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    (dir, store)
}

pub(super) fn postgres_url() -> String {
    std::env::var("COWBOY_TEST_POSTGRES_URL").expect("isolated database URL")
}

#[test]
fn every_family_rejects_unknown_dimension_values() {
    for &family in Family::ALL {
        let mut fact = sample(family, 100, "dimensions");
        for &(name, dim) in family.spec().dims {
            let (valid, invalid) = match dim {
                DimSpec::Closed(values) => (json!(values[0]), json!("unregistered_value")),
                DimSpec::Bool => (json!(false), json!("false")),
                DimSpec::Int => (json!(0), json!(0.5)),
                DimSpec::Hex16 => (json!("1234567890abcdef"), json!("1234567890ABCDEF")),
                DimSpec::Token48 => (json!("test-limit.1_b"), json!("secret/invalid")),
            };
            fact.dims.insert(name.into(), invalid);
            assert!(fact.validate().is_err(), "{family:?}.{name}");
            fact.dims.insert(name.into(), valid);
            assert!(fact.validate().is_ok(), "{family:?}.{name}");
        }

        fact.dims.insert("undeclared".into(), json!(true));
        assert!(fact.validate().is_err(), "{family:?}");
        fact.dims.remove("undeclared");
        fact.measures.insert("undeclared".into(), 1);
        assert!(fact.validate().is_err(), "{family:?}");
        let spec = family.spec();
        for &name in spec.metric_dims {
            assert!(
                spec.dims
                    .iter()
                    .any(|(key, kind)| *key == name && !matches!(kind, DimSpec::Hex16))
            );
        }
        assert!(
            spec.histogram_measures
                .iter()
                .all(|name| spec.measures.contains(name))
        );
    }
}

#[test]
fn fact_identity_uses_family_separator_and_canonical_source_key() {
    let key = ("sess-example", 123, 7);
    let live = EvalFact::new(Family::Turn, EvalLane::Capture, 300, &key).unwrap();
    let replay = EvalFact::new(Family::Turn, EvalLane::Projector, 200, &key).unwrap();
    assert_eq!(live.fact_id, "5c2e9f833b6cdeab94d296acf578172c");
    assert_eq!(live.fact_id, replay.fact_id);
    assert_ne!(
        live.fact_id,
        EvalFact::new(Family::ToolCall, EvalLane::Projector, 200, &key)
            .unwrap()
            .fact_id
    );
    assert_ne!(
        live.fact_id,
        EvalFact::new(
            Family::Turn,
            EvalLane::Capture,
            300,
            &("sess-example", 456, 7)
        )
        .unwrap()
        .fact_id
    );
}

fn sample(family: Family, at: i64, label: &str) -> EvalFact {
    EvalFact::new(family, EvalLane::Projector, at, &(label, at)).unwrap()
}

async fn ledger_insert_contract(store: &Store) {
    assert_eq!(store.evals_mode(), EvalsMode::Off);
    let mut fact = sample(Family::UserTurn, EVAL_HOUR_MS + 1, "ledger-only");
    fact.envelope = EvalEnvelope {
        session_id: Some("sess-ledger-\0only".into()),
        session_created_at_ms: Some(100),
        ..Default::default()
    };
    fact.dims
        .insert("text_key".into(), json!("fedcba0987654321"));
    assert_eq!(
        store
            .insert_eval_facts(std::slice::from_ref(&fact))
            .await
            .unwrap(),
        0
    );

    store.clone().set_evals_mode(EvalsMode::Monitor);
    assert_eq!(
        store
            .insert_eval_facts(&[fact.clone(), fact.clone()])
            .await
            .unwrap(),
        1
    );
    let mut replay = fact.clone();
    replay.observed_at_ms += EVAL_HOUR_MS;
    replay
        .dims
        .insert("text_key".into(), json!("1234567890abcdef"));
    assert_eq!(store.insert_eval_facts(&[replay]).await.unwrap(), 0);

    let session = EvalSessionKey {
        session_id: "sess-ledger-only".into(),
        session_created_at_ms: 100,
    };
    assert_eq!(
        store.eval_user_turn_text_keys(&session).await.unwrap(),
        ["fedcba0987654321"]
    );
    assert_eq!(
        store.retained_session_ids().await.unwrap(),
        ["sess-ledger-only"]
    );
    assert_eq!(store.next_session_number().await.unwrap(), 1);
    let health = store.eval_health_counts(EVAL_HOUR_MS).await.unwrap();
    assert_eq!(health.rows, 1);
    assert_eq!(health.facts, BTreeMap::from([(Family::UserTurn, 1)]));
}

#[tokio::test]
async fn sqlite_eval_ledger_insert_is_idempotent_and_retains_session_ids() {
    let (_dir, store) = fixture("sqlite::memory:").await;
    ledger_insert_contract(&store).await;
}
#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_eval_ledger_insert_is_idempotent_and_retains_session_ids() {
    let (_dir, store) = fixture(&postgres_url()).await;
    ledger_insert_contract(&store).await;
}

async fn reject_projector_checkpoint_in_ledger(store: &Store) {
    match store.eval_ledger().unwrap() {
        EvalLedger::Postgres(pool) => {
            sql::query("ALTER TABLE eval_projector_state ADD CHECK (cursor <> '12')")
                .execute(pool)
                .await
                .unwrap();
        }
        EvalLedger::Sqlite(ledger) => {
            sql::query(
                "CREATE TRIGGER reject_checkpoint BEFORE UPDATE ON eval_projector_state
                WHEN NEW.cursor = '12' BEGIN SELECT RAISE(ABORT, 'fixture write error'); END",
            )
            .execute(ledger.writer())
            .await
            .unwrap();
        }
    }
}

async fn cursor_advance_contract(store: &Store) {
    store.set_evals_mode(EvalsMode::Full);
    let fact = sample(Family::Turn, 100, "checkpoint");
    let first = json!({"seq": 5});
    assert!(
        store
            .eval_projector_cursor(Family::Turn.as_str())
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store
            .advance_eval_projector(
                Family::Turn.as_str(),
                Some(&first),
                std::slice::from_ref(&fact),
                None
            )
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .advance_eval_projector(
                Family::Turn.as_str(),
                None,
                &[],
                Some(EvalProjectorError::Timeout)
            )
            .await
            .unwrap(),
        0
    );
    let state = store
        .eval_projector_cursor(Family::Turn.as_str())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(state.cursor, first);
    assert_eq!(state.last_error_code, Some(EvalProjectorError::Timeout));
    assert_eq!(state.rows_projected, 1);
    let next = json!({"seq": 7});
    assert_eq!(
        store
            .advance_eval_projector(Family::Turn.as_str(), Some(&next), &[fact], None)
            .await
            .unwrap(),
        0
    );
    let state = store
        .eval_projector_cursor(Family::Turn.as_str())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(state.cursor, next);
    assert_eq!(state.last_error_code, None);
    assert_eq!(state.rows_projected, 1);

    reject_projector_checkpoint_in_ledger(store).await;
    let uncommitted = sample(Family::Turn, EVAL_HOUR_MS, "rejected-checkpoint");
    assert!(
        store
            .advance_eval_projector(
                Family::Turn.as_str(),
                Some(&json!(12)),
                &[uncommitted],
                None
            )
            .await
            .is_err()
    );
    assert_eq!(
        store
            .eval_projector_cursor(Family::Turn.as_str())
            .await
            .unwrap()
            .unwrap(),
        state
    );
    assert_eq!(store.eval_health_counts(0).await.unwrap().rows, 1);

    let claude = "llm_request.claude_otlp";
    let deepseek = "llm_request.deepseek_gateway";
    store
        .advance_eval_projector(claude, Some(&json!(20)), &[], None)
        .await
        .unwrap();
    store
        .advance_eval_projector(deepseek, Some(&json!(2)), &[], None)
        .await
        .unwrap();
    let health = store.eval_health_counts(0).await.unwrap();
    assert_eq!(health.projectors[claude].cursor, json!(20));
    assert_eq!(health.projectors[deepseek].cursor, json!(2));
    session_cursor_contract(store).await;
}

async fn session_cursor_contract(store: &Store) {
    let session = EvalSessionKey {
        session_id: "sess-example".into(),
        session_created_at_ms: 123,
    };
    let fact = sample(Family::ToolCall, 200, "session-checkpoint");
    assert_eq!(
        store
            .advance_eval_session_cursor(&session, 10, &[fact])
            .await
            .unwrap(),
        1
    );
    let stale = sample(Family::ToolCall, 300, "stale-checkpoint");
    assert_eq!(
        store
            .advance_eval_session_cursor(&session, 9, &[stale])
            .await
            .unwrap(),
        0
    );
    assert_eq!(store.eval_session_cursor(&session).await.unwrap(), Some(10));
    let other_incarnation = EvalSessionKey {
        session_created_at_ms: 456,
        ..session.clone()
    };
    assert_eq!(
        store.eval_session_cursor(&other_incarnation).await.unwrap(),
        None
    );
}

#[tokio::test]
async fn sqlite_eval_ledger_advances_cursors_with_facts() {
    let (_dir, store) = fixture("sqlite::memory:").await;
    cursor_advance_contract(&store).await;
}
#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_eval_ledger_advances_cursors_with_facts() {
    let (_dir, store) = fixture(&postgres_url()).await;
    cursor_advance_contract(&store).await;
}

async fn prune_contract(store: &Store) {
    const LANE: &str = "copy.test";
    store.set_evals_mode(EvalsMode::Monitor);
    let session = EvalSessionKey {
        session_id: "sess-pruned".into(),
        session_created_at_ms: 100,
    };
    let mut said = sample(Family::UserTurn, 1, "said");
    said.envelope.session_id = Some(session.session_id.clone());
    said.envelope.session_created_at_ms = Some(session.session_created_at_ms);
    said.dims
        .insert("text_key".into(), json!("fedcba0987654321"));
    let marker = sample(Family::ReleaseMarker, 1, "marker");
    let sent = [
        said.clone(),
        marker.clone(),
        sample(Family::Turn, 2, "sent"),
    ];
    assert_eq!(store.insert_eval_facts(&sent).await.unwrap(), 3);
    for (at, name) in [(3, "last sent"), (1, "unsent")] {
        let fact = [sample(Family::Turn, at, name)];
        assert_eq!(store.insert_eval_facts(&fact).await.unwrap(), 1);
    }
    let all = store
        .eval_facts_after(&EvalCopyCursor::default(), i64::MAX, 10)
        .await
        .unwrap();
    assert!(all[2].ingested_at_ms < all[3].ingested_at_ms);
    assert!(all[3].ingested_at_ms < all[4].ingested_at_ms);

    // Without a copy nothing was sent, so nothing goes.
    let prune = |cutoff| store.prune_sent_eval_facts(LANE, cutoff);
    assert_eq!(prune(i64::MAX).await.unwrap(), 0);
    assert_eq!(store.eval_unsent_facts(LANE).await.unwrap().facts, 5);

    store
        .advance_eval_copy(LANE, &all[3].cursor(), 4)
        .await
        .unwrap();
    let unsent = store.eval_unsent_facts(LANE).await.unwrap();
    assert_eq!((unsent.facts, unsent.oldest_observed_ms), (1, Some(1)));
    assert_eq!(prune(all[0].ingested_at_ms).await.unwrap(), 0);
    assert_eq!(prune(i64::MAX).await.unwrap(), 2);
    assert_eq!(prune(i64::MAX).await.unwrap(), 0);
    assert_eq!(
        store.eval_health_counts(0).await.unwrap().facts,
        BTreeMap::from([(Family::Turn, 2), (Family::ReleaseMarker, 1)])
    );
    // The last one that was sent keeps the times of new ones behind it.
    let start = EvalCopyCursor::default();
    let left = store.eval_facts_after(&start, i64::MAX, 10).await.unwrap();
    assert!(left.contains(&all[3]));

    // What must outlive a fact: the marker, the session and the text key.
    assert_eq!(store.insert_eval_facts(&[marker]).await.unwrap(), 0);
    assert_eq!(
        store.eval_ledger_session_ids().await.unwrap(),
        ["sess-pruned"]
    );
    assert_eq!(
        store.eval_user_turn_text_keys(&session).await.unwrap(),
        ["fedcba0987654321"]
    );
}

#[tokio::test]
async fn sqlite_eval_ledger_prunes_only_sent_facts() {
    let (_dir, store) = fixture("sqlite::memory:").await;
    prune_contract(&store).await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_eval_ledger_prunes_only_sent_facts() {
    let (_dir, store) = fixture(&postgres_url()).await;
    prune_contract(&store).await;
}

async fn account_window_contract(store: &Store) {
    let first = EvalAccountWindow {
        account_id: "account-a".into(),
        provider: "codex".into(),
        limit_id: "codex.primary".into(),
        observed_at_ms: 1_000,
        used_ppm: 500_000,
        resets_at_ms: Some(2_000),
    };
    assert!(!store.insert_eval_account_window(&first).await.unwrap());
    store.set_evals_mode(EvalsMode::Monitor);
    assert!(store.insert_eval_account_window(&first).await.unwrap());
    let retry = EvalAccountWindow {
        used_ppm: 111_000,
        ..first.clone()
    };
    assert!(!store.insert_eval_account_window(&retry).await.unwrap());
    let next = EvalAccountWindow {
        observed_at_ms: 2_000,
        used_ppm: 0,
        resets_at_ms: None,
        ..first.clone()
    };
    let second = EvalAccountWindow {
        limit_id: "codex.secondary".into(),
        ..next.clone()
    };
    assert!(store.insert_eval_account_window(&second).await.unwrap());
    assert!(store.insert_eval_account_window(&next).await.unwrap());
    let invalid = EvalAccountWindow {
        used_ppm: -1,
        ..first.clone()
    };
    assert!(store.insert_eval_account_window(&invalid).await.is_err());
    assert_eq!(
        store.eval_account_windows(1_000, None, 2).await.unwrap(),
        [first, next.clone()]
    );
    assert_eq!(
        store
            .eval_account_windows(1_000, Some(&next), 2)
            .await
            .unwrap(),
        std::slice::from_ref(&second)
    );
    assert_eq!(
        store
            .prune_eval_account_windows_before(2_000)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        store.eval_account_windows(0, None, 2).await.unwrap(),
        [next, second]
    );
}

#[tokio::test]
async fn sqlite_eval_account_windows_are_normalized_and_idempotent() {
    let (_dir, store) = fixture("sqlite::memory:").await;
    account_window_contract(&store).await;
}
#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_eval_account_windows_are_normalized_and_idempotent() {
    let (_dir, store) = fixture(&postgres_url()).await;
    account_window_contract(&store).await;
}

async fn digest_and_key_contract(store: &Store) {
    assert!(store.eval_user_text_hmac_key().await.is_err());
    store.set_evals_mode(EvalsMode::Monitor);
    let keys: i64 = read_ledger!(store.eval_ledger().unwrap(), |pool| sql::query_scalar(
        "SELECT COUNT(*) FROM eval_meta"
    )
    .fetch_one(pool)
    .await)
    .unwrap();
    assert_eq!(keys, 0, "migrations must not mint an HMAC key");
    let (first, second) = tokio::join!(
        store.eval_user_text_hmac_key(),
        store.eval_user_text_hmac_key()
    );
    assert_eq!(first.unwrap(), second.unwrap());
    let first = store
        .intern_eval_digest(
            EvalDigestKind::Config,
            &json!({"skills_catalog_digest": "catalog", "mcp_surface": "standard"}),
        )
        .await
        .unwrap();
    let second = store
        .intern_eval_digest(
            EvalDigestKind::Config,
            &json!({"mcp_surface": "standard", "skills_catalog_digest": "catalog"}),
        )
        .await
        .unwrap();
    assert_eq!(first, second);
    let rows: i64 = read_ledger!(store.eval_ledger().unwrap(), |pool| sql::query_scalar(
        "SELECT COUNT(*) FROM eval_digests"
    )
    .fetch_one(pool)
    .await)
    .unwrap();
    assert_eq!(rows, 1);
}

#[tokio::test]
async fn sqlite_eval_ledger_interns_digests_and_initializes_key_once() {
    let (_dir, store) = fixture("sqlite::memory:").await;
    digest_and_key_contract(&store).await;
}
#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_eval_ledger_interns_digests_and_initializes_key_once() {
    let (_dir, store) = fixture(&postgres_url()).await;
    digest_and_key_contract(&store).await;
}

#[tokio::test]
async fn sqlite_eval_ledger_writes_while_operational_writer_is_held() {
    use crate::store::fixtures::TestPool;

    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", dir.path().join("state.sqlite").display());
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    store.set_evals_mode(EvalsMode::Monitor);
    let TestPool::Sqlite(main) = store.test_pool() else {
        unreachable!()
    };
    let main_write = sql::immediate(main, "held_operational_writer")
        .await
        .unwrap();
    let fact = sample(Family::Turn, 1, "independent-write");
    assert_eq!(store.insert_eval_facts(&[fact]).await.unwrap(), 1);
    assert_eq!(store.eval_health_counts(0).await.unwrap().rows, 1);
    sql::rollback(main_write).await.unwrap();
    store.close_for_test().await;
}

#[tokio::test]
async fn sqlite_eval_ledger_reopens_the_same_file_through_directory_alias() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let durable_dir = dir.path().join("cowboy");
    let alias = dir.path().join("matrix");
    std::fs::create_dir(&durable_dir).unwrap();
    let durable = durable_dir.join("cowboy.sqlite3");
    std::fs::File::create(&durable).unwrap();
    symlink(&durable_dir, &alias).unwrap();
    symlink(&durable, durable_dir.join("matrix.sqlite3")).unwrap();
    let artifacts = dir.path().join("artifacts");
    let alias_url = format!("sqlite://{}", alias.join("matrix.sqlite3").display());
    let store = Store::connect(&alias_url, artifacts.clone()).await.unwrap();
    store.migrate().await.unwrap();
    store.set_evals_mode(EvalsMode::Monitor);
    let fact = sample(Family::Turn, 1, "directory-alias");
    assert_eq!(store.insert_eval_facts(&[fact]).await.unwrap(), 1);
    assert!(durable_dir.join("evals.sqlite").is_file());
    store.close_for_test().await;

    let url = format!("sqlite://{}", durable.display());
    let store = Store::connect(&url, artifacts).await.unwrap();
    assert_eq!(store.eval_health_counts(0).await.unwrap().rows, 1);
    store.close_for_test().await;
}

#[tokio::test]
async fn sqlite_eval_ledger_refuses_symlinked_database_and_sidecar() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", dir.path().join("state.sqlite").display());
    let victim = dir.path().join("untouched");
    std::fs::write(&victim, "unchanged").unwrap();
    for name in ["evals.sqlite", "evals.sqlite-wal"] {
        let path = dir.path().join(name);
        symlink(&victim, &path).unwrap();
        let result = Store::connect(&url, dir.path().join("artifacts")).await;
        assert!(
            result
                .err()
                .unwrap()
                .to_string()
                .contains("unsafe evals SQLite file")
        );
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "unchanged");
        std::fs::remove_file(path).unwrap();
    }
}

#[tokio::test]
async fn writes_get_later_times_when_the_clock_goes_back() {
    let (_dir, store) = fixture("sqlite::memory:").await;
    store.set_evals_mode(EvalsMode::Monitor);
    let EvalLedger::Sqlite(ledger) = store.eval_ledger().unwrap() else {
        unreachable!()
    };
    let facts = ["a", "b"].map(|label| sample(Family::Turn, 1, label));
    store.insert_eval_facts(&facts[..1]).await.unwrap();
    let ahead = now_ms() + 3_600_000;
    sql::query("UPDATE eval_facts SET ingested_at_ms = $1")
        .bind(ahead)
        .execute(ledger.writer())
        .await
        .unwrap();
    store.insert_eval_facts(&facts[1..]).await.unwrap();
    let all = store
        .eval_facts_after(&EvalCopyCursor::default(), i64::MAX, 10)
        .await
        .unwrap();
    assert_eq!(
        all.iter().map(|one| one.ingested_at_ms).collect::<Vec<_>>(),
        [ahead, ahead + 1]
    );
}

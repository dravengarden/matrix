use super::{Attempt, Binding, DAY_MS, Delegation, RETENTION_MS, Store, model};
use serde_json::json;

fn request(at: i64, read: u64, write: u64) -> Attempt {
    Attempt {
        id: at.to_string(),
        native: "native".into(),
        native_turn: Some("native-turn".into()),
        cowboy_turn: Some("turn".into()),
        account: "account".into(),
        effort: Some("high".into()),
        start_ms: at,
        end_ms: at + 10,
        start_source: "native_attempt_span".into(),
        usage_source: "native_api_log".into(),
        index: Some(1),
        success: true,
        role: "parent".into(),
        model: Some("model".into()),
        epoch: "epoch".into(),
        generation: "generation".into(),
        route: "messages".into(),
        prefix: "prefix".into(),
        compacted: Some(false),
        date: None,
        input: Some(32),
        read: Some(read),
        write: Some(write),
        write_5m: Some(0),
        write_1h: Some(write),
        output: Some(2),
    }
}

#[test]
fn classifies_evidence_and_preserves_unknown_retention() {
    let prior = request(100, 0, 100_000);
    let warm = request(200, 100_000, 50);
    let cold = request(300, 0, 120_000);
    assert_eq!(model::classify(&prior, &warm), "warm");
    assert_eq!(model::classify(&prior, &cold), "cold");
    assert_eq!(
        model::classify(&prior, &request(400, 10_000, 90_000)),
        "ambiguous"
    );
    assert_eq!(prior.retention_ms(), Some(3_600_000));
    assert_eq!(warm.retention_ms(), None);
    let mut changed = warm;
    changed.compacted = Some(true);
    changed.epoch = "new".into();
    assert_eq!(
        model::invalidations(&prior, &changed),
        ["worker_epoch", "compaction"]
    );
}

fn implicit_request(at: i64, input: u64, read: u64) -> Attempt {
    let mut attempt = request(at, read, 0);
    attempt.route = "codex".into();
    attempt.input = Some(input);
    attempt.write = None;
    attempt.write_5m = None;
    attempt.write_1h = None;
    attempt
}

#[test]
fn classifies_implicit_cache_wakes_with_comparable_input() {
    let prior = implicit_request(100, 2_000, 0);
    for (input, read, expected) in [
        (2_000, 1_600, "warm"),
        (2_500, 1_600, "warm"),
        (2_000, 200, "cold"),
        (2_000, 0, "cold"),
        (2_000, 201, "ambiguous"),
        (2_000, 1_599, "ambiguous"),
        (1_999, 1_999, "ambiguous"),
    ] {
        assert_eq!(
            model::classify(&prior, &implicit_request(200, input, read)),
            expected,
            "input {input}, read {read}"
        );
    }
    for read in [0, 1_023] {
        assert_eq!(
            model::classify(
                &implicit_request(100, 1_023, 0),
                &implicit_request(200, 1_023, read),
            ),
            "ambiguous"
        );
    }
    assert_eq!(
        model::classify(
            &implicit_request(100, 1_024, 0),
            &implicit_request(200, 1_024, 819),
        ),
        "warm"
    );
    assert_eq!(prior.retention_ms(), None);
}

#[test]
fn implicit_cache_fallback_requires_success_known_input_and_unknown_writes() {
    let prior = implicit_request(100, 2_000, 0);
    let warm = implicit_request(200, 2_000, 1_600);
    for (previous, next) in [
        (
            Attempt {
                input: None,
                ..prior.clone()
            },
            warm.clone(),
        ),
        (
            prior.clone(),
            Attempt {
                input: None,
                ..warm.clone()
            },
        ),
        (
            prior.clone(),
            Attempt {
                read: None,
                ..warm.clone()
            },
        ),
        (
            Attempt {
                success: false,
                ..prior.clone()
            },
            warm.clone(),
        ),
        (
            prior.clone(),
            Attempt {
                success: false,
                ..warm.clone()
            },
        ),
        (
            Attempt {
                write: Some(0),
                ..prior.clone()
            },
            warm.clone(),
        ),
        (
            prior.clone(),
            Attempt {
                write: Some(0),
                ..warm.clone()
            },
        ),
        (
            Attempt {
                write: Some(2_000),
                ..prior
            },
            Attempt {
                write: Some(0),
                ..warm
            },
        ),
    ] {
        assert_eq!(model::classify(&previous, &next), "ambiguous");
    }
}

#[test]
fn shadow_cache_estimates_charge_reads_and_bound_expiry() {
    let prior = request(100, 0, 100_000);
    let wake = request(100 + 3_700_000, 0, 100_000);
    let estimate = model::shadow(
        &prior,
        &wake,
        prior.retention_ms(),
        |_| Some(Delegation::Progressing),
        true,
        "cold",
    );
    assert_eq!(estimate["attempts"], 1);
    assert_eq!(estimate["first_due_ms"], 3_000_100);
    assert_eq!(estimate["est_read_cost"], 10_000.0);
    assert_eq!(estimate["est_saving"], 180_000.0);
    assert!(model::shadow(&prior, &wake, None, |_| None, true, "cold")["would_send"].is_null());
    let later = request(100 + DAY_MS, 0, 100_000);
    let estimate = model::shadow(
        &prior,
        &later,
        prior.retention_ms(),
        |_| Some(Delegation::Progressing),
        true,
        "cold",
    );
    assert_eq!(estimate["attempts"], 8);
    assert_eq!(estimate["est_saving"], -80_000.0);
}

async fn incremental_writes_preserve_only_the_anchored_retention(store: &Store, binding: &Binding) {
    let anchor = request(200, 0, 100_000);
    let middle = request(300, 100_000, 500);
    for attempt in [anchor, middle] {
        let event = binding.event(
            &format!("attempt:epoch:{}", attempt.start_ms),
            "request_observed",
            attempt.start_ms,
            &json!(attempt),
        );
        store.record_cache_events(&[event]).await.unwrap();
    }

    let mut tail = request(400, 100_500, 500);
    for (short, long, expected) in [
        (Some(0), Some(500), Some(3_600_000)),
        (None, Some(500), None),
        (Some(0), Some(0), None),
        (Some(500), Some(0), None),
        (Some(250), Some(250), None),
    ] {
        tail.write_5m = short;
        tail.write_1h = long;
        assert_eq!(tail.retention_ms(), None);
        assert_eq!(
            store
                .cache_retention_for_request(binding, &tail)
                .await
                .unwrap(),
            expected,
            "tail split {short:?}/{long:?}"
        );
    }

    let mut zero_write = request(400, 100_500, 0);
    zero_write.write_5m = None;
    zero_write.write_1h = None;
    assert_eq!(
        store
            .cache_retention_for_request(binding, &zero_write)
            .await
            .unwrap(),
        Some(3_600_000)
    );
}

async fn retained_cache_history_reserves_session_number(store: &Store, mut binding: Binding) {
    // This ID exists only in retained telemetry, as after a session purge.
    let number = store.next_session_number().await.unwrap();
    binding.session = format!("sess-{number}");
    let retained = binding.event("turn:purged", "request_observed", 1, &json!(null));
    binding.session.push_str("-invalid");
    let invalid = binding.event("turn:invalid", "request_observed", 1, &json!(null));
    store
        .record_cache_events(&[retained, invalid])
        .await
        .unwrap();
    assert_eq!(store.next_session_number().await.unwrap(), number + 1);
    assert_eq!(store.prune_cache_events(2 + RETENTION_MS).await.unwrap(), 2);
    assert_eq!(store.next_session_number().await.unwrap(), number);
}

async fn check_backend(url: &str, artifacts: &std::path::Path) {
    let store = Store::connect(url, artifacts.to_path_buf()).await.unwrap();
    store.migrate().await.unwrap();
    let binding = Binding {
        agent_no: 1,
        session: "session".into(),
        owner: "owner".into(),
        provider: "claude-code".into(),
        account: "account".into(),
        native: Some("native".into()),
        context: Some(100_000),
    };
    let attempt = request(100, 0, 100_000);
    let mut event = binding.event(
        "attempt:epoch:100",
        "request_observed",
        100,
        &json!(attempt),
    );
    event.turn_id = Some("turn".into());
    store.record_cache_events(&[event]).await.unwrap();
    store
        .record_cache_events(&[binding.event(
            "attempt:epoch:100",
            "request_observed",
            100,
            &json!(null),
        )])
        .await
        .unwrap();
    assert_eq!(
        store
            .heartbeat_events("owner", None, 1, 100)
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(
        store
            .heartbeat_events("another", None, 1, 100)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .heartbeat_events("owner", Some("session"), 1, 100)
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(
        store
            .heartbeat_events("owner", Some("other"), 1, 100)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .first_cache_request(&binding, "turn")
            .await
            .unwrap()
            .unwrap()
            .read,
        Some(0)
    );
    assert_eq!(
        store
            .previous_cache_request(&binding, 101)
            .await
            .unwrap()
            .unwrap()
            .write,
        Some(100_000)
    );
    assert_eq!(
        store.prune_cache_events(100 + RETENTION_MS).await.unwrap(),
        0
    );
    assert_eq!(
        store.prune_cache_events(101 + RETENTION_MS).await.unwrap(),
        1
    );
    incremental_writes_preserve_only_the_anchored_retention(&store, &binding).await;
    retained_cache_history_reserves_session_number(&store, binding).await;
}

#[tokio::test]
async fn sqlite_cache_events_contract() {
    let temp = tempfile::tempdir().unwrap();
    let url = format!(
        "sqlite://{}?mode=rwc",
        temp.path().join("cache.sqlite").display()
    );
    check_backend(&url, temp.path()).await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_cache_events_contract() {
    let url = std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap();
    let temp = tempfile::tempdir().unwrap();
    check_backend(&url, temp.path()).await;
}

#[tokio::test]
async fn delayed_cache_event_keeps_its_admitted_agent() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", dir.path().to_owned())
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let id = "delayed-cache";
    store
        .insert_session(&crate::store::fixtures::session(id))
        .await
        .unwrap();
    let binding = Binding {
        agent_no: 1,
        session: id.into(),
        owner: "owner".into(),
        provider: "codex".into(),
        account: "default".into(),
        native: None,
        context: None,
    };
    let fact = binding.event(
        "attempt:late",
        "request_observed",
        100,
        &json!(request(100, 0, 100_000)),
    );
    crate::store::fixtures::advance_agent(&store, id, 2, "codex", "default", None).await;
    store.record_cache_events(&[fact]).await.unwrap();
    let rows = store
        .heartbeat_events("owner", Some(id), 0, 200)
        .await
        .unwrap();
    assert_eq!(rows[0].agent_no, 1);
    let mut successor = binding.clone();
    successor.agent_no = 2;
    assert!(
        store
            .previous_cache_request(&successor, 101)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .previous_cache_request(&binding, 101)
            .await
            .unwrap()
            .is_some()
    );
}

/// An older release writes to the main database.
async fn old_event(store: &Store, id: &str, at_ms: i64, agent: &str) {
    store
        .execute_sql_for_test(&format!(
            "INSERT INTO session_cache_events (session_id,event_id,owner_user_id,provider,
                 account_id,at_ms,kind,payload,agent_no)
             VALUES ('session','{id}','owner','claude-code','account',{at_ms},
                 'request_observed','null',{agent})"
        ))
        .await
        .unwrap();
}

async fn reported(store: &Store) -> Vec<(String, i32)> {
    let events = store.heartbeat_events("owner", None, 0, i64::MAX).await;
    let mut events: Vec<_> = events
        .unwrap()
        .into_iter()
        .map(|event| (event.event_id, event.agent_no))
        .collect();
    events.sort();
    events
}

#[tokio::test]
async fn the_cache_events_of_an_older_release_are_in_the_report() {
    let temp = tempfile::tempdir().unwrap();
    let url = format!(
        "sqlite://{}?mode=rwc",
        temp.path().join("cache.sqlite").display()
    );
    let open = async || {
        let store = Store::connect(&url, temp.path().to_path_buf())
            .await
            .unwrap();
        store.migrate().await.unwrap();
        store
    };
    let now = chrono::Utc::now().timestamp_millis();
    let store = open().await;
    old_event(&store, "first", now - 1_000, "NULL").await;
    old_event(&store, "second", now - 900, "2").await;
    old_event(&store, "expired", now - RETENTION_MS - DAY_MS, "1").await;
    let known = |ids: &[(&str, i32)]| -> Vec<_> {
        ids.iter().map(|(id, no)| ((*id).to_owned(), *no)).collect()
    };
    assert_eq!(
        reported(&store).await,
        known(&[("first", 1), ("second", 2)])
    );

    // This release writes only beside the facts of Evals.
    let binding = Binding {
        agent_no: 3,
        session: "session".into(),
        owner: "owner".into(),
        provider: "claude-code".into(),
        account: "account".into(),
        native: None,
        context: None,
    };
    let event = binding.event("third", "request_observed", now - 800, &json!(null));
    store.record_cache_events(&[event]).await.unwrap();
    assert_eq!(
        store
            .texts("SELECT event_id FROM session_cache_events ORDER BY event_id")
            .await,
        ["expired", "first", "second"]
    );

    // An older release ran in between. The next start takes over its rows once.
    old_event(&store, "fourth", now - 700, "4").await;
    drop(store);
    let store = open().await;
    let all = known(&[("first", 1), ("fourth", 4), ("second", 2), ("third", 3)]);
    assert_eq!(reported(&store).await, all);
    assert_eq!(reported(&store).await, all);

    // Expired rows leave both places.
    assert_eq!(
        store
            .prune_cache_events(now + RETENTION_MS + 1)
            .await
            .unwrap(),
        4
    );
    assert!(reported(&store).await.is_empty());
    assert!(
        store
            .texts("SELECT event_id FROM session_cache_events")
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn a_copy_that_fails_is_no_report_with_missing_events() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", temp.path().to_owned())
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    old_event(&store, "first", now, "1").await;
    for statement in [
        "ALTER TABLE session_cache_events RENAME TO away",
        "ALTER TABLE away RENAME TO session_cache_events",
    ] {
        store.execute_sql_for_test(statement).await.unwrap();
        let report = store.heartbeat_events("owner", None, 0, i64::MAX).await;
        assert_eq!(report.is_err(), statement.ends_with("away"));
    }
    assert_eq!(reported(&store).await, [("first".to_owned(), 1)]);
}

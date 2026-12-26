//! The facts are in another file than the turns: what a crash, an older release or
//! a failure between the two leaves behind.
use super::*;
use crate::store::fixtures::SqliteWriteLatch;

const ID: &str = "sess-7";
const OWNER: &str = "0123456789abcdef0123456789abcdef";
const DAY_MS: i64 = 86_400_000;
const FACTS: &str =
    "SELECT turn_end_seq || ':' || coalesce(model,'') FROM turn_cache_facts ORDER BY turn_end_seq";
const EVENTS: &str = "SELECT CAST(count(*) AS TEXT) FROM events";

async fn open(dir: &std::path::Path) -> Store {
    let url = format!("sqlite://{}?mode=rwc", dir.join("main.sqlite").display());
    let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    store
}

async fn started(dir: &std::path::Path) -> Store {
    let store = open(dir).await;
    store
        .insert_user(&sample_user(OWNER, "owner"))
        .await
        .unwrap();
    let meta = sample_meta(ID, OWNER, "codex", "default");
    store.insert_session(&meta).await.unwrap();
    store
}

async fn end_turn(store: &Store, seq: u64) {
    let turn = Envelope {
        session_id: ID.into(),
        seq,
        event: Event::TurnEnd {
            stop_reason: "EndTurn".into(),
            usage: None,
        },
        cmid: None,
    };
    let next = HashMap::from([(ID.to_owned(), seq + 1)]);
    store.upsert_event_batch(&[turn], &next).await.unwrap();
}

/// No fact can be written, as when the process ends before it.
async fn hide(store: &Store, hidden: bool) {
    let statement = if hidden {
        "ALTER TABLE turn_cache_facts RENAME TO away"
    } else {
        "ALTER TABLE away RENAME TO turn_cache_facts"
    };
    store.execute_facts(statement).await;
}

async fn old_fact(store: &Store, seq: i64, at_ms: i64) {
    let insert = format!(
        "INSERT INTO turn_cache_facts(session_id,session_created_at_ms,turn_end_seq,
             occurred_at_ms,owner_user_id,provider,provider_account_id,stop_reason,model)
         SELECT id,created_at_ms,{seq},{at_ms},'{OWNER}','codex','default','end_turn','old'
         FROM sessions"
    );
    store.execute_for_test(&insert).await.unwrap();
}

async fn reconcile(store: &Store) {
    store.begin_turn_cache_reconcile().await.unwrap();
    let done = store.backfill_turn_cache_facts_batch(500, DEFAULT_RETENTION_DAYS);
    assert!(done.await.unwrap().completed);
}

#[tokio::test]
async fn a_turn_without_its_fact_gets_it_at_the_next_start() {
    let dir = tempfile::tempdir().unwrap();
    let store = started(dir.path()).await;
    end_turn(&store, 0).await;
    hide(&store, true).await;
    end_turn(&store, 1).await;
    hide(&store, false).await;
    assert_eq!(store.texts(EVENTS).await, ["2"], "the turn is kept");
    assert_eq!(store.fact_texts(FACTS).await, ["0:"]);
    drop(store);

    let store = open(dir.path()).await;
    for _ in 0..2 {
        reconcile(&store).await;
        assert_eq!(store.fact_texts(FACTS).await, ["0:", "1:"]);
    }
    let main = store.texts("SELECT session_id FROM turn_cache_facts").await;
    assert!(main.is_empty(), "nothing writes the old table: {main:?}");
}

#[tokio::test]
async fn the_facts_of_an_older_release_are_taken_over_at_each_start() {
    let dir = tempfile::tempdir().unwrap();
    let store = started(dir.path()).await;
    let now = chrono::Utc::now().timestamp_millis();
    old_fact(&store, 10, now).await;
    old_fact(&store, 11, now - (DEFAULT_RETENTION_DAYS + 1) * DAY_MS).await;
    end_turn(&store, 0).await;
    assert_eq!(store.fact_texts(FACTS).await, ["0:", "10:old"]);
    let own = "UPDATE turn_cache_facts SET model='new' WHERE turn_end_seq=10";
    store.execute_facts(own).await;
    drop(store);

    // The older release ran again in between.
    let store = open(dir.path()).await;
    old_fact(&store, 12, now).await;
    reconcile(&store).await;
    let all = ["0:", "10:new", "12:old"];
    assert_eq!(store.fact_texts(FACTS).await, all);
    assert_eq!(store.next_session_number().await.unwrap(), 8);
}

#[tokio::test]
async fn half_a_copy_is_not_read_and_the_next_call_ends_it() {
    let dir = tempfile::tempdir().unwrap();
    let store = started(dir.path()).await;
    let now = chrono::Utc::now().timestamp_millis();
    let many = format!(
        "WITH RECURSIVE n(seq) AS (SELECT 0 UNION ALL SELECT seq+1 FROM n WHERE seq<2499)
         INSERT INTO turn_cache_facts(session_id,session_created_at_ms,turn_end_seq,occurred_at_ms,
             owner_user_id,provider,provider_account_id,stop_reason)
         SELECT 'sess-7',1,seq,{now},'{OWNER}','codex','default','end_turn' FROM n"
    );
    store.execute_for_test(&many).await.unwrap();
    store
        .execute_facts(
            "CREATE TRIGGER stop BEFORE INSERT ON turn_cache_facts WHEN new.turn_end_seq=1500
             BEGIN SELECT RAISE(ABORT,'stop'); END",
        )
        .await;
    let metrics = async || {
        let metrics = store.account_cache_metrics(OWNER, "codex", "default", 0, i64::MAX, "all");
        metrics.await.map(|metrics| metrics.totals.total_turns)
    };
    assert!(metrics().await.is_err());
    let count = "SELECT CAST(count(*) AS TEXT) FROM turn_cache_facts";
    assert_eq!(store.fact_texts(count).await, ["1000"]);
    store.execute_facts("DROP TRIGGER stop").await;
    assert_eq!(metrics().await.unwrap(), 2_500);
}

#[tokio::test]
async fn a_clear_or_purge_does_not_delete_a_turn_whose_fact_cannot_be_kept() {
    let dir = tempfile::tempdir().unwrap();
    let store = started(dir.path()).await;
    end_turn(&store, 0).await;
    assert_eq!(store.fact_texts(FACTS).await, ["0:"]);

    hide(&store, true).await;
    end_turn(&store, 1).await;
    store.clear_events(ID, i64::MAX).await.unwrap();
    assert_eq!(store.texts(EVENTS).await, ["0"]);
    assert_eq!(store.texts(FACTS).await, ["0:", "1:"]);

    // The session without a transcript goes in the same purge.
    let other = sample_meta("sess-8", OWNER, "codex", "default");
    store.insert_session(&other).await.unwrap();
    store.delete_session("sess-8").await.unwrap();
    end_turn(&store, 5).await;
    store.delete_session(ID).await.unwrap();
    assert_eq!(store.purge_deleted(0).await.unwrap(), 2);
    assert_eq!(store.texts(EVENTS).await, ["0"]);
    assert_eq!(store.texts(FACTS).await, ["0:", "1:", "5:"]);
    let own = "UPDATE away SET model='own'";
    store.execute_facts(own).await;
    hide(&store, false).await;
    drop(store);

    let store = open(dir.path()).await;
    reconcile(&store).await;
    assert_eq!(store.fact_texts(FACTS).await, ["0:own", "1:", "5:"]);
}

#[tokio::test]
async fn a_clear_goes_on_when_the_facts_cannot_be_copied() {
    let dir = tempfile::tempdir().unwrap();
    let store = started(dir.path()).await;
    store.set_evals_mode(crate::store::eval_facts::EvalsMode::Monitor);
    let now = chrono::Utc::now().timestamp_millis();
    old_fact(&store, 0, now).await;
    store
        .execute_facts(
            "CREATE TRIGGER stop BEFORE INSERT ON turn_cache_facts
             BEGIN SELECT RAISE(ABORT,'stop'); END",
        )
        .await;
    end_turn(&store, 0).await;
    end_turn(&store, 1).await;
    store.clear_events(ID, i64::MAX).await.unwrap();
    assert_eq!(store.texts(EVENTS).await, ["0"]);
    assert_eq!(store.texts(FACTS).await, ["0:old", "1:"]);
    let turns = "SELECT turn_seq || ':' || coalesce(model,'') FROM eval_facts
                 WHERE family='turn' ORDER BY turn_seq";
    assert_eq!(store.fact_texts(turns).await, ["0:old", "1:"]);
    store.execute_facts("DROP TRIGGER stop").await;
    drop(store);

    let store = open(dir.path()).await;
    reconcile(&store).await;
    assert_eq!(store.fact_texts(FACTS).await, ["0:old", "1:"]);
}

#[tokio::test]
async fn a_turn_that_ends_while_a_clear_begins_keeps_its_fact() {
    let dir = tempfile::tempdir().unwrap();
    let store = started(dir.path()).await;
    reconcile(&store).await;
    hide(&store, true).await;
    end_turn(&store, 0).await;
    hide(&store, false).await;

    // The clear has looked for the turns and writes the fact of the first.
    let latch = SqliteWriteLatch::new("transactions::begin_write_tx_sqlite");
    let clear = latch.scope(store.clear_events(ID, i64::MAX));
    tokio::pin!(clear);
    tokio::select! {
        () = latch.reached() => (),
        done = &mut clear => panic!("the clear did not wait: {done:?}"),
    }
    let late = "INSERT INTO events(session_id,seq,payload)
                SELECT session_id,1,json_set(payload,'$.seq',1) FROM events";
    store.execute_for_test(late).await.unwrap();
    latch.release();
    clear.await.unwrap();
    assert_eq!(store.texts(EVENTS).await, ["0"]);
    assert_eq!(store.fact_texts(FACTS).await, ["0:", "1:"]);
}

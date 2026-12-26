use std::cell::Cell;

use serde_json::json;

use super::*;
use crate::agent_model::Status;
use crate::store::fixtures::{TranscriptHome, session};
use crate::store::transcripts::Find;
use crate::transcript_anchors::SUBAGENT_UPDATE;

const OWNER: &str = "11111111111111111111111111111111";
const HOUR_MS: i64 = 3_600_000;

thread_local! {
    static CRASH: Cell<Option<Step>> = const { Cell::new(None) };
}

pub(super) fn crash_before(step: Step) -> anyhow::Result<()> {
    anyhow::ensure!(CRASH.get() != Some(step), "crashed before {step:?}");
    Ok(())
}

fn envelope(seq: u64, event: Event) -> Envelope {
    Envelope {
        session_id: "s".to_owned(),
        seq,
        event,
        cmid: None,
    }
}

fn permission(id: &str) -> Event {
    serde_json::from_value(json!({"kind": "permission_request", "request_id": id,
        "tool_call": {}, "options": []}))
    .unwrap()
}

fn subagent(state: &str, revision: u64, terminal: Option<u64>) -> Event {
    let mut update = json!({"sessionUpdate": SUBAGENT_UPDATE, "sessionId": "child",
        "incarnation": "w", "state": state, "revision": revision});
    if let Some(terminal) = terminal {
        update["terminalSeq"] = json!(terminal);
        update["stopReason"] = json!("end_turn");
    }
    Event::Update { update }
}

fn turn_end(reason: &str) -> Event {
    Event::TurnEnd {
        stop_reason: reason.to_owned(),
        usage: None,
    }
}

struct World {
    store: Store,
    home: TranscriptHome,
    dir: tempfile::TempDir,
}

impl World {
    /// Session `s` with one subagent that works, stored by the Hub and moved.
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let url = format!(
            "sqlite://{}?mode=rwc",
            dir.path().join("m.sqlite3").display()
        );
        let store = Store::connect(&url, dir.path().join("a")).await.unwrap();
        store.observe_origin(dir.path().to_owned()).await.unwrap();
        store.migrate().await.unwrap();
        store
            .insert_user(&crate::store::ProductUser {
                id: OWNER.into(),
                username: "owner".into(),
                password_algo: "argon2id".into(),
                password_hash: "test-hash".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
                disabled_at_ms: None,
            })
            .await
            .unwrap();
        let mut meta = session("s");
        meta.owner_user_id = Some(OWNER.into());
        store.insert_session(&meta).await.unwrap();
        let first = envelope(0, subagent("running", 1, None));
        let next = std::collections::HashMap::from([("s".to_owned(), 1)]);
        store.upsert_event_batch(&[first], &next).await.unwrap();
        let home = TranscriptHome::new(&store).await;
        home.take(&store, "s", &[]).await;
        Self { store, home, dir }
    }

    async fn texts(&self, query: &str) -> Vec<String> {
        self.store.texts(query).await
    }

    async fn intents(&self) -> Vec<String> {
        self.texts("SELECT dedupe_key FROM notification_intents ORDER BY dedupe_key")
            .await
    }

    async fn position(&self) -> String {
        let all = self
            .texts("SELECT CAST(next_seq AS TEXT) FROM sessions WHERE id = 's'")
            .await;
        all.concat()
    }

    /// Everything that the rows leave outside of the ledger.
    async fn effects(&self) -> (String, Vec<String>, Vec<String>, Vec<String>) {
        (
            self.position().await,
            self.intents().await,
            self.texts("SELECT id || state FROM runtime_incidents ORDER BY id")
                .await,
            self.store
                .fact_texts(
                    "SELECT session_id || ':' || turn_end_seq FROM turn_cache_facts ORDER BY 1",
                )
                .await,
        )
    }
}

fn story() -> Vec<Envelope> {
    let events = [
        permission("p"),
        subagent("idle", 2, Some(2)),
        turn_end("error: the model failed"),
    ];
    (1..)
        .zip(events)
        .map(|(seq, event)| envelope(seq, event))
        .collect()
}

fn told() -> Vec<String> {
    [
        "entity:s:child:2",
        "incident:turn-error:s:3",
        "req:perm:s:1",
    ]
    .map(str::to_owned)
    .into()
}

/// Both kinds that the event batch writes for a session in the main Store. The
/// end of the subagent is in a row below the position.
#[tokio::test]
async fn a_permission_request_and_the_end_of_a_subagent_notify_the_owner() {
    let world = World::new().await;
    world.home.append("s", story()).await;
    assert!(world.intents().await.is_empty());
    let mut rows = world.store.transcript("s").await.unwrap();
    let rows = rows.find(&Find::default()).await.unwrap();
    let seqs: Vec<_> = rows.iter().map(|row| row.seq).collect();
    assert_eq!(seqs, [0, 1, 3], "the end replaced row 0");

    apply(&world.store, "s", Seen::Live).await.unwrap();
    assert_eq!(world.intents().await, told());
    assert_eq!(world.position().await, "4");
    let before = world.effects().await;
    apply(&world.store, "s", Seen::Live).await.unwrap();
    assert_eq!(world.effects().await, before);
}

#[tokio::test]
async fn a_crash_between_any_two_steps_loses_and_repeats_nothing() {
    let world = World::new().await;
    world.home.append("s", story()).await;
    apply(&world.store, "s", Seen::Live).await.unwrap();
    let whole = world.effects().await;
    for step in STEPS {
        let world = World::new().await;
        world.home.append("s", story()).await;
        CRASH.set(Some(*step));
        let error = apply(&world.store, "s", Seen::Live).await.unwrap_err();
        CRASH.set(None);
        assert!(error.to_string().contains("crashed before"));
        assert_eq!(world.position().await, "1", "before {step:?}");
        assert!(catch_up(&world.store).await.unwrap().is_empty());
        assert_eq!(world.effects().await, whole, "crash before {step:?}");
    }
}

/// With the incidents in the ledger too, each row brings its own. The start that
/// applies the rows cannot write there yet.
#[tokio::test]
async fn a_start_before_the_home_is_open_loses_no_incident() {
    let incidents = "SELECT id,state FROM core_signal_incidents";
    for step in STEPS {
        let world = World::new().await;
        world.home.take_incidents(&world.store).await.unwrap();
        let mut commit = world.home.commit_of("s", story()).await;
        commit.incidents =
            crate::server::background_jobs::lifecycle_incidents::incidents_of(&commit);
        crate::transcript::sqlite::store(&world.home.ledger, commit.into())
            .await
            .unwrap();
        let stored = world.home.pairs(incidents);
        assert_eq!(stored, [("turn-error:s:3".into(), "failed".into())]);
        CRASH.set(Some(*step));
        apply(&world.store, "s", Seen::Live).await.unwrap_err();
        CRASH.set(None);

        let url = format!("sqlite://{}", world.dir.path().join("m.sqlite3").display());
        let next = Store::connect(&url, world.dir.path().join("a")).await;
        let next = next.unwrap();
        let state = world.dir.path().to_owned();
        next.observe_origin(state).await.unwrap();
        next.locate_transcripts(world.home.path()).await.unwrap();
        next.locate_incidents(Some(world.home.path()))
            .await
            .unwrap();
        assert!(catch_up(&next).await.unwrap().is_empty());
        assert_eq!(world.position().await, "4", "{step:?}");
        assert_eq!(world.intents().await, told());
        assert_eq!(world.home.pairs(incidents), stored);
        assert_eq!(next.incident_writes_lost(), 0);
        let old = "SELECT id FROM runtime_incidents";
        assert!(world.texts(old).await.is_empty());
    }
}

/// The rows of one commit have one time, so only their order says which crash a
/// recovery ended.
#[tokio::test]
async fn a_repeated_recovery_leaves_a_later_crash_open() {
    let world = World::new().await;
    let lifecycle = |seq, status| {
        let detail = (status == Status::Crashed).then(|| "exit status 1".to_owned());
        envelope(seq, Event::Lifecycle { status, detail })
    };
    let rows = [Status::Crashed, Status::Running, Status::Crashed];
    let rows = (1..).zip(rows).map(|(seq, status)| lifecycle(seq, status));
    world.home.append("s", rows.collect()).await;
    CRASH.set(Some(Step::Settle));
    apply(&world.store, "s", Seen::Live).await.unwrap_err();
    CRASH.set(None);
    let states = ["lifecycle:s:1recovered", "lifecycle:s:3active"];
    assert_eq!(world.effects().await.2, states);
    assert!(catch_up(&world.store).await.unwrap().is_empty());
    assert_eq!(world.effects().await.2, states);
}

/// The Hub had written an occurrence before the move, or the main Store came
/// from a backup and the ledger did not.
#[tokio::test]
async fn an_occurrence_that_is_known_stays_one() {
    let world = World::new().await;
    world.home.append("s", story()).await;
    let known = Occurrence::permission("s", 1);
    world.store.record_occurrence(&known, 7).await.unwrap();
    apply(&world.store, "s", Seen::AtStart).await.unwrap();
    assert_eq!(world.intents().await, told());
    let at = "SELECT CAST(created_at_ms AS TEXT) FROM notification_intents \
              WHERE dedupe_key = 'req:perm:s:1'";
    assert_eq!(world.texts(at).await, ["7"], "the first record stays");
}

/// The main Store comes from a backup and the ledger does not. The rows that
/// it lacks are applied, but the owner may have heard of them long ago.
#[tokio::test]
async fn after_a_restore_the_missing_rows_notify_nobody() {
    let world = World::new().await;
    let backup = world.dir.path().join("backup.sqlite3");
    let copy = format!("VACUUM INTO '{}'", backup.display());
    world.store.execute_for_test(&copy).await.unwrap();
    // The mark that every backup carries. Without one, a copy from the running
    // start looks like the file itself.
    let url = format!("sqlite://{}", backup.display());
    let copied = Store::connect(&url, world.dir.path().join("a")).await;
    let mark = format!(
        "PRAGMA application_id = {}",
        crate::file_origin::SNAPSHOT_ID
    );
    copied.unwrap().execute_for_test(&mark).await.unwrap();
    world.home.append("s", story()).await;
    apply(&world.store, "s", Seen::Live).await.unwrap();
    assert_eq!(world.intents().await, told());
    let start = async |file: &std::path::Path| {
        let url = format!("sqlite://{}", file.display());
        let store = Store::connect(&url, world.dir.path().join("a")).await;
        let store = store.unwrap();
        let state = world.dir.path().to_owned();
        store.observe_origin(state).await.unwrap();
        store.locate_transcripts(world.home.path()).await.unwrap();
        store
    };
    let intents = async |store: &Store| {
        let all = "SELECT dedupe_key FROM notification_intents ORDER BY dedupe_key";
        store.texts(all).await
    };

    let restored = start(&backup).await;
    assert!(restored.restored_behind_ledger("s").await.unwrap());
    assert!(catch_up(&restored).await.unwrap().is_empty());
    assert!(intents(&restored).await.is_empty());
    let incidents = "SELECT id FROM runtime_incidents";
    assert_eq!(restored.texts(incidents).await, ["turn-error:s:3"]);
    let next = "SELECT CAST(next_seq AS TEXT) FROM sessions WHERE id = 's'";
    assert_eq!(restored.texts(next).await, ["4"]);
    // The live rows after it are new to everybody.
    let event = |seq| vec![envelope(seq, permission(&format!("later-{seq}")))];
    world.home.append("s", event(4)).await;
    apply(&restored, "s", Seen::Live).await.unwrap();
    assert_eq!(intents(&restored).await, ["req:perm:s:4"]);

    // So are those that a crash left behind after the restore.
    world.home.append("s", event(5)).await;
    drop(restored);
    let next = start(&backup).await;
    assert!(!next.restored_behind_ledger("s").await.unwrap());
    assert!(catch_up(&next).await.unwrap().is_empty());
    assert_eq!(intents(&next).await, ["req:perm:s:4", "req:perm:s:5"]);
}

/// A restore is over for a session that misses no rows, too.
#[tokio::test]
async fn a_restore_without_missing_rows_silences_nothing_later() {
    let world = World::new().await;
    std::fs::remove_file(world.dir.path().join("file-witness.json")).unwrap();
    let url = format!("sqlite://{}", world.dir.path().join("m.sqlite3").display());
    let store = Store::connect(&url, world.dir.path().join("a"))
        .await
        .unwrap();
    let state = world.dir.path().to_owned();
    store.observe_origin(state).await.unwrap();
    store.locate_transcripts(world.home.path()).await.unwrap();
    assert!(store.restored_behind_ledger("s").await.unwrap());
    assert!(catch_up(&store).await.unwrap().is_empty());
    assert!(!store.restored_behind_ledger("s").await.unwrap());
}

/// Its time counts from the event and not from the restart that finds it.
#[tokio::test]
async fn an_old_event_notifies_nobody() {
    let world = World::new().await;
    world.home.append("s", story()).await;
    world.home.age(2 * HOUR_MS);
    apply(&world.store, "s", Seen::AtStart).await.unwrap();
    assert_eq!(world.position().await, "4");
    let open = "SELECT dedupe_key FROM notification_intents WHERE expires_at_ms > ";
    let now = crate::usage::now_ms();
    assert!(world.texts(&format!("{open}{now}")).await.is_empty());
}

/// Neither may begin at zero: that would tell the owner everything again.
#[tokio::test]
async fn a_position_that_does_not_fit_holds_the_session() {
    let world = World::new().await;
    world.home.append("s", story()).await;
    world
        .store
        .execute_for_test("UPDATE sessions SET next_seq = 9")
        .await
        .unwrap();
    assert_eq!(catch_up(&world.store).await.unwrap(), ["s"]);
    assert_eq!(world.position().await, "9");
    assert!(world.intents().await.is_empty());

    let hub = crate::core::Hub::new();
    crate::server::startup_restore::restore_hub_from_store(&world.store, &hub)
        .await
        .unwrap();
    assert_eq!(hub.sessions_held_for_history(), ["s"]);
}

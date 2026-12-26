use std::collections::BTreeSet;

use serde_json::json;

use super::*;
use crate::actor_ledger::{HomeWriter, RecoveryEvidence, Startup};
use crate::model::settings_keys as keys;
use crate::session_import::{self, Column, Setting};
use crate::session_rows::{SessionTables, Tx};
use crate::store::Store;
use crate::store::fixtures::{TestPool, session};
use crate::store::session_export::schema;
use crate::{session_binding, session_import::MARK};

const S: &str = "sess-1";

/// Columns of a session that neither its actor nor its worker has.
const ELSEWHERE: &[&str] = &[
    // The library and the Trash.
    "folder_id",
    "position",
    "trashed_at_ms",
    "purge_after_at_ms",
    "deleted_at_ms",
    // Follow from the transcript and from the last commit.
    "next_seq",
    "updated_at_ms",
    // No code reads or writes them.
    "auto_resume",
    "awaiting_user",
    "done",
    "judge_runs",
];

/// The same for its settings that go on living in the main Store.
const SETTINGS_ELSEWHERE: &[&str] = &[
    keys::SESSION_TRASHED_WITH_PREFIX,
    keys::PERSON_TRASH_SESSION_PREFIX,
    keys::SESSION_TRASH_KEPT_PREFIX,
    // The rows of the worker's epochs replace it.
    keys::SESSION_CLEARED_WORKER_PREFIX,
    "transcript_ledger:restore:",
];

/// Settings that the queue takes along only when nothing is open, and that keep a value
/// afterwards. None of them is one of the details.
const KEPT_ELSEWHERE: &[&str] = &[
    // The receipts of a fork and of a context. They move with this part and in its
    // commits, but as rows of their own (`core::session_continuation::home`).
    keys::SESSION_FORK_PREFIX,
    keys::SESSION_CONTEXT_PREFIX,
    // They say where the transcript and the session are, and stay for the way back.
    "transcript_ledger:session:",
    MARK,
];

fn ledger(directory: &std::path::Path) -> HomeWriter {
    let evidence = RecoveryEvidence {
        deleted: &[],
        revoked: &[],
    };
    std::fs::create_dir_all(directory).unwrap();
    let mut home = HomeWriter::open(directory, 10, 1_000, Startup::Live, evidence).unwrap();
    home.install_core::<SessionTables>().unwrap();
    let step = |tx: &Tx<'_>| Ok(tx.execute_batch(rows::STEP)?);
    home.core::<SessionTables, _>(step).unwrap();
    home
}

async fn store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", dir.path().to_owned());
    let store = store.await.unwrap();
    store.migrate().await.unwrap();
    store.insert_session(&session(S)).await.unwrap();
    (dir, store)
}

async fn sql(store: &Store, text: &str) {
    let TestPool::Sqlite(pool) = store.test_pool() else {
        panic!("a SQLite Store");
    };
    let text = sqlx::AssertSqlSafe(text.to_owned());
    sqlx::raw_sql(text).execute(pool).await.unwrap();
}

fn sorted<'a>(names: impl IntoIterator<Item = &'a &'a str>) -> Vec<&'a str> {
    let mut names: Vec<_> = names.into_iter().copied().collect();
    names.sort_unstable();
    names
}

#[test]
fn every_column_that_does_not_move_with_the_queue_is_in_one_list() {
    let all = session_import::COLUMNS.iter();
    let stays: Vec<_> = all
        // An actor has the time of the creation too, and it never changes.
        .filter(|(name, column)| *column != Column::Moves || *name == "created_at_ms")
        .map(|(name, _)| *name)
        .collect();
    let lists = [
        FROZEN,
        COLUMNS,
        OBSERVED,
        session_binding::COLUMNS,
        ELSEWHERE,
    ];
    assert_eq!(sorted(&stays), sorted(lists.into_iter().flatten()));
}

#[test]
fn every_setting_that_does_not_move_with_the_queue_is_in_one_list() {
    let all = session_import::SETTINGS.iter();
    let mut stays: Vec<_> = all
        .filter(|(_, setting)| matches!(setting, Setting::Stays))
        .map(|(name, _)| *name)
        .collect();
    let binding: Vec<_> = session_binding::SETTINGS
        .iter()
        .copied()
        // Nothing may be open under it, so the main Store has none when the part moves.
        .filter(|name| *name != keys::SESSION_PROVIDER_RELOAD_ROLLBACK_PREFIX)
        .collect();
    assert!(binding.len() < session_binding::SETTINGS.len());
    // The queue has the prompts of this one, so that only its receipts are left here.
    let receipts = keys::SESSION_IN_FLIGHT_PROMPTS_PREFIX;
    assert!(SETTINGS.contains(&receipts));
    stays.push(receipts);
    let lists = [SETTINGS, &binding, SETTINGS_ELSEWHERE];
    assert_eq!(sorted(&stays), sorted(lists.into_iter().flatten()));
    assert!(!stays.contains(&MARK));

    // One value for each way in which something is over. Nothing else passes with one.
    let over = [
        json!({"state": "forked"}),
        json!({"delivery": {"state": "accepted"}, "revision": 1}),
        json!({"state": "moving"}),
        json!("moved"),
        json!({"prompts": [], "seen_receipts": ["worker:epoch-1:42"]}),
        json!(["x"]),
        json!(true),
        json!(1),
    ];
    let all = session_import::SETTINGS.iter();
    let kept: Vec<_> = all
        .filter(|(_, setting)| match setting {
            Setting::Settled(check) => over.iter().any(|value| check(value).is_none()),
            _ => false,
        })
        .map(|(name, _)| *name)
        .collect();
    assert_eq!(
        sorted(&kept),
        sorted(KEPT_ELSEWHERE.iter().chain(&[receipts]))
    );
}

#[tokio::test]
async fn the_tables_have_exactly_the_listed_columns() {
    let (_dir, store) = store().await;
    let schema = schema(&store).await;
    for table in TABLES {
        let there: Vec<_> = schema
            .iter()
            .filter(|(name, _)| name == table.name)
            .map(|(_, column)| column.as_str())
            .collect();
        let listed = [&["session_id"], table.key, table.columns].concat();
        assert_eq!(there, sorted(&listed), "{}", table.name);
    }
    let agents: BTreeSet<_> = AGENTS.columns.iter().collect();
    assert!(COPIED.iter().all(|name| agents.contains(name)));
}

/// The rows as today's code writes them, and one of another session that must not
/// be taken for this one.
#[tokio::test]
async fn the_details_are_the_stored_values_of_this_session_only() {
    let (_dir, store) = store().await;
    store.insert_session(&session("other")).await.unwrap();
    assert!(store.session_details("nobody").await.unwrap().is_none());
    for id in [S, "other"] {
        sql(
            &store,
            &format!(
                "UPDATE sessions SET workspace_name='w {id}', last_usage='{{\"used\": 1.0}}',
                    config_options=NULL WHERE id='{id}';
                 INSERT INTO session_agent_segments VALUES('{id}',12,1);
                 INSERT INTO session_active_spec VALUES('{id}','spec {id}',7);
                 INSERT INTO session_turn_completions VALUES('{id}',1,'b',9,3),('{id}',1,'a',10,4),
                    ('{id}',0,'z',2,1);
                 INSERT INTO settings(key,value) VALUES('session_tools:{id}','{{\"of\":\"{id}\"}}');"
            ),
        )
        .await;
    }
    let before = store.stored_session(S).await.unwrap();
    let details = store.session_details(S).await.unwrap().unwrap();
    assert_eq!(store.stored_session(S).await.unwrap(), before);

    assert_eq!(details.frozen["id"], S);
    assert_eq!(details.columns["workspace_name"], format!("w {S}"));
    // As stored, not as somebody would write it again.
    assert_eq!(details.observed["last_usage"], "{\"used\": 1.0}");
    assert_eq!(details.observed["config_options"], Value::Null);
    let settings = BTreeMap::from([(keys::SESSION_TOOLS_PREFIX, json!({ "of": S }))]);
    assert_eq!(details.settings, settings);

    let rows = |table| json!(details.rows_of(table));
    assert_eq!(
        rows(SEGMENTS),
        json!([{"start_seq": 0, "agent_no": 1}, {"start_seq": 12, "agent_no": 1}])
    );
    assert_eq!(
        rows(ACTIVE_SPEC),
        json!([{"active_spec_id": format!("spec {S}"), "updated_at_ms": 7}])
    );
    assert_eq!(
        rows(COMPLETIONS),
        json!([
            {"context_generation": 0, "message_id": "z", "before_seq": 2, "created_at_ms": 1},
            {"context_generation": 1, "message_id": "a", "before_seq": 10, "created_at_ms": 4},
            {"context_generation": 1, "message_id": "b", "before_seq": 9, "created_at_ms": 3},
        ])
    );
    assert_eq!(rows(POLICY), json!([]));
    let agents = details.rows_of(AGENTS);
    assert_eq!(agents.len(), 1);
    // What is listed as a copy is one: today's code keeps it equal to the row.
    let row = before.unwrap().columns;
    for name in COPIED {
        assert_eq!(agents[0][*name], row[*name], "{name}");
    }
}

/// The ledger gives back what the main Store had, large values too, and only the
/// active agent has lost what it copies.
#[tokio::test]
async fn the_ledger_has_the_same_details_until_it_forgets_them() {
    let (dir, store) = store().await;
    let large = "x".repeat(10_000);
    let more = format!(
        "UPDATE sessions SET config_options='[\"{large}\"]', provider_account_id='mine' WHERE id='{S}';
         UPDATE session_agents SET provider_account_id='mine' WHERE session_id='{S}';
         INSERT INTO session_agents(session_id,agent_no,state,provider,provider_account_id,
             provider_version,provider_generation_digest,config_preferences,agent_session_id,
             created_at_ms)
         SELECT session_id,n,'retired','p'||n,'a'||n,'v','digest','{{}}','native'||n,n FROM session_agents,
             (SELECT 2 AS n UNION SELECT 10) WHERE session_id='{S}';
         INSERT INTO session_agent_segments VALUES('{S}',9,2),('{S}',12,10);
         INSERT INTO session_active_spec VALUES('{S}','spec',7);
         INSERT INTO session_turn_completions VALUES('{S}',1,'b',9,3),('{S}',10,'a',10,4);
         INSERT INTO settings(key,value) VALUES('session_tools:{S}','{{\"a\":1.0}}');"
    );
    sql(&store, &more).await;
    let main = store.session_details(S).await.unwrap().unwrap();

    let mut home = ledger(&dir.path().join("home"));
    let cas = home.cas().clone();
    let put = |home: &mut HomeWriter, session: &'static str| {
        let staged = rows::Staged::new(&cas, &main).unwrap();
        home.core::<SessionTables, _>(|tx| rows::put(tx, session, staged))
    };
    put(&mut home, S).unwrap();
    put(&mut home, S).unwrap_err();
    // Its name begins like the other one.
    put(&mut home, "sess-1/x").unwrap();

    let read = |home: &mut HomeWriter, session| {
        let read = |tx: &Tx<'_>| rows::read(tx, &cas, session);
        home.core::<SessionTables, _>(read).unwrap()
    };
    let agents =
        |home: &mut HomeWriter| home.core::<SessionTables, _>(|tx| rows::agents(tx, &cas, S));
    let ours = read(&mut home, S).unwrap();
    let mut expected = main.clone();
    for name in COPIED {
        expected.rows[0][0].remove(*name).unwrap();
    }
    assert_eq!(expected.rows[0].len(), 3);
    assert_eq!(ours, expected);

    let found = agents(&mut home).unwrap();
    let of = |agent: &rows::Agent| {
        let account = agent.account.clone().unwrap();
        (
            agent.agent_no,
            agent.active,
            agent.provider.clone(),
            account,
        )
    };
    let provider = main.frozen["provider"].as_str().unwrap();
    assert_eq!(
        found.iter().map(of).collect::<Vec<_>>(),
        [
            (1, true, provider.to_owned(), "mine".to_owned()),
            (2, false, "p2".to_owned(), "a2".to_owned()),
            (10, false, "p10".to_owned(), "a10".to_owned()),
        ]
    );

    let held = |home: &mut HomeWriter| -> i64 {
        let query = "SELECT count(*) FROM core_objects WHERE domain='session'";
        let count = |tx: &Tx<'_>| Ok(tx.query_row(query, [], |row| row.get(0))?);
        home.core::<SessionTables, _>(count).unwrap()
    };
    assert_eq!(held(&mut home), 2);
    for _ in 0..2 {
        home.core::<SessionTables, _>(|tx| rows::forget(tx, S))
            .unwrap();
        assert!(read(&mut home, S).is_none());
        agents(&mut home).unwrap_err();
        assert_eq!(held(&mut home), 1);
        assert_eq!(read(&mut home, "sess-1/x"), Some(ours.clone()));
    }
}

/// Two reports of a worker in any order, and each of them twice.
#[tokio::test]
async fn reports_change_only_their_own_value() {
    let (dir, store) = store().await;
    let mut home = ledger(&dir.path().join("home"));
    let cas = home.cas().clone();
    let mut expected = store.session_details(S).await.unwrap().unwrap();
    let staged = rows::Staged::new(&cas, &expected).unwrap();
    let observe = |home: &mut HomeWriter, value: &Value| {
        let value = rows::Observed::new(&cas, "last_usage", value).unwrap();
        home.core::<SessionTables, _>(|tx| rows::observe(tx, S, value))
    };
    observe(&mut home, &json!("1")).unwrap_err();
    home.core::<SessionTables, _>(|tx| rows::put(tx, S, staged))
        .unwrap();
    assert!(rows::Observed::new(&cas, "workspace_name", &json!("w")).is_err());

    let held = |home: &mut HomeWriter| -> i64 {
        let count = |tx: &Tx<'_>| {
            let query = "SELECT count(*) FROM core_objects WHERE domain='session'";
            Ok(tx.query_row(query, [], |row| row.get(0))?)
        };
        home.core::<SessionTables, _>(count).unwrap()
    };
    let large = json!("y".repeat(10_000));
    let before = held(&mut home);
    for (value, objects) in [(&large, 1), (&large, 1), (&json!("{}"), 0)] {
        observe(&mut home, value).unwrap();
        assert_eq!(held(&mut home) - before, objects);
    }
    for (before_seq, at_ms) in [(9, 3), (9, 3), (7, 4)] {
        let end = rows::Completion {
            context_generation: 1,
            message_id: "a",
            before_seq,
            at_ms,
        };
        home.core::<SessionTables, _>(|tx| rows::complete(tx, S, end))
            .unwrap();
    }

    expected.observed.insert("last_usage", json!("{}"));
    for name in COPIED {
        expected.rows[0][0].remove(*name).unwrap();
    }
    let end =
        json!({"context_generation": 1, "message_id": "a", "before_seq": 9, "created_at_ms": 4});
    expected.rows[4].push(end.as_object().unwrap().clone());
    let read = home.core::<SessionTables, _>(|tx| rows::read(tx, &cas, S));
    assert_eq!(read.unwrap(), Some(expected));
}

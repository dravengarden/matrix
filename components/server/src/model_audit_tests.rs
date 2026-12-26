//! The daily model audit reads beside a serving Controller.

use std::collections::BTreeSet;
use std::path::Path;

use clap::Parser as _;
use matrix_cli::cli::model_audit::{
    self, CacheFactsArgs, CompletedCallsArgs, StoresArgs, cache_facts, completed_calls,
};
use matrix_cli::cli::{Cli, Command};
use serde_json::{Value, json};

use crate::store::Store;

const NOW_MS: i64 = 1_000_000_000;

fn files(root: &Path) -> BTreeSet<String> {
    let entries = std::fs::read_dir(root).unwrap();
    entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

#[tokio::test]
async fn cache_facts_are_a_number_unknown_or_refused() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("main.sqlite3");
    let home = root.path().join("home");
    let url = format!("sqlite://{}", database.display());
    let args = CacheFactsArgs {
        stores: StoresArgs {
            database_url: url.clone(),
            home: home.clone(),
        },
        since_ms: 5,
    };
    let refused = async || format!("{:#}", cache_facts(&args, NOW_MS).await.unwrap_err());

    // A wrong path is not a Home without moved sessions.
    assert!(refused().await.contains("no Home state directory"));
    std::fs::create_dir(&home).unwrap();
    assert!(refused().await.contains("read-only"));
    assert!(!database.exists());

    // The Controller keeps its Store open meanwhile.
    let serving = Store::connect(&url, root.path().join("artifacts"))
        .await
        .unwrap();
    serving.migrate().await.unwrap();
    let before = files(root.path());
    let answer = |missing: Value| {
        json!({
            "since_ms": 5,
            "until_ms": NOW_MS - 300_000,
            "moved_turns_without_facts": missing,
        })
    };
    let said = cache_facts(&args, NOW_MS).await.unwrap();
    assert_eq!(said, answer(json!(0)));
    assert_eq!(files(root.path()), before);
    assert!(files(&home).is_empty(), "no ledger is created");

    // The main Store knows of a moved session, and there is no ledger.
    let moved = crate::store::fixtures::session("s");
    serving.insert_session(&moved).await.unwrap();
    let mark = sqlx::query("INSERT INTO settings(key, value, updated_at_ms) VALUES (?, ?, 1)")
        .bind("transcript_ledger:session:s")
        .bind("\"moved\"");
    let main = sqlx::SqlitePool::connect(&url).await.unwrap();
    mark.execute(&main).await.unwrap();
    let said = cache_facts(&args, NOW_MS).await.unwrap();
    assert_eq!(said, answer(Value::Null));

    std::fs::write(home.join("home.sqlite3"), b"damaged".repeat(1000)).unwrap();
    assert!(refused().await.contains("the ledger cannot be read"));
}

#[tokio::test]
async fn completed_calls_come_in_pages() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let url = format!("sqlite://{}", root.path().join("main.sqlite3").display());
    let serving = Store::connect(&url, root.path().join("artifacts"))
        .await
        .unwrap();
    serving.migrate().await.unwrap();
    let parent = crate::store::fixtures::session("s");
    serving.insert_session(&parent).await.unwrap();
    let main = sqlx::SqlitePool::connect(&url).await.unwrap();
    // The third is too old, and the fourth is not over.
    for (id, created_at_ms, state) in [
        ("a", 10, "completed"),
        ("b", 11, "completed"),
        ("old", 1, "completed"),
        ("c", 12, "running"),
        ("d", 13, "completed"),
    ] {
        let document = json!({"provider": id, "created_at_ms": created_at_ms});
        sqlx::query(
            "INSERT INTO managed_agent_calls(call_id, parent_session_id, request_id, \
                 request_document, child_session_id, state, revision, document, document_sha256) \
             VALUES (?1, 's', ?1, '{}', ?1, ?2, 1, ?3, '')",
        )
        .bind(id)
        .bind(state)
        .bind(document.to_string())
        .execute(&main)
        .await
        .unwrap();
    }
    let page = async |after: Option<String>, limit| {
        let args = CompletedCallsArgs {
            stores: StoresArgs {
                database_url: url.clone(),
                home: home.clone(),
            },
            since_ms: 10,
            after,
            limit,
        };
        completed_calls(&args).await
    };
    for limit in [1, 2, 3, 100] {
        let mut seen = Vec::new();
        let mut after = None;
        loop {
            let said = page(after, limit).await.unwrap();
            let calls = said["calls"].as_array().unwrap();
            assert!(calls.len() <= usize::from(limit));
            seen.extend(calls.iter().map(|call| call["provider"].clone()));
            after = said["next"].as_str().map(str::to_owned);
            if after.is_none() {
                break;
            }
        }
        assert_eq!(seen, ["a", "b", "d"], "pages of {limit}");
    }
    assert!(page(Some("x".into()), 1).await.is_err());

    // One row that cannot be read is never left out silently.
    let garble = sqlx::query("UPDATE managed_agent_calls SET document = '{' WHERE call_id = 'b'");
    garble.execute(&main).await.unwrap();
    let error = format!("{:#}", page(None, 100).await.unwrap_err());
    assert!(error.contains("cannot be read"), "{error}");
}

#[test]
fn the_audit_names_both_stores_and_a_start() {
    let words = "matrix model-audit cache-facts --database-url sqlite:///m --home /h --since-ms 7";
    let cli = Cli::try_parse_from(words.split(' ')).unwrap();
    let Command::ModelAudit {
        command: model_audit::Command::CacheFacts(args),
    } = cli.command
    else {
        panic!("the audit")
    };
    assert_eq!(args.stores.database_url, "sqlite:///m");
    assert_eq!(args.stores.home, Path::new("/h"));
    assert_eq!(args.since_ms, 7);
    let short = words.rsplit_once(" --since-ms").unwrap().0;
    assert!(Cli::try_parse_from(short.split(' ')).is_err());
}

#[tokio::test]
async fn audit_calls_follow_the_work_generation_without_finishing_a_move() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let url = format!("sqlite://{}", root.path().join("main.sqlite3").display());
    let serving = Store::connect(&url, root.path().join("artifacts"))
        .await
        .unwrap();
    serving.migrate().await.unwrap();
    let main = sqlx::SqlitePool::connect(&url).await.unwrap();
    let ledger = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}?mode=rwc",
        home.join("home.sqlite3").display()
    ))
    .await
    .unwrap();
    let args = CompletedCallsArgs {
        stores: StoresArgs {
            database_url: url,
            home,
        },
        since_ms: 0,
        after: None,
        limit: 20,
    };
    let work = ["calls", "tasks", "workflows", "watches", "notices"];
    sqlx::raw_sql(
        "CREATE TABLE core_calls_moved(generation TEXT);
         CREATE TABLE core_tasks_moved(generation TEXT);
         CREATE TABLE core_workflows_moved(generation TEXT);
         CREATE TABLE core_watches_moved(generation TEXT);
         CREATE TABLE core_notices_moved(generation TEXT);",
    )
    .execute(&ledger)
    .await
    .unwrap();
    for name in work {
        sqlx::query(
            "INSERT INTO agent_api_operations
             (owner_user_id,parent_session_id,operation_id,request_hash,created_at_ms)
             VALUES ('matrix.moved','',?,'moving:g',0)",
        )
        .bind(name)
        .execute(&main)
        .await
        .unwrap();
    }
    // Stopped before the ledger commit.
    assert!(completed_calls(&args).await.is_err());
    sqlx::query(
        r#"CREATE TABLE core_calls_records AS SELECT 1 admission_order,'c' call,'p' parent,
        'r' request,'{}' request_document,'s' child,'completed' state,1 revision,
        '{"provider":"example","created_at_ms":1}' document,'' document_sha256,
        NULL owner_turn,0 dismissed,0 told,NULL owner,0 clear_generation,0 read"#,
    )
    .execute(&ledger)
    .await
    .unwrap();
    let moved = async || {
        sqlx::raw_sql(
            "INSERT INTO core_calls_moved VALUES ('g');
         INSERT INTO core_tasks_moved VALUES ('g');
         INSERT INTO core_workflows_moved VALUES ('g');
         INSERT INTO core_watches_moved VALUES ('g');
         INSERT INTO core_notices_moved VALUES ('g');",
        )
        .execute(&ledger)
        .await
        .unwrap();
    };
    moved().await;
    // Stopped after the ledger commit. Only a writer may finish it.
    assert!(completed_calls(&args).await.is_err());
    let change = async |mark: &str| {
        sqlx::query(
            "UPDATE agent_api_operations SET request_hash=? WHERE owner_user_id='matrix.moved'",
        )
        .bind(mark)
        .execute(&main)
        .await
        .unwrap()
        .rows_affected()
    };
    assert_eq!(change("moved:g").await, 5);
    assert_eq!(
        completed_calls(&args).await.unwrap()["calls"][0]["provider"],
        "example"
    );
    change("moved:older").await;
    assert!(completed_calls(&args).await.is_err());
    change("moving:g").await;
    assert!(completed_calls(&args).await.is_err());
    sqlx::raw_sql(
        "DELETE FROM core_calls_moved;
         DELETE FROM core_tasks_moved;
         DELETE FROM core_workflows_moved;
         DELETE FROM core_watches_moved;
         DELETE FROM core_notices_moved;",
    )
    .execute(&ledger)
    .await
    .unwrap();
    assert!(completed_calls(&args).await.is_err());
    sqlx::query("DELETE FROM agent_api_operations WHERE owner_user_id='matrix.moved'")
        .execute(&main)
        .await
        .unwrap();
    assert_eq!(completed_calls(&args).await.unwrap()["calls"], json!([]));
    moved().await;
    assert!(completed_calls(&args).await.is_err(), "older Main");
}

#[tokio::test]
async fn audit_events_follow_moves_and_returns_at_each_commit() -> anyhow::Result<()> {
    use crate::store::fixtures::{SqliteWriteLatch, TranscriptHome, session};
    use matrix_server_runtime::transcript::import::{Pace, Returning};
    use model_audit::moved_events;

    for cut in [
        "transcript::marked",
        "transcript::sealed",
        "transcript::returning",
        "transcript::returned",
    ] {
        let root = tempfile::tempdir()?;
        let url = format!("sqlite://{}", root.path().join("main.sqlite3").display());
        let store = Store::connect(&url, root.path().join("artifacts")).await?;
        store.migrate().await?;
        let home = TranscriptHome::new(&store).await;
        let args = StoresArgs {
            database_url: url.clone(),
            home: home.path(),
        };
        store.insert_session(&session("s")).await?;
        let db = sqlx::SqlitePool::connect(&url).await?;
        let block = json!({"type":"text","text":"private prompt"});
        let update = crate::prompt_origin::steering_echo(&block, "test");
        let prompt = json!({"kind":"update","update":update});
        let end = json!({"kind":"turn_end","stop_reason":"end_turn"});
        for (seq, value) in [prompt, end].into_iter().enumerate() {
            sqlx::query("INSERT INTO events(session_id,seq,ts_ms,payload) VALUES('s',?,10,?)")
                .bind(i64::try_from(seq)?)
                .bind(value.to_string())
                .execute(&db)
                .await?;
        }
        sqlx::query("UPDATE sessions SET next_seq=2 WHERE id='s'")
            .execute(&db)
            .await?;
        let empty = json!({"schema":1, "sessions":[]});
        assert_eq!(moved_events(&args).await?, empty);
        let older = root.path().join("old.sqlite3");
        sqlx::query("VACUUM INTO ?")
            .bind(older.to_str().unwrap())
            .execute(&db)
            .await?;
        let latch = SqliteWriteLatch::new(cut);
        let change = async {
            home.take(&store, "s", &[]).await;
            let mut back = Returning::begin(&Pace::default(), &store, &home.ledger, "s")
                .await
                .unwrap()
                .unwrap();
            assert!(back.catch_up(None).await.unwrap());
            back.settle().await.unwrap();
        };
        tokio::select! {
            () = latch.scope(change) => panic!("missed {cut}"),
            () = latch.reached() => {}
        }
        let shown = moved_events(&args).await?;
        assert_eq!(
            shown["sessions"][0]["rows"].as_array().unwrap().len(),
            2,
            "{cut}"
        );
        assert!(!shown.to_string().contains("private prompt"));
        let meta = &shown["sessions"][0]["rows"][0][2]["update"]["_meta"];
        assert_eq!(
            meta[crate::store::transcripts::Row::LEGACY_DELIVERY_FIELD],
            "current_turn"
        );
        store.settle_transcript_marks().await?;
        let settled = moved_events(&args).await?;
        if matches!(cut, "transcript::sealed" | "transcript::returning") {
            assert_eq!(settled, shown);
            let old = StoresArgs {
                database_url: format!("sqlite://{}", older.display()),
                home: home.path(),
            };
            assert_eq!(moved_events(&old).await?, shown);
            let missing = StoresArgs {
                database_url: url,
                home: root.path().to_owned(),
            };
            assert!(moved_events(&missing).await.is_err());
        } else {
            assert_eq!(settled, empty);
        }
        assert!(
            store
                .audit_usage(&home.path(), "fixture", 0)
                .await?
                .is_empty()
        );
    }
    Ok(())
}

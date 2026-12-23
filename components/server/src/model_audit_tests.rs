//! The daily model audit reads beside a serving Controller.

use std::collections::BTreeSet;
use std::path::Path;

use clap::Parser as _;
use matrix_cli::cli::model_audit::{self, CacheFactsArgs, cache_facts};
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
        database_url: url.clone(),
        home: home.clone(),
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
    assert_eq!(args.database_url, "sqlite:///m");
    assert_eq!(args.home, Path::new("/h"));
    assert_eq!(args.since_ms, 7);
    let short = words.rsplit_once(" --since-ms").unwrap().0;
    assert!(Cli::try_parse_from(short.split(' ')).is_err());
}

use super::*;
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup},
    store::preferences::{
        PreferenceChange,
        rows::{self, Domain, PreferenceTables},
        rules::Authority,
        screen_records as screen,
    },
};
use serde_json::json;
use std::{path::Path, process::Command};
use tempfile::tempdir;

const OLD: &str = r#"{"scope":"about","revision":3,"values":{"machine_order":["old"]}}"#;

fn open(path: &Path) -> Result<HomeWriter> {
    HomeWriter::open(
        path,
        10,
        2,
        Startup::Live,
        RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        },
    )
}

fn seed(path: &Path) -> Result<HomeWriter> {
    let mut home = open(path)?;
    home.install_core::<PreferenceTables>()?;
    home.install_core::<Tables>()?;
    home.core(|tx| {
        Domain {
            documents: vec![("one".into(), "about".into(), OLD.into())],
            operations: vec![(
                "one".into(),
                "known".into(),
                "hash".into(),
                "receipt".into(),
            )],
        }
        .import(tx, 1)
    })?;
    Ok(home)
}

fn update(home: &mut HomeWriter, generation: &str) -> Result<String> {
    let change = PreferenceChange {
        scope: "about".into(),
        expected_revision: 3,
        changes: json!({"machine_order":["new"]}),
    };
    let proposal = json!({"scope":"about","revision":4,"values":change.changes});
    home.core(|tx| {
        screen::commit(
            tx,
            "one",
            generation,
            &change,
            Authority::default(),
            &proposal,
        )
    })
}

#[test]
fn screen_move_fences_scope_and_returns_the_latest_document() -> Result<()> {
    let root = tempdir()?;
    let mut home = seed(root.path())?;
    let first = home.core(|tx| screen::forward(tx, "one", None))?;
    let empty = home.core(|tx| screen::forward(tx, "two", None))?;
    assert_eq!(screen::read(&home.db, "one", &first)?.as_deref(), Some(OLD));
    assert!(screen::read(&home.db, "two", &first).is_err());
    assert!(screen::read(&home.db, "two", &empty)?.is_none());
    for sql in [
        "INSERT INTO core_preferences_documents VALUES('two','about','bad')",
        "UPDATE core_preferences_documents SET scope='trash' WHERE owner='one'",
        "DELETE FROM core_preferences_documents WHERE owner='one'",
    ] {
        assert!(home.db.execute(sql, []).is_err());
    }
    home.core(|tx| rows::store_document(tx, "two", "trash", "other"))?;
    assert!(
        home.db
            .execute(
                "UPDATE core_preferences_documents SET scope='about' WHERE owner='two'",
                []
            )
            .is_err()
    );
    let change = PreferenceChange {
        scope: "about".into(),
        expected_revision: 3,
        changes: json!({"machine_order":["a"]}),
    };
    assert!(
        home.core(|tx| screen::commit(
            tx,
            "one",
            &first,
            &change,
            Authority::default(),
            &json!({"scope":"trash"})
        ))
        .is_err()
    );
    let second = update(&mut home, &first)?;
    assert!(update(&mut home, &first).is_err());
    assert!(update(&mut home, &second).is_err());
    let latest = screen::read(&home.db, "one", &second)?;
    let returned = home.core(|tx| screen::back(tx, "one", &second))?;
    screen::returned(&home.db, "one", &returned)?;
    assert!(screen::read(&home.db, "one", &second).is_err());
    let facts = rows::facts(&home.db, "one", "about", Some("known"))?;
    assert!(facts.known_operation);
    assert_eq!(facts.document, latest);
    assert!(home.core(|tx| screen::forward(tx, "one", None)).is_err());
    let next = home.core(|tx| screen::forward(tx, "one", Some(&returned)))?;
    assert_eq!(screen::read(&home.db, "one", &next)?, latest);
    let gone = home.core(|tx| screen::back(tx, "two", &empty))?;
    screen::returned(&home.db, "two", &gone)?;
    assert!(
        rows::facts(&home.db, "two", "about", None)?
            .document
            .is_none()
    );
    Ok(())
}

#[test]
fn old_copy_and_unmarked_empty_ledger_cannot_claim_a_generation() -> Result<()> {
    let root = tempdir()?;
    let old = tempdir()?;
    let mut home = seed(root.path())?;
    let first = home.core(|tx| screen::forward(tx, "one", None))?;
    let empty = home.core(|tx| screen::forward(tx, "two", None))?;
    home.checkpoints()
        .backup()?
        .vacuum_into(&old.path().join("home.sqlite3"))?;
    let second = update(&mut home, &first)?;
    let returned = home.core(|tx| screen::back(tx, "one", &second))?;
    assert!(open(old.path()).is_err());
    let mut stale = HomeWriter::open(
        old.path(),
        10,
        2,
        Startup::Restore {
            epoch_floor: home.epoch()?,
        },
        RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        },
    )?;
    assert!(screen::read(&stale.db, "one", &first)?.is_some());
    assert!(screen::read(&stale.db, "one", &second).is_err());
    assert!(screen::returned(&stale.db, "one", &returned).is_err());
    assert!(
        stale
            .core(|tx| screen::restore(tx, "one", &second))
            .is_err()
    );
    stale
        .db
        .execute("DELETE FROM core_records_heads WHERE owner='two'", [])?;
    assert!(screen::read(&stale.db, "two", &empty).is_err());
    assert!(stale.core(|tx| screen::forward(tx, "two", None)).is_err());
    Ok(())
}

#[test]
fn recover_missing_and_damaged_rows_after_restart_but_never_guess_history() -> Result<()> {
    let root = tempdir()?;
    let mut home = seed(root.path())?;
    let first = home.core(|tx| screen::forward(tx, "one", None))?;
    let generation = update(&mut home, &first)?;
    let latest = screen::read(&home.db, "one", &generation)?;
    for damage in [
        "UPDATE core_records_rows SET body='{}'",
        "DELETE FROM core_records_rows",
    ] {
        home.db.execute(damage, [])?;
        drop(home);
        home = open(root.path())?;
        assert!(screen::read(&home.db, "one", &generation).is_err());
        assert!(
            home.core(|tx| screen::back(tx, "one", &generation))
                .is_err()
        );
        home.core(|tx| screen::restore(tx, "one", &generation))?;
        assert_eq!(screen::read(&home.db, "one", &generation)?, latest);
    }
    home.db.execute(
        "UPDATE core_records_history SET snapshot='[]' WHERE generation=?",
        [&generation],
    )?;
    assert!(
        home.core(|tx| screen::restore(tx, "one", &generation))
            .is_err()
    );
    Ok(())
}

#[test]
fn indexed_revisions_shape_versions_and_limits() -> Result<()> {
    let root = tempdir()?;
    let mut home = seed(root.path())?;
    let collection = Collection {
        component: "test",
        owner: "one",
        shape: "v2",
        validate: |shape, _, _| {
            ensure!(matches!(shape, "v1" | "v2"), "unsupported shape");
            Ok(())
        },
    };
    let row = |key: &str, revision: i64| Row {
        key: key.into(),
        revision,
        shape: "v1".into(),
        body: "1".into(),
    };
    let mut future = row("k", 1);
    future.shape = "v3".into();
    assert!(
        home.core(|tx| collection.import(tx, None, &[future]))
            .is_err()
    );
    let too_many: Vec<_> = (0..=MAX_ROWS).map(|i| row(&i.to_string(), 1)).collect();
    assert!(
        home.core(|tx| collection.import(tx, None, &too_many))
            .is_err()
    );
    let generation =
        home.core(|tx| collection.import(tx, None, &[row("z", 2), row("b", 1), row("a", 1)]))?;
    assert_eq!(
        collection.read(&home.db, &generation)?,
        [row("a", 1), row("b", 1), row("z", 2)]
    );
    for bad in [
        "[0.1]",
        "9007199254740992",
        "1e3",
        "-0",
        "{",
        &format!("\"{}\"", "x".repeat(MAX_BYTES - 2)),
    ] {
        assert!(
            home.core(|tx| collection.put(tx, &generation, "a", 1, bad))
                .is_err()
        );
    }
    let next = home.core(|tx| collection.put(tx, &generation, "a", 1, "2"))?;
    let rows = collection.read(&home.db, &next)?;
    assert_eq!(rows[1].shape, "v2");
    assert_eq!(rows[1].revision, 2);
    Ok(())
}

#[test]
fn records_crash_child() -> Result<()> {
    let Some(root) = std::env::var_os("RECORDS_TEST_PATH") else {
        return Ok(());
    };
    let mut home = open(Path::new(&root))?;
    let step = std::env::var("RECORDS_TEST_STEP")?;
    let generation = std::env::var("RECORDS_TEST_GENERATION")?;
    let target = step.clone();
    home.db.update_hook(Some(
        move |_: rusqlite::hooks::Action, _: &str, table: &str, _: i64| {
            if table == target {
                std::process::exit(73);
            }
        },
    ))?;
    let after = home.core(|tx| {
        let result = if generation.is_empty() {
            screen::forward(tx, "one", None)?
        } else {
            screen::back(tx, "one", &generation)?
        };
        if step == "before-commit" {
            std::process::exit(73);
        }
        Ok(result)
    })?;
    if step == "after-commit" {
        std::fs::write(Path::new(&root).join("receipt"), after)?;
        std::process::exit(73);
    }
    anyhow::bail!("crash point missed")
}

#[test]
fn interrupted_move_and_return_are_atomic_at_each_write() -> Result<()> {
    for reverse in [false, true] {
        for step in [
            "core_records_rows",
            "core_records_history",
            "core_records_heads",
            "core_preferences_documents",
            "before-commit",
            "after-commit",
        ] {
            if !reverse && step == "core_preferences_documents" {
                continue;
            }
            let root = tempdir()?;
            let mut home = seed(root.path())?;
            let generation = if reverse {
                let first = home.core(|tx| screen::forward(tx, "one", None))?;
                update(&mut home, &first)?
            } else {
                String::new()
            };
            drop(home);
            let status = Command::new(std::env::current_exe()?)
                .args([
                    "--exact",
                    "actor_ledger::records::tests::records_crash_child",
                ])
                .env("RECORDS_TEST_PATH", root.path())
                .env("RECORDS_TEST_GENERATION", &generation)
                .env("RECORDS_TEST_STEP", step)
                .status()?;
            assert_eq!(status.code(), Some(73), "{reverse} {step}");
            let mut home = open(root.path())?;
            let source = rows::facts(&home.db, "one", "about", None)?
                .document
                .unwrap();
            if step == "after-commit" {
                let receipt = std::fs::read_to_string(root.path().join("receipt"))?;
                if reverse {
                    screen::returned(&home.db, "one", &receipt)?;
                    assert!(source.contains("new"));
                } else {
                    assert_eq!(
                        screen::read(&home.db, "one", &receipt)?.as_deref(),
                        Some(OLD)
                    );
                }
            } else {
                assert_eq!(source, OLD);
                if reverse {
                    assert!(
                        screen::read(&home.db, "one", &generation)?
                            .unwrap()
                            .contains("new")
                    );
                } else {
                    home.core(|tx| screen::forward(tx, "one", None))?;
                }
            }
        }
    }
    Ok(())
}

// The first successful turn in the unsigned Pack replay, through the host.
#[test]
fn first_screen_proposal_and_shape_pin() -> Result<()> {
    let root = tempdir()?;
    let mut home = seed(root.path())?;
    let empty = home.core(|tx| screen::forward(tx, "two", None))?;
    let command = PreferenceChange {
        scope: "about".into(),
        expected_revision: 0,
        changes: json!({"usage_order":["a"]}),
    };
    let proposal = json!({"scope":"about","revision":1,"values":{"usage_order":["a"],"usage_top_bar_hidden":[],"usage_windows":[],"machine_order":[]}});
    let generation = home
        .core(|tx| screen::commit(tx, "two", &empty, &command, Authority::default(), &proposal))?;
    let body = screen::read(&home.db, "two", &generation)?.unwrap();
    assert_eq!(serde_json::from_str::<Value>(&body)?, proposal);
    let shape: String = home.db.query_row(
        "SELECT shape FROM core_records_rows WHERE owner='two'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(
        shape,
        "1e89bd1856cfb640e45f823d90146227162d6a50da80be4b55416632de824a7b"
    );
    assert_eq!(
        rows::facts(&home.db, "one", "about", None)?
            .document
            .as_deref(),
        Some(OLD)
    );
    Ok(())
}

use super::*;
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup},
    store::preferences::{
        PreferenceChange, faults,
        rows::{self, Domain, PreferenceTables},
        rules::Authority,
        screen_records as screen,
    },
};
use serde_json::json;
use std::{os::unix::process::ExitStatusExt as _, path::Path, process::Command};
use tempfile::tempdir;

const OLD: &str = r#"{"scope":"about","revision":3,"values":{"machine_order":["old"]}}"#;

fn open(path: &Path) -> Result<HomeWriter> {
    let origins = crate::file_origin::Origins::default();
    origins.locate(path.to_owned());
    HomeWriter::open_observed(
        path,
        10,
        2,
        Startup::Live,
        RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        },
        Some(&origins),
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
    change_order(home, generation, "update", 3, "new")
}

fn change_order(
    home: &mut HomeWriter,
    generation: &str,
    operation: &str,
    revision: i64,
    order: &str,
) -> Result<String> {
    let result = change_receipt(home, generation, operation, revision, order)?;
    assert_eq!(result.revision, Some(revision + 1));
    Ok(result.generation)
}

fn change_receipt(
    home: &mut HomeWriter,
    generation: &str,
    operation: &str,
    revision: i64,
    order: &str,
) -> Result<Receipt> {
    let change = PreferenceChange {
        scope: "about".into(),
        expected_revision: revision,
        changes: json!({"machine_order":[order]}),
    };
    let proposal = json!({"scope":"about","revision":revision+1,"values":change.changes});
    home.core(|tx| {
        screen::commit(
            tx,
            "one",
            operation,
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
    let first = home.core(|tx| screen::forward(tx, "one", "forward", None))?;
    let empty = home.core(|tx| screen::forward(tx, "two", "forward", None))?;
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
            "invalid",
            &first,
            &change,
            Authority::default(),
            &json!({"scope":"trash"})
        ))
        .is_err()
    );
    let second = update(&mut home, &first)?;
    assert_eq!(update(&mut home, &first)?, second);
    assert_eq!(update(&mut home, &second)?, second);
    let latest = screen::read(&home.db, "one", &second)?;
    let returned = home.core(|tx| screen::back(tx, "one", "back", &second))?;
    screen::returned(&home.db, "one", &returned)?;
    assert!(screen::read(&home.db, "one", &second).is_err());
    let facts = rows::facts(&home.db, "one", "about", Some("known"))?;
    assert!(facts.known_operation);
    assert_eq!(facts.document, latest);
    assert!(
        home.core(|tx| screen::forward(tx, "one", "another", None))
            .is_err()
    );
    let next = home.core(|tx| screen::forward(tx, "one", "again", Some(&returned)))?;
    assert_eq!(screen::read(&home.db, "one", &next)?, latest);
    let gone = home.core(|tx| screen::back(tx, "two", "back", &empty))?;
    screen::returned(&home.db, "two", &gone)?;
    assert!(
        rows::facts(&home.db, "two", "about", None)?
            .document
            .is_none()
    );
    Ok(())
}

fn restored(path: &Path, epoch_floor: i64) -> Result<HomeWriter> {
    let origins = crate::file_origin::Origins::default();
    origins.locate(path.to_owned());
    HomeWriter::open_observed(
        path,
        10,
        2,
        Startup::Restore { epoch_floor },
        RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        },
        Some(&origins),
    )
}

fn other_document() -> Collection<'static> {
    Collection {
        component: "screen-preferences",
        owner: "one",
        document: "another",
        shape: "v1",
        validate: |_, _, _| Ok(()),
    }
}

/// A restore matters even if the caller last saw exactly the restored head.
#[test]
fn restore_to_last_seen_generation_after_a_killed_commit_requires_review() -> Result<()> {
    let root = tempdir()?;
    let copy = tempdir()?;
    let mut home = seed(root.path())?;
    let first = home.core(|tx| screen::forward(tx, "one", "forward", None))?;
    let path = copy.path().join("home.sqlite3");
    home.checkpoints().backup()?.vacuum_into(&path)?;
    drop(home);
    kill(root.path(), "commit", Some(&first), "after-commit")?;
    let home = open(root.path())?;
    let second = screen::inspect(&home.db, "one")?;
    assert_ne!(second.generation, first);
    assert!(!second.in_doubt);

    // Before any startup has recorded the restore the copy is already held.
    let db = Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let unopened = screen::inspect(&db, "one")?;
    assert_eq!(unopened.generation, first);
    assert!(unopened.in_doubt);
    drop(db);
    let mut copy_home = restored(copy.path(), home.epoch()?)?;
    let shown = screen::inspect(&copy_home.db, "one")?;
    assert_eq!(shown.generation, first);
    assert!(shown.in_doubt);
    assert!(update(&mut copy_home, &first).is_err());
    assert!(
        copy_home
            .core(|tx| screen::accept(tx, "one", &unopened))
            .is_err()
    );
    copy_home.core(|tx| screen::accept(tx, "one", &shown))?;
    drop(copy_home);
    let mut resumed = open(copy.path())?;
    assert!(!screen::inspect(&resumed.db, "one")?.in_doubt);
    let next = update(&mut resumed, &first)?;
    assert_eq!(screen::inspect(&resumed.db, "one")?.generation, next);
    Ok(())
}

/// Main no longer supplies a witness. A caller still at G1 may recover its
/// G2 receipt, but that cannot authorize writes to a copy missing G3.
#[test]
fn replay_one_generation_ahead_does_not_accept_a_restored_copy() -> Result<()> {
    let root = tempdir()?;
    let copy = tempdir()?;
    let mut home = seed(root.path())?;
    let first = home.core(|tx| screen::forward(tx, "one", "forward", None))?;
    let second = update(&mut home, &first)?;
    home.checkpoints()
        .backup()?
        .vacuum_into(&copy.path().join("home.sqlite3"))?;
    let third = change_order(&mut home, &second, "later", 4, "later")?;
    assert_eq!(screen::inspect(&home.db, "one")?.generation, third);

    let mut stale = restored(copy.path(), home.epoch()?)?;
    let shown = screen::inspect(&stale.db, "one")?;
    assert_eq!(shown.generation, second);
    assert!(shown.in_doubt);
    let before = stale.db.total_changes();
    assert_eq!(update(&mut stale, &first)?, second);
    assert_eq!(stale.db.total_changes(), before);
    assert_eq!(screen::inspect(&stale.db, "one")?, shown);
    assert!(change_order(&mut stale, &second, "later", 4, "later").is_err());
    stale.core(|tx| screen::accept(tx, "one", &shown))?;
    let next = change_order(&mut stale, &second, "later", 4, "later")?;
    assert!(stale.core(|tx| screen::accept(tx, "one", &shown)).is_err());
    let current = screen::inspect(&stale.db, "one")?;
    assert_eq!(current.generation, next);
    assert!(!current.in_doubt);
    Ok(())
}

#[test]
fn restore_before_first_import_requires_a_review_of_absence() -> Result<()> {
    let root = tempdir()?;
    let copy = tempdir()?;
    let home = seed(root.path())?;
    home.checkpoints()
        .backup()?
        .vacuum_into(&copy.path().join("home.sqlite3"))?;
    let mut stale = restored(copy.path(), home.epoch()?)?;
    let before = stale.db.total_changes();
    let shown = screen::inspect(&stale.db, "one")?;
    assert!(shown.missing && shown.in_doubt && !shown.active);
    assert_eq!(stale.db.total_changes(), before);
    assert!(
        stale
            .core(|tx| screen::forward(tx, "one", "import", None))
            .is_err()
    );
    assert!(stale.core(|tx| screen::accept(tx, "two", &shown)).is_err());
    stale.core(|tx| screen::accept(tx, "one", &shown))?;
    drop(stale);
    let mut resumed = open(copy.path())?;
    let accepted = screen::inspect(&resumed.db, "one")?;
    assert_eq!(accepted.generation, shown.generation);
    assert!(!accepted.missing && !accepted.in_doubt && !accepted.active);
    assert!(screen::inspect(&resumed.db, "two")?.in_doubt);
    let first =
        resumed.core(|tx| screen::forward(tx, "one", "import", Some(&accepted.generation)))?;
    assert_eq!(
        screen::read(&resumed.db, "one", &first)?.as_deref(),
        Some(OLD)
    );
    let next = update(&mut resumed, &first)?;
    assert_eq!(screen::inspect(&resumed.db, "one")?.generation, next);
    assert!(
        resumed
            .core(|tx| screen::accept(tx, "one", &shown))
            .is_err()
    );
    resumed
        .db
        .execute("DELETE FROM core_records_heads WHERE owner='one'", [])?;
    assert!(screen::inspect(&resumed.db, "one").is_err());
    assert!(
        resumed
            .core(|tx| screen::accept(tx, "one", &shown))
            .is_err()
    );
    Ok(())
}

#[test]
fn older_home_is_readable_but_only_the_reviewed_document_can_change() -> Result<()> {
    let root = tempdir()?;
    let old = tempdir()?;
    let again = tempdir()?;
    let mut home = seed(root.path())?;
    let first = home.core(|tx| screen::forward(tx, "one", "forward", None))?;
    let empty = home.core(|tx| screen::forward(tx, "two", "forward", None))?;
    let other = other_document();
    let another = home.core(|tx| other.import(tx, None, &[]))?;
    home.checkpoints()
        .backup()?
        .vacuum_into(&old.path().join("home.sqlite3"))?;
    let second = update(&mut home, &first)?;
    let newer = screen::inspect(&home.db, "one")?;
    assert_eq!(newer.generation, second);
    home.core(|tx| screen::back(tx, "one", "back", &second))?;
    assert!(open(old.path()).is_err());
    let unopened = Connection::open_with_flags(
        old.path().join("home.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    assert!(screen::inspect(&unopened, "one")?.in_doubt);
    drop(unopened);
    let mut stale = restored(old.path(), home.epoch()?)?;
    let changes = stale.db.total_changes();
    let shown = screen::inspect(&stale.db, "one")?;
    assert!(shown.active && shown.in_doubt);
    assert_eq!(shown.generation, first);
    assert_eq!(
        screen::read(&stale.db, "one", &first)?.as_deref(),
        Some(OLD)
    );
    assert!(screen::read(&stale.db, "one", &second).is_err());
    assert_eq!(stale.db.total_changes(), changes);
    assert!(update(&mut stale, &first).is_err());
    assert!(stale.core(|tx| screen::restore(tx, "one", &first)).is_err());
    assert!(
        stale
            .core(|tx| screen::back(tx, "one", "back", &first))
            .is_err()
    );
    assert!(stale.core(|tx| screen::accept(tx, "one", &newer)).is_err());
    assert!(stale.core(|tx| screen::accept(tx, "two", &shown)).is_err());
    assert!(stale.core(|tx| other.accept(tx, &shown)).is_err());
    stale
        .checkpoints()
        .backup()?
        .vacuum_into(&again.path().join("home.sqlite3"))?;
    let mut repeated = restored(again.path(), stale.epoch()?)?;
    assert!(
        repeated
            .core(|tx| screen::accept(tx, "one", &shown))
            .is_err()
    );
    let mut wrong = screen::inspect(&stale.db, "one")?;
    wrong.generation = second;
    assert!(stale.core(|tx| screen::accept(tx, "one", &wrong)).is_err());
    stale.core(|tx| screen::accept(tx, "one", &shown))?;
    assert!(!screen::inspect(&stale.db, "one")?.in_doubt);
    let next = update(&mut stale, &first)?;
    assert!(stale.core(|tx| screen::accept(tx, "one", &shown)).is_err());
    let returned = stale.core(|tx| screen::back(tx, "one", "back", &next))?;
    screen::returned(&stale.db, "one", &returned)?;
    assert!(
        rows::facts(&stale.db, "one", "about", None)?
            .document
            .unwrap()
            .contains("new")
    );
    assert!(screen::inspect(&stale.db, "two")?.in_doubt);
    assert!(screen::read(&stale.db, "two", &empty)?.is_none());
    assert!(
        stale
            .core(|tx| screen::back(tx, "two", "back", &empty))
            .is_err()
    );
    assert!(other.inspect(&stale.db)?.in_doubt);
    assert!(other.read(&stale.db, &another)?.is_empty());
    assert!(
        stale
            .core(|tx| other.put(tx, &another, "a", 0, "1"))
            .is_err()
    );
    stale
        .db
        .execute("DELETE FROM core_records_heads WHERE owner='two'", [])?;
    assert!(screen::read(&stale.db, "two", &empty).is_err());
    assert!(
        stale
            .core(|tx| screen::forward(tx, "two", "new", None))
            .is_err()
    );
    Ok(())
}

#[test]
fn recover_missing_and_damaged_rows_after_restart_but_never_guess_history() -> Result<()> {
    let root = tempdir()?;
    let mut home = seed(root.path())?;
    let first = home.core(|tx| screen::forward(tx, "one", "forward", None))?;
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
            home.core(|tx| screen::back(tx, "one", "back", &generation))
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
        document: "items",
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
    let generation = std::env::var("RECORDS_TEST_GENERATION")?;
    home.db.update_hook(Some(
        move |_: rusqlite::hooks::Action, _: &str, table: &str, _: i64| {
            faults::hit(table).unwrap();
        },
    ))?;
    match std::env::var("RECORDS_TEST_ACTION")?.as_str() {
        "commit" => {
            update(&mut home, &generation)?;
        }
        action => {
            home.core(|tx| {
                match action {
                    "forward" => screen::forward(tx, "one", "forward", None)?,
                    "back" => screen::back(tx, "one", "back", &generation)?,
                    _ => anyhow::bail!("unexpected action"),
                };
                faults::hit("before-commit")
            })?;
        }
    }
    // No receipt or other record of the generation leaves the process.
    faults::hit("after-commit")?;
    anyhow::bail!("crash point missed")
}

fn kill(path: &Path, action: &str, retained: Option<&str>, step: &str) -> Result<()> {
    let status = Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "actor_ledger::records::tests::records_crash_child",
        ])
        .env("RECORDS_TEST_PATH", path)
        .env("RECORDS_TEST_GENERATION", retained.unwrap_or_default())
        .env("RECORDS_TEST_ACTION", action)
        .env(faults::KILL_AT, step)
        .status()?;
    assert_eq!(status.signal(), Some(libc::SIGKILL), "{action} {step}");
    Ok(())
}

#[test]
fn interrupted_move_and_return_are_atomic_at_each_write() -> Result<()> {
    for action in ["forward", "back"] {
        for step in [
            "core_records_rows",
            "core_records_history",
            "core_records_heads",
            "core_records_operations",
            "core_preferences_documents",
            "before-commit",
        ] {
            if action == "forward" && step == "core_preferences_documents" {
                continue;
            }
            let root = tempdir()?;
            let mut home = seed(root.path())?;
            let generation = if action == "back" {
                let first = home.core(|tx| screen::forward(tx, "one", "forward", None))?;
                Some(update(&mut home, &first)?)
            } else {
                None
            };
            drop(home);
            kill(root.path(), action, generation.as_deref(), step)?;
            let mut home = open(root.path())?;
            assert_eq!(
                rows::facts(&home.db, "one", "about", None)?
                    .document
                    .as_deref(),
                Some(OLD)
            );
            if let Some(id) = generation {
                assert!(screen::read(&home.db, "one", &id)?.unwrap().contains("new"));
                home.core(|tx| screen::back(tx, "one", "back", &id))?;
            } else {
                home.core(|tx| screen::forward(tx, "one", "forward", None))?;
            }
        }
    }
    Ok(())
}

#[test]
fn lost_answer_after_each_commit_replays_the_result_without_another_write() -> Result<()> {
    let root = tempdir()?;
    drop(seed(root.path())?);
    let mut before: Option<String> = None;
    for action in ["forward", "commit", "back"] {
        kill(root.path(), action, before.as_deref(), "after-commit")?;
        let mut home = open(root.path())?;
        let changes = home.db.total_changes();
        let head = screen::inspect(&home.db, "one")?;
        assert_eq!(head.active, action != "back");
        assert_eq!(
            head.last_operation.as_deref(),
            Some(if action == "commit" { "update" } else { action })
        );
        assert_eq!(head.revision, Some(if action == "forward" { 3 } else { 4 }));
        assert!(!head.in_doubt);
        let repeated = match action {
            "forward" => home.core(|tx| screen::forward(tx, "one", "forward", None))?,
            "commit" => update(&mut home, &head.generation)?,
            _ => home.core(|tx| screen::back(tx, "one", "back", &head.generation))?,
        };
        assert_eq!(repeated, head.generation);
        assert_eq!(home.db.total_changes(), changes);
        if head.active {
            let body = screen::read(&home.db, "one", &repeated)?.unwrap();
            let value: Value = serde_json::from_str(&body)?;
            assert_eq!(value["revision"], if action == "forward" { 3 } else { 4 });
        } else {
            screen::returned(&home.db, "one", &repeated)?;
            assert!(
                rows::facts(&home.db, "one", "about", None)?
                    .document
                    .unwrap()
                    .contains("new")
            );
        }
        before = Some(repeated);
    }
    Ok(())
}

#[test]
fn changed_content_conflicts_and_later_changes_do_not_replace_receipts() -> Result<()> {
    let root = tempdir()?;
    let mut home = seed(root.path())?;
    let first = home.core(|tx| screen::forward(tx, "one", "forward", None))?;
    let result = update(&mut home, &first)?;
    let returned = home.core(|tx| screen::back(tx, "one", "back", &result))?;
    let change = PreferenceChange {
        scope: "about".into(),
        expected_revision: 3,
        changes: json!({"machine_order":["other"]}),
    };
    let proposal = json!({"scope":"about","revision":4,"values":change.changes});
    let changes = home.db.total_changes();
    let err = home
        .core(|tx| {
            screen::commit(
                tx,
                "one",
                "update",
                &first,
                &change,
                Authority::default(),
                &proposal,
            )
        })
        .unwrap_err();
    assert!(err.to_string().contains("operation conflict"));
    let replay = change_receipt(&mut home, &first, "update", 3, "new")?;
    assert_eq!(replay.generation, result);
    assert_eq!(replay.revision, Some(4));
    assert_eq!(screen::inspect(&home.db, "one")?.generation, returned);
    assert_eq!(home.db.total_changes(), changes);
    let again = home.core(|tx| screen::forward(tx, "one", "again", Some(&returned)))?;
    home.db.execute(
        "UPDATE core_records_history SET previous=? WHERE generation=?",
        [&result, &again],
    )?;
    assert!(screen::inspect(&home.db, "one").is_err());
    Ok(())
}

fn first_put(home: &mut HomeWriter, empty: &str) -> Result<()> {
    let command = PreferenceChange {
        scope: "about".into(),
        expected_revision: 0,
        changes: json!({"usage_order":["a"]}),
    };
    let proposal = json!({"scope":"about","revision":1,"values":{"usage_order":["a"],"usage_top_bar_hidden":[],"usage_windows":[],"machine_order":[]}});
    let receipt = home.core(|tx| {
        screen::commit(
            tx,
            "two",
            "update",
            empty,
            &command,
            Authority::default(),
            &proposal,
        )
    })?;
    assert_eq!(receipt.revision, Some(1));
    let body = screen::read(&home.db, "two", &receipt.generation)?.unwrap();
    assert_eq!(serde_json::from_str::<Value>(&body)?, proposal);
    Ok(())
}

#[test]
fn a_new_owner_can_import_and_put_after_review_of_the_restored_home() -> Result<()> {
    let root = tempdir()?;
    let copy = tempdir()?;
    let home = seed(root.path())?;
    home.checkpoints()
        .backup()?
        .vacuum_into(&copy.path().join("home.sqlite3"))?;
    let mut stale = restored(copy.path(), home.epoch()?)?;
    let epoch = crate::file_origin::recorded_restore(&stale.db)?.unwrap();
    assert!(
        rows::facts(&stale.db, "two", "about", None)?
            .document
            .is_none()
    );
    assert!(
        stale
            .core(|tx| screen::forward(tx, "two", "forward", None))
            .is_err()
    );
    let shown = screen::inspect(&stale.db, "two")?;
    assert!(shown.in_doubt && !shown.active);
    stale.core(|tx| screen::accept(tx, "two", &shown))?;
    let empty = stale.core(|tx| screen::forward(tx, "two", "forward", Some(&shown.generation)))?;
    assert!(screen::read(&stale.db, "two", &empty)?.is_none());
    first_put(&mut stale, &empty)?;
    let stored: i64 = stale.db.query_row(
        "SELECT restored FROM core_records_heads WHERE component='screen-preferences' AND owner='two'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(stored, epoch);
    let current = screen::inspect(&stale.db, "two")?;
    assert!(current.active && !current.in_doubt);
    assert_eq!(current.last_operation.as_deref(), Some("update"));
    Ok(())
}

// The first successful turn in the unsigned Pack replay, through the host.
#[test]
fn first_screen_proposal_and_shape_pin() -> Result<()> {
    let root = tempdir()?;
    let mut home = seed(root.path())?;
    let empty = home.core(|tx| screen::forward(tx, "two", "forward", None))?;
    first_put(&mut home, &empty)?;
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

#[test]
fn unlinked_history_survives_upgrade() -> Result<()> {
    struct Original;
    impl CoreTables for Original {
        const NAME: &'static str = Tables::NAME;
        const STEPS: &'static [&'static str] = &[Tables::STEPS[0]];
    }
    let root = tempdir()?;
    let mut home = open(root.path())?;
    home.install_core::<Original>()?;
    let id = crate::digest::hex_sha256(&serde_json::to_vec(&(
        "screen-preferences",
        "one",
        true,
        "nonce",
        "[]",
    ))?);
    home.core::<Original, _>(|tx| {
        tx.execute(
            "INSERT INTO core_records_history VALUES('screen-preferences','one',?,'nonce','[]')",
            [&id],
        )?;
        tx.execute(
            "INSERT INTO core_records_heads VALUES('screen-preferences','one',1,?)",
            [&id],
        )?;
        Ok(())
    })?;
    home.install_core::<Tables>()?;
    assert_eq!(screen::inspect(&home.db, "one")?.generation, id);
    assert!(screen::read(&home.db, "one", &id)?.is_none());
    Ok(())
}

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

#[tokio::test]
async fn old_copy_and_unmarked_empty_ledger_cannot_claim_a_generation() -> Result<()> {
    use crate::store::{Keep, Store};
    let dir = tempdir()?;
    let url = format!("sqlite://{}/main.sqlite?mode=rwc", dir.path().display());
    let main = Store::connect(&url, dir.path().join("artifacts")).await?;
    main.migrate().await?;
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
    screen::witness::save(&main, &returned).await?;
    drop(main);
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
    let main = Store::connect(&url, dir.path().join("artifacts")).await?;
    let mut retained = screen::witness::read(&main).await?;
    let changes = stale.db.total_changes();
    let head = screen::inspect(&stale.db, "one", retained.as_deref())?;
    assert_eq!(head.generation, first);
    assert!(head.active);
    assert_eq!(head.relation, Relation::BehindOrUnknown);
    assert!(screen::adopt(&stale.db, "one", &mut retained).is_err());
    // Losing a receipt and restoring a backup must not look alike, even
    // when both the retained and restored generations were active.
    let mut newer = Some(second.clone());
    assert!(screen::adopt(&stale.db, "one", &mut newer).is_err());
    assert_eq!(newer.as_deref(), Some(second.as_str()));
    assert_eq!(retained.as_deref(), Some(returned.as_str()));
    assert!(stale.core(|tx| screen::back(tx, "one", &returned)).is_err());
    assert!(screen::read(&stale.db, "one", &second).is_err());
    assert!(screen::returned(&stale.db, "one", &returned).is_err());
    assert!(
        stale
            .core(|tx| screen::restore(tx, "one", &second))
            .is_err()
    );
    let (shown, accept) = screen::doubt(&stale.db, "one", retained.as_deref())?.unwrap();
    assert_eq!(shown, head);
    // A change to Main, or selecting a different owner, invalidates review.
    assert!(screen::settle(&stale.db, "one", &mut newer, Keep::Home, &accept).is_err());
    assert_eq!(newer.as_deref(), Some(second.as_str()));
    assert!(screen::settle(&stale.db, "two", &mut retained, Keep::Home, &accept).is_err());
    screen::settle(&stale.db, "one", &mut retained, Keep::Main, &accept)?;
    assert_eq!(retained.as_deref(), Some(returned.as_str()));
    assert!(screen::adopt(&stale.db, "one", &mut retained).is_err());
    let mut settled = screen::witness::read(&main).await?;
    screen::settle(&stale.db, "one", &mut settled, Keep::Home, &accept)?;
    assert_eq!(settled.as_deref(), Some(first.as_str()));
    screen::witness::save(&main, settled.as_deref().unwrap()).await?;
    let mut settled = screen::witness::read(&main).await?;
    assert!(screen::doubt(&stale.db, "one", settled.as_deref())?.is_none());
    assert_eq!(
        screen::adopt(&stale.db, "one", &mut settled)?.relation,
        Relation::Same
    );
    assert_eq!(stale.db.total_changes(), changes);
    let accepted = settled.as_deref().unwrap();
    assert_eq!(
        screen::read(&stale.db, "one", accepted)?.as_deref(),
        Some(OLD)
    );
    let updated = update(&mut stale, accepted)?;
    assert!(screen::settle(&stale.db, "one", &mut retained, Keep::Home, &accept).is_err());
    assert!(screen::read(&stale.db, "one", accepted).is_err());
    assert!(stale.core(|tx| screen::back(tx, "one", accepted)).is_err());
    assert!(screen::adopt(&stale.db, "one", &mut retained).is_err());
    assert_eq!(retained.as_deref(), Some(returned.as_str()));
    let back = stale.core(|tx| screen::back(tx, "one", &updated))?;
    screen::returned(&stale.db, "one", &back)?;
    assert!(
        rows::facts(&stale.db, "one", "about", None)?
            .document
            .unwrap()
            .contains("new")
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
                    "forward" => screen::forward(tx, "one", None)?,
                    "back" => screen::back(tx, "one", &generation)?,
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
            "core_preferences_documents",
            "before-commit",
        ] {
            if action == "forward" && step == "core_preferences_documents" {
                continue;
            }
            let root = tempdir()?;
            let mut home = seed(root.path())?;
            let generation = if action == "back" {
                let first = home.core(|tx| screen::forward(tx, "one", None))?;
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
                home.core(|tx| screen::back(tx, "one", &id))?;
            } else {
                home.core(|tx| screen::forward(tx, "one", None))?;
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn lost_receipt_after_each_commit_resumes_without_repeating_the_operation() -> Result<()> {
    let root = tempdir()?;
    drop(seed(root.path())?);
    let dir = tempdir()?;
    let url = format!("sqlite://{}/main.sqlite?mode=rwc", dir.path().display());
    let main = crate::store::Store::connect(&url, dir.path().join("artifacts")).await?;
    main.migrate().await?;
    for action in ["forward", "commit", "back"] {
        let before = screen::witness::read(&main).await?;
        kill(root.path(), action, before.as_deref(), "after-commit")?;
        let mut retained = screen::witness::read(&main).await?;
        assert_eq!(retained, before);
        let mut home = open(root.path())?;
        let changes = home.db.total_changes();
        let head = screen::inspect(&home.db, "one", retained.as_deref())?;
        assert_eq!(head.relation, Relation::Ahead);
        assert_eq!(head.active, action != "back");
        assert_eq!(screen::adopt(&home.db, "one", &mut retained)?, head);
        assert_eq!(
            screen::inspect(&home.db, "one", retained.as_deref())?.relation,
            Relation::Same
        );
        assert_eq!(home.db.total_changes(), changes);
        let id = retained.as_deref().unwrap();
        screen::witness::save(&main, id).await?;
        if action == "back" {
            screen::returned(&home.db, "one", id)?;
            let latest = rows::facts(&home.db, "one", "about", None)?.document;
            assert!(latest.as_ref().unwrap().contains("new"));
            let again = home.core(|tx| screen::forward(tx, "one", Some(id)))?;
            assert_eq!(screen::read(&home.db, "one", &again)?, latest);
        } else {
            let body = screen::read(&home.db, "one", id)?.unwrap();
            let value: Value = serde_json::from_str(&body)?;
            assert_eq!(value["revision"], if action == "forward" { 3 } else { 4 });
            assert_eq!(
                value["values"]["machine_order"][0],
                if action == "forward" { "old" } else { "new" }
            );
        }
    }
    Ok(())
}

#[test]
fn adoption_requires_exactly_one_verified_step() -> Result<()> {
    let root = tempdir()?;
    let mut home = seed(root.path())?;
    let first = home.core(|tx| screen::forward(tx, "one", None))?;
    let other = home.core(|tx| screen::forward(tx, "two", None))?;
    let second = update(&mut home, &first)?;
    let returned = home.core(|tx| screen::back(tx, "one", &second))?;
    let changes = home.db.total_changes();
    for unknown in [None, Some(other.as_str()), Some(first.as_str())] {
        // The first generation is a real ancestor, but two receipts behind.
        let mut witness = unknown.map(str::to_owned);
        assert_eq!(
            screen::inspect(&home.db, "one", unknown)?.relation,
            Relation::BehindOrUnknown
        );
        assert!(screen::adopt(&home.db, "one", &mut witness).is_err());
        assert_eq!(witness.as_deref(), unknown);
    }
    assert_eq!(home.db.total_changes(), changes);
    assert_eq!(
        screen::inspect(&home.db, "one", Some(&second))?.relation,
        Relation::Ahead
    );
    let (_, accept) = screen::doubt(&home.db, "one", None)?.unwrap();
    screen::settle(
        &home.db,
        "one",
        &mut witness,
        crate::store::Keep::Home,
        &accept,
    )?;
    let chosen = screen::adopt(&home.db, "one", &mut witness)?;
    assert_eq!(chosen.relation, Relation::Same);
    assert!(!chosen.active);
    screen::returned(&home.db, "one", witness.as_deref().unwrap())?;
    let again = home.core(|tx| screen::forward(tx, "one", Some(&returned)))?;
    for older in [None, Some(first.as_str()), Some(second.as_str())] {
        assert_eq!(
            screen::inspect(&home.db, "one", older)?.relation,
            Relation::BehindOrUnknown
        );
    }
    assert_eq!(
        screen::inspect(&home.db, "one", Some(&returned))?.relation,
        Relation::Ahead
    );
    // Substituting the caller's witness as the immediate link invalidates the head.
    home.db.execute(
        "UPDATE core_records_history SET previous=? WHERE generation=?",
        [&second, &again],
    )?;
    let mut witness = Some(second.clone());
    assert!(screen::adopt(&home.db, "one", &mut witness).is_err());
    assert_eq!(witness, Some(second));
    home.db.execute(
        "UPDATE core_records_history SET previous=NULL WHERE generation=?",
        [&again],
    )?;
    assert!(screen::inspect(&home.db, "one", None).is_err());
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

#[test]
fn unlinked_history_survives_upgrade_without_claiming_first_import() -> Result<()> {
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
    assert_eq!(
        screen::inspect(&home.db, "one", None)?.relation,
        Relation::BehindOrUnknown
    );
    assert_eq!(
        screen::inspect(&home.db, "one", Some(&id))?.relation,
        Relation::Same
    );
    assert!(screen::read(&home.db, "one", &id)?.is_none());
    Ok(())
}

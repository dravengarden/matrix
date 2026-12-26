use std::path::PathBuf;

use super::*;
use crate::actor_ledger::{HomeWriter, RecoveryEvidence, Startup};

fn open(home: &Path) -> HomeWriter {
    HomeWriter::open(
        home,
        10,
        1024,
        Startup::Live,
        RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        },
    )
    .unwrap()
}

fn floor(dir: &Path, text: &str) -> PathBuf {
    let path = dir.join("floor.json");
    std::fs::write(&path, text).unwrap();
    path
}

fn mark(home: &Path, floor: &Path, format: u32, writes: &[u32]) -> Result<()> {
    let mut db = Connection::open(home.join("home.sqlite3")).unwrap();
    let tx = db.transaction().unwrap();
    mark_as(&tx, floor, format, writes)?;
    tx.commit().unwrap();
    Ok(())
}

#[test]
fn release_metadata_declares_these_formats() {
    let declared: serde_json::Value =
        serde_json::from_str(include_str!("ledger_format.json")).unwrap();
    assert_eq!(
        declared,
        serde_json::json!({"reader": READER, "writer": WRITER})
    );
}

#[test]
fn prompt_sends_stay_provisional() {
    assert_eq!(PROMPT_SENDS, 1039);
    assert!(KINDS.contains(&PROMPT_SENDS));
    assert!(!WRITES.contains(&PROMPT_SENDS));
}

#[test]
fn a_kind_is_released_with_the_next_number_or_is_provisional() {
    let (first, second) = (PROVISIONAL, PROVISIONAL + 1);
    let kinds = [2, 3, first, second];
    assert!(is_sequence(&kinds, 3));
    // The next release reads one of the others.
    assert!(is_sequence(&[2, 3, first, 4], 4));
    for (wrong, reader) in [
        (kinds, 2),
        (kinds, 4),
        ([2, 3, first, 5], 5),
        ([2, 3, first, 4], 3),
        ([2, 3, 3, first], 4),
        ([2, 3, first, first], 3),
        ([1, 2, 3, first], 3),
    ] {
        assert!(!is_sequence(&wrong, reader), "{wrong:?} {reader}");
    }
}

/// Fails when the writer starts to create a schema this check does not know.
#[test]
fn a_serving_ledger_is_read_without_changing_it() {
    let home = tempfile::tempdir().unwrap();
    assert_eq!(inspect(home.path()), LedgerState::Missing);
    assert!(!home.path().join("home.sqlite3").exists());
    let writer = open(home.path());
    let epoch = writer.epoch().unwrap();
    assert_eq!(inspect(home.path()), LedgerState::Unused);
    assert_eq!(writer.epoch().unwrap(), epoch);
    drop(writer);
    assert_eq!(inspect(home.path()), LedgerState::Unused);
}

#[test]
fn an_unreadable_ledger_is_not_mistaken_for_an_unused_one() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("home.sqlite3");
    std::fs::write(&path, b"damaged".repeat(1000)).unwrap();
    assert!(matches!(inspect(home.path()), LedgerState::Unreadable(_)));
    // The file of a first open that crashed holds nothing yet.
    std::fs::write(&path, b"").unwrap();
    assert_eq!(inspect(home.path()), LedgerState::Unused);
    // An emptied mark must not read as "not in use".
    let db = Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE ledger_use (singleton INTEGER, reader INTEGER)")
        .unwrap();
    assert!(matches!(inspect(home.path()), LedgerState::Unreadable(_)));
}

#[test]
fn a_mark_waits_for_the_floor_and_refuses_older_readers() {
    let home = tempfile::tempdir().unwrap();
    drop(open(home.path()));
    let absent = home.path().join("absent.json");
    assert!(!floor_recorded(&absent));
    for refused in [
        absent,
        floor(home.path(), "{}"),
        floor(home.path(), r#"{"schema":2,"readerSchema":2}"#),
        floor(home.path(), r#"{"schema":1,"readerSchema":1}"#),
    ] {
        let error = mark(home.path(), &refused, 2, &[2]).unwrap_err();
        assert!(error.to_string().contains("rollback_release_unverified"));
    }
    assert_eq!(inspect(home.path()), LedgerState::Unused);

    let ready = floor(
        home.path(),
        r#"{"schema":1,"machine":"hawk","readerSchema":2}"#,
    );
    assert!(floor_recorded(&ready));
    // A release never puts a format in use that it does not declare.
    assert!(mark(home.path(), &ready, 2, &[1]).is_err());
    assert!(mark(home.path(), &ready, 0, &[0, 2]).is_err());
    mark(home.path(), &ready, 2, &[2]).unwrap();
    // A later, lower mark cannot reopen the way to an older reader.
    mark(home.path(), &ready, 1, &[1, 2]).unwrap();
    assert_eq!(inspect_as(home.path(), 2), LedgerState::InUse(2));
    assert!(matches!(inspect_as(home.path(), 1), LedgerState::TooNew(_)));
    // The mark does not stop a release that can read it.
    drop(open(home.path()));
    assert_eq!(inspect_as(home.path(), 3), LedgerState::InUse(2));
}

/// Two kinds of data switch independently, and the host's one number covers
/// both.
#[test]
fn formats_are_put_in_use_in_any_order() {
    let (older, newer) = (PREFERENCES, PREFERENCES + 1);
    assert_eq!(newest(&[]), 0);
    assert_eq!(newest(&[newer, older]), newer);
    let text = format!(r#"{{"schema":1,"readerSchema":{newer}}}"#);
    for order in [[older, newer], [newer, older]] {
        let home = tempfile::tempdir().unwrap();
        drop(open(home.path()));
        let floor = floor(home.path(), &text);
        // The first release uses one of them, although it knows the other.
        let [first, second] = order;
        assert!(mark(home.path(), &floor, second, &[first]).is_err());
        mark(home.path(), &floor, first, &[first]).unwrap();
        assert_eq!(inspect_as(home.path(), newer), LedgerState::InUse(first));
        mark(home.path(), &floor, second, &order).unwrap();
        assert_eq!(inspect_as(home.path(), newer), LedgerState::InUse(newer));
        assert!(matches!(
            inspect_as(home.path(), older),
            LedgerState::TooNew(_)
        ));
    }
}

#[test]
fn a_newer_schema_is_refused() {
    let home = tempfile::tempdir().unwrap();
    drop(open(home.path()));
    Connection::open(home.path().join("home.sqlite3"))
        .unwrap()
        .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
        .unwrap();
    assert!(matches!(inspect(home.path()), LedgerState::TooNew(_)));
}

#[test]
fn only_a_floor_with_sessions_says_that_sessions_moved() {
    // Reader 8 and floor 8 are what every host has today.
    for (floor, recorded, reader, moved) in [
        (8, true, 8, false),
        (0, false, 8, false),
        (0, true, 8, false),
        (SESSIONS - 1, true, SESSIONS, false),
        (SESSIONS, true, 8, true),
        (SESSIONS + 1, true, SESSIONS + 1, true),
        // A damaged record, in a release that reads sessions.
        (0, true, SESSIONS, true),
        (0, false, SESSIONS, false),
    ] {
        let case = (floor, recorded, reader);
        assert_eq!(moved_to(floor, recorded, reader), moved, "{case:?}");
    }
}

/// The previous release declares reader 14. A fake future writer is
/// confined to this temporary Home and never changes WRITES.
#[test]
fn prompt_sends_rollback_keeps_text_and_fences_the_previous_reader() -> Result<()> {
    use crate::{
        session_rows::{self, Body, SessionTables},
        store::Sends,
    };
    const PREVIOUS: u32 = 14;
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    let previous = floor(path, r#"{"schema":1,"readerSchema":14}"#);
    let text =
        serde_json::json!({"text":"first line\n第二行  ".repeat(8192),"content":[]}).to_string();
    {
        let mut writer = open(path);
        writer.install_core::<SessionTables>()?;
        writer.install_core::<Sends>()?;
        let body = Body::stage(writer.cas(), text.clone())?;
        writer.core::<SessionTables, _>(|tx| {
            mark_as(tx, &previous, SESSIONS, &[SESSIONS])?;
            session_rows::take(tx, "s")?;
            session_rows::put_item(tx, "s", "item", body)
        })?;
    }
    let mut db = Connection::open(path.join("home.sqlite3"))?;
    let count = |db: &Connection| {
        db.query_row("SELECT count(*) FROM core_delivery_sends", [], |r| {
            r.get::<_, i64>(0)
        })
    };
    let insert = |tx: &Connection| {
        tx.execute(
            "INSERT INTO core_delivery_sends VALUES(
                'effect','handoff:effect','s',1,1,'item','m',1,1,'worker','unknown',NULL)",
            [],
        )
    };
    let refused = mark(path, &previous, PROMPT_SENDS, &[PROMPT_SENDS]).unwrap_err();
    assert!(refused.to_string().contains("rollback_release_unverified"));
    let ready = floor(
        path,
        &format!(r#"{{"schema":1,"readerSchema":{PROMPT_SENDS}}}"#),
    );
    assert!(mark_in_use(&db, &ready, PROMPT_SENDS).is_err());
    {
        let tx = db.transaction()?;
        mark_as(&tx, &ready, PROMPT_SENDS, &[PROMPT_SENDS])?;
        insert(&tx)?;
        tx.rollback()?;
    }
    assert_eq!(inspect_as(path, PREVIOUS), LedgerState::InUse(SESSIONS));
    assert_eq!(count(&db)?, 0);
    {
        let old = open(path);
        assert_eq!(
            session_rows::item(&db, old.cas(), "s", "item")?.as_ref(),
            Some(&text)
        );
    }
    let tx = db.transaction()?;
    mark_as(&tx, &ready, PROMPT_SENDS, &[PROMPT_SENDS])?;
    insert(&tx)?;
    tx.commit()?;
    // An older mark cannot make the rollback candidate eligible again.
    mark(path, &ready, SESSIONS, &[SESSIONS])?;
    assert!(matches!(inspect_as(path, PREVIOUS), LedgerState::TooNew(_)));
    assert_eq!(
        inspect_as(path, PROMPT_SENDS),
        LedgerState::InUse(PROMPT_SENDS)
    );
    let compatible = open(path);
    assert_eq!(
        session_rows::item(&db, compatible.cas(), "s", "item")?,
        Some(text)
    );
    assert_eq!(count(&db)?, 1);
    assert!(!Sends::available(
        &db,
        "s",
        "next",
        Some("new"),
        "another",
        true
    )?);
    Ok(())
}

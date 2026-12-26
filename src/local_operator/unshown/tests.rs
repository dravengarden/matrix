use std::os::unix::fs::PermissionsExt as _;

use super::*;
use crate::matrix_session_rules::{
    Status,
    session::{Identity, Item, Kind, Sent},
};

/// A session, the stage of its prompt and whether its turn is over, and its text.
type Prompt<'a> = (&'a str, Option<(Stage, bool)>, Option<&'a str>);

/// A ledger with one actor for each prompt.
fn home(sent: &[Prompt<'_>]) -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let db = rusqlite::Connection::open(home.path().join("home.sqlite3")).unwrap();
    db.execute_batch(
        "CREATE TABLE actors(actor TEXT PRIMARY KEY, state BLOB NOT NULL);
         CREATE TABLE core_session_owners(session_id TEXT, owner TEXT, generation INTEGER);
         CREATE TABLE core_session_items(session_id TEXT, item_id TEXT, body TEXT, object TEXT);",
    )
    .unwrap();
    for (session, stage, text) in sent {
        let mut state = State::new(Identity::default(), Status::Running);
        state.sent = stage.map(|(stage, over)| Sent {
            item: Item {
                id: "row".into(),
                cmid: Some("message".into()),
                kind: Kind::Prompt,
                origin: None,
                by: None,
                schedule: None,
                request: None,
            },
            epoch: 1,
            stage,
            requested: false,
            cancelled: false,
            over,
            shown: false,
        });
        let state = snapshot::encode::<Session>(&state).unwrap();
        let state: Value = serde_json::from_slice(&state).unwrap();
        let state = serde_json::to_vec(&json!({"state": state})).unwrap();
        db.execute(
            "INSERT INTO actors VALUES('session:' || ?1, ?2)",
            rusqlite::params![session, state],
        )
        .unwrap();
        db.execute(
            "INSERT INTO core_session_owners VALUES(?1,'actor',1)",
            [session],
        )
        .unwrap();
        if let Some(text) = text {
            let body = json!({"text": text, "content": [{"type": "image"}]}).to_string();
            db.execute(
                "INSERT INTO core_session_items VALUES(?1,'row',?2,NULL)",
                [*session, &body],
            )
            .unwrap();
        }
    }
    home
}

fn safe(found: &Found) -> bool {
    report(found, None)["safe_to_go_back"] == true
}

#[test]
fn delivery_a0_every_open_prompt_is_listed_without_its_text() {
    let quiet = find(home(&[("quiet", None, None)]).path()).unwrap();
    assert!(safe(&quiet) && quiet.shown.is_empty());

    for stage in [
        (Stage::Leaving, false),
        (Stage::Unconfirmed, false),
        (Stage::Delivered, false),
        (Stage::Delivered, true),
    ] {
        let home = home(&[("quiet", None, None), ("open", Some(stage), Some("secret"))]);
        let found = find(home.path()).unwrap();
        assert!(!safe(&found), "{stage:?}");
        let shown = report(&found, None);
        assert_eq!(shown["prompts"][0]["session"], "open");
        assert!(!shown.to_string().contains("secret"));
        assert_eq!(found.full[0]["text"]["text"], "secret");
        assert_eq!(found.full[0]["text"]["content"][0]["type"], "image");
    }
}

#[test]
fn delivery_a0_what_nobody_can_read_is_never_safe() {
    let without_text = home(&[("open", Some((Stage::Delivered, true)), None)]);
    let found = find(without_text.path()).unwrap();
    assert_eq!((found.shown.len(), found.unreadable.len()), (1, 1));
    assert!(!safe(&found));

    let broken = home(&[("quiet", None, None)]);
    let db = rusqlite::Connection::open(broken.path().join("home.sqlite3")).unwrap();
    db.execute("UPDATE actors SET state='{}'", []).unwrap();
    let found = find(broken.path()).unwrap();
    assert_eq!((found.shown.len(), found.unreadable.len()), (0, 1));
    assert!(!safe(&found));
    db.execute("DELETE FROM actors", []).unwrap();
    assert!(!safe(&find(broken.path()).unwrap()));

    let nothing = tempfile::tempdir().unwrap();
    assert!(find(nothing.path()).is_err());
    assert!(!nothing.path().join("home.sqlite3").exists());
}

#[test]
fn delivery_a0_the_saved_file_is_private_and_replaces_nothing() {
    let home = home(&[("open", Some((Stage::Delivered, true)), Some("secret"))]);
    let config = home.path().join("config.json");
    let config_text = json!({"state_dir": home.path()}).to_string();
    std::fs::write(&config, config_text).unwrap();
    let main = home.path().join("matrix.sqlite3");
    assert!(run(&config, Ok(main.clone()), None).is_err());
    assert!(!main.exists());
    let db = rusqlite::Connection::open(&main).unwrap();
    db.execute_batch("CREATE TABLE settings(key TEXT PRIMARY KEY, value TEXT NOT NULL)")
        .unwrap();
    assert!(run(&config, Ok(main.clone()), None).is_err());

    let saved = home.path().join("saved.json");
    run(&config, Ok(main.clone()), Some(&saved)).unwrap();
    let mode = std::fs::metadata(&saved).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let first = std::fs::read_to_string(&saved).unwrap();
    assert!(first.contains("secret"));
    assert!(run(&config, Ok(main.clone()), Some(&saved)).is_err());
    assert_eq!(std::fs::read_to_string(&saved).unwrap(), first);
}

#[test]
fn delivery_a0_sessions_held_after_a_restore_are_named() {
    let home = home(&[("quiet", None, None)]);
    let mut found = find(home.path()).unwrap();
    let main = main_store(Some("sqlite:///x/matrix.sqlite3?mode=rwc"), home.path()).unwrap();
    assert_eq!(main, Path::new("/x/matrix.sqlite3"));

    let main = home.path().join("main.sqlite3");
    let db = rusqlite::Connection::open(&main).unwrap();
    db.execute_batch(
        "CREATE TABLE settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);
         INSERT INTO settings VALUES('session_delivery_hold:message','\"operation\"');",
    )
    .unwrap();
    assert!(held_in_main(&main).unwrap().is_empty());
    db.execute(
        "INSERT INTO settings VALUES('session_ledger:restored_work', ?1)",
        [
            json!({"main": 1, "ledger": null, "held": {"restored": {}, "moved": {"actor": true}}})
                .to_string(),
        ],
    )
    .unwrap();
    found.held.extend(held_in_main(&main).unwrap());
    let shown = report(&found, None);
    assert_eq!(shown["held_after_a_restore"], json!(["moved", "restored"]));
    let held = shown["held"].as_str().unwrap();
    assert!(held.starts_with("sessions held after a restore: 2."));
    assert!(safe(&found), "it loses nothing");
}

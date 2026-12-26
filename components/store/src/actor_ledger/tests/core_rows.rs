use super::*;
use anyhow::ensure;

/// The first user will be the transcript. This is the smallest such table.
struct Notes;

impl CoreTables for Notes {
    const NAME: &'static str = "notes";
    const STEPS: &'static [&'static str] = &[
        "CREATE TABLE core_notes_rows (session TEXT NOT NULL, seq INTEGER NOT NULL,
            body TEXT NOT NULL, PRIMARY KEY(session,seq)) STRICT",
        "CREATE INDEX core_notes_body ON core_notes_rows(body)",
    ];
}

struct Stray;

impl CoreTables for Stray {
    const NAME: &'static str = "stray";
    const STEPS: &'static [&'static str] = &["CREATE TABLE notes (id INTEGER) STRICT"];
}

fn add(tx: &CoreTx<'_, Notes>, seq: i64) -> Result<()> {
    tx.execute("INSERT INTO core_notes_rows VALUES('s',?,'text')", [seq])?;
    Ok(())
}

fn message(recipient: &str) -> CoreMessage<'_> {
    CoreMessage {
        owner_scope: AUTH.owner_scope,
        component: "pack",
        recipient,
        payload: b"\"ended\"",
    }
}

#[test]
fn core_rows_commit_with_their_message_or_not_at_all() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.install_core::<Notes>()?;
    home.install_core::<Notes>()?;
    assert!(home.install_core::<Stray>().is_err());
    assert_eq!(
        scalar(
            &home,
            "SELECT count(*) FROM sqlite_schema WHERE name='notes'"
        ),
        0
    );
    assert!(
        home.core::<Notes, _>(|tx| {
            add(tx, 1)?;
            ensure!(tx.send(&message("user"))? == CoreSent::Queued);
            add(tx, 1)
        })
        .is_err()
    );
    assert_eq!(scalar(&home, "SELECT count(*) FROM core_notes_rows"), 0);
    assert_eq!(home.delivery_counts()?.pending, 0);

    home.core::<Notes, _>(|tx| {
        add(tx, 1)?;
        ensure!(tx.send(&message("user"))? == CoreSent::Queued);
        Ok(())
    })?;
    drop(home);
    let mut home = open(dir.path())?;
    home.install_core::<Notes>()?;
    let due = home.due_deliveries(now_ms(), 10)?;
    assert_eq!(due.len(), 1);
    assert_eq!(
        (
            due[0].actor.as_str(),
            due[0].sender.as_str(),
            due[0].owner_scope.as_str(),
            due[0].component.as_deref(),
        ),
        ("user", "matrix.core", AUTH.owner_scope, Some("pack"))
    );
    let epoch = home.epoch()?;
    home.commit_turn(
        &Transition {
            messages: &[],
            wakes: &[],
            effects: &[],
            ..request(epoch)
        },
        TurnMeta {
            component: Some("pack"),
            delivery: Some(due[0].id),
            record: Some(b"{}"),
            ..TurnMeta::default()
        },
    )?;
    assert_eq!(home.prune()?.receipts, 1, "the message's own receipt");
    Ok(())
}

#[test]
fn a_transition_and_core_rows_share_one_commit() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.install_core::<Notes>()?;
    let commit = |home: &mut HomeWriter, seq| {
        home.atomically(|home| {
            home.commit(&request(1))?;
            home.core::<Notes, _>(|tx| add(tx, seq).and_then(|()| add(tx, 2)))
        })
    };
    assert!(commit(&mut home, 2).is_err());
    assert_eq!(counts(&home), [0; 9]);
    commit(&mut home, 1)?;
    assert_eq!(scalar(&home, "SELECT count(*) FROM core_notes_rows"), 2);
    assert_eq!(scalar(&home, "SELECT count(*) FROM actors"), 1);
    Ok(())
}

#[test]
fn core_messages_respect_scope_deletion_and_reserved_senders() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.install_core::<Notes>()?;
    home.commit(&request(1))?;
    home.replay_journal(RecoveryEvidence {
        deleted: &["gone"],
        revoked: &[],
    })?;
    // The rows still commit.
    let sent = home.core::<Notes, _>(|tx| {
        add(tx, 1)?;
        tx.send(&message("gone"))
    })?;
    assert_eq!(sent, CoreSent::Deleted);
    assert_eq!(scalar(&home, "SELECT count(*) FROM core_notes_rows"), 1);
    let foreign = CoreMessage {
        owner_scope: "other",
        ..message("user")
    };
    assert!(home.core::<Notes, _>(|tx| tx.send(&foreign)).is_err());
    let sent = home.core::<Notes, _>(|tx| tx.send(&message("user")))?;
    assert_eq!(sent, CoreSent::Queued);
    let core = "matrix.core/4/pack/owner/session";
    assert_eq!(
        scalar(
            &home,
            &format!("SELECT count(*) FROM actors WHERE actor='{core}'")
        ),
        1
    );
    // No Pack can run as Core, and a reply to Core comes back.
    for (actor, expected_revision) in [(core, 1), ("matrix.core", 0), ("matrix.other", 0)] {
        let error = home
            .commit(&Transition {
                actor,
                op_id: "forged",
                expected_revision,
                effects: &[],
                ..request(1)
            })
            .unwrap_err();
        assert_eq!(error.to_string(), "actor unavailable");
    }
    home.commit(&Transition {
        op_id: "reply",
        expected_revision: 1,
        messages: &[Message {
            recipient: core,
            payload: b"1",
        }],
        effects: &[],
        ..request(1)
    })?;
    assert_eq!(
        scalar(
            &home,
            "SELECT count(*) FROM deliveries WHERE undelivered=1 AND recipient='user'"
        ),
        1
    );
    Ok(())
}

#[test]
fn core_rows_hold_and_release_objects() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.install_core::<Notes>()?;
    let object = home.cas().stage(b"body")?;
    let digest = object.digest().to_owned();
    let again = home.cas().stage(b"body")?;
    home.core::<Notes, _>(|tx| {
        add(tx, 1)?;
        tx.hold("s/1", object)?;
        tx.hold("s/1", again)
    })?;
    let path = dir.path().join("objects").join(&digest);
    age(&path, 30)?;
    home.prune()?;
    assert_eq!(home.collect_orphans()?, 0);
    assert_eq!(scalar(&home, "SELECT refcount FROM objects"), 1);
    home.core::<Notes, _>(|tx| tx.release("s/1"))?;
    home.prune()?;
    assert_eq!(home.collect_orphans()?, 0, "grace starts at the release");
    home.db.execute("UPDATE released_objects SET at_ms=0", [])?;
    home.prune()?;
    assert_eq!(scalar(&home, "SELECT count(*) FROM objects"), 0);
    assert_eq!(home.collect_orphans()?, 1);
    assert!(!path.exists());
    Ok(())
}

#[test]
fn each_scope_and_component_has_a_core_sender_of_its_own() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.install_core::<Notes>()?;
    // Joined with a slash, these two pairs would read the same.
    let pairs = [("first", "a/b", "c"), ("second", "a", "b/c")];
    let to = |(recipient, component, owner_scope)| CoreMessage {
        owner_scope,
        component,
        recipient,
        payload: b"1",
    };
    for pair in pairs {
        let sent = home.core::<Notes, _>(|tx| tx.send(&to(pair)))?;
        assert_eq!(sent, CoreSent::Queued);
    }
    let due = home.due_deliveries(now_ms(), 10)?;
    let seen: Vec<_> = due
        .iter()
        .map(|d| {
            let component = d.component.as_deref().unwrap();
            (d.actor.as_str(), component, d.owner_scope.as_str())
        })
        .collect();
    assert_eq!(seen, pairs);
    // A sender row that says something else is not used.
    for (change, back) in [
        (
            "UPDATE actor_components SET component='x' WHERE component='a'",
            "UPDATE actor_components SET component='a' WHERE component='x'",
        ),
        (
            "UPDATE actors SET owner_scope='x' WHERE owner_scope='b/c'",
            "UPDATE actors SET owner_scope='b/c' WHERE owner_scope='x'",
        ),
    ] {
        assert_eq!(home.db.execute(change, [])?, 1);
        assert!(home.core::<Notes, _>(|tx| tx.send(&to(pairs[1]))).is_err());
        home.db.execute(back, [])?;
    }
    let sent = home.core::<Notes, _>(|tx| tx.send(&to(pairs[1])))?;
    assert_eq!(sent, CoreSent::Queued);
    Ok(())
}

#[test]
fn a_panic_leaves_no_transaction_open() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    let object = home.cas().stage(b"pinned")?;
    let path = dir.path().join("objects").join(object.digest());
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        home.atomically(|home| -> Result<()> {
            home.commit(&request(1))?;
            home.keep(vec![object]);
            panic!("a caller's bug")
        })
    }));
    assert!(panicked.is_err());
    age(&path, 30)?;
    assert_eq!(home.collect_orphans()?, 1, "no longer pinned");
    // The next commit is durable, not a part of the abandoned one.
    assert!(!home.commit(&request(1))?.replay);
    drop(home);
    let mut home = open(dir.path())?;
    assert_eq!(scalar(&home, "SELECT count(*) FROM log"), 1);
    assert!(home.commit(&request(2))?.replay);
    Ok(())
}

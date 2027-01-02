mod backup;
mod callbacks;
mod erase;
mod hold;
mod log_file;
mod recovery;
use crate::{Item, Journal, Status};
use account_authority::{State, Store};
use actor_contract::*;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::{TempDir, tempdir};

fn witness(path: &Path) -> PathBuf {
    path.parent().unwrap().join("stamp")
}

fn fixture() -> (TempDir, PathBuf, Journal) {
    let parent = tempdir().unwrap();
    let path = parent.path().join("journal");
    let db = Journal::create(&path, &witness(&path)).unwrap();
    (parent, path, db)
}

fn input() -> Input {
    Input::Message(Message {
        tag: MessageTag::Message,
        payload: "full 🦀 text".into(),
    })
}

fn turn() -> Turn {
    decode(
        br#"{"actor":"a","input_id":"i","source_pos":1,"expected_rev":0,
    "proposal":{"state":"v","log":["first","second"],
    "messages":[{"actor":"b","input_id":"m","input":{"tag":"message","payload":"x"}}],
    "timers":[{"due_ms":12,"timer":{"tag":"timer","timer_id":"t","payload":"y"}}],
    "effects":[{"effect_id":"e","kind":"put","class":"lookup","payload":"p"}]}}"#,
    )
    .unwrap()
}

fn reference(key: &str) -> AttemptRef {
    AttemptRef {
        attempt_id: key.into(),
        session: "a".into(),
        epoch: 8,
    }
}
fn written() -> Outcome {
    Outcome::Written(Written {
        tag: WrittenTag::Written,
    })
}
fn unknown() -> Outcome {
    Outcome::Unknown(Unknown {
        tag: UnknownTag::Unknown,
    })
}
fn snapshot(run: u64) -> Vec<u8> {
    serde_json::to_vec(&State {
        run,
        looping: true,
        ..State::default()
    })
    .unwrap()
}

fn prepared(db: &mut Journal) {
    assert!(db.accept("a", "i", &input()).unwrap());
    assert_eq!(db.commit(turn()).unwrap(), Commit::Committed);
}
fn claim(db: &Journal) -> Attempt {
    db.claim("s", "a", Some("i"), &reference("e")).unwrap().0
}

#[test]
fn replay_has_one_complete_receipt() {
    let (_dir, path, mut db) = fixture();
    assert!(Journal::open(&path, &witness(&path)).is_err());
    prepared(&mut db);
    drop(db);
    let mut db = Journal::open(&path, &witness(&path)).unwrap();
    assert_eq!(db.commit(turn()).unwrap(), Commit::AlreadyApplied);
    assert!(!db.accept("a", "i", &input()).unwrap());
    let mut changed = turn();
    changed.proposal.state = "different".into();
    assert!(db.commit(changed).is_err());
    assert_eq!(db.read("a", Some(1)).unwrap(), Some(turn()));
    assert_eq!(db.next("a", 11).unwrap(), None);
    assert!(matches!(db.next("a",12).unwrap(),Some((key,Input::Timer(_))) if key=="t"));
    assert!(matches!(db.next("b",0).unwrap(),Some((key,Input::Message(_))) if key=="m"));
    assert_eq!(
        db.lock()
            .unwrap()
            .db
            .query_row("SELECT count(*) FROM effects", [], |r| r.get::<_, u64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        db.lock()
            .unwrap()
            .db
            .query_row("SELECT count(*) FROM deliveries", [], |r| r
                .get::<_, u64>(0))
            .unwrap(),
        3
    );
}

#[test]
fn conflict_at_last_insert_rolls_everything_back() {
    let (_dir, path, mut db) = fixture();
    db.accept("a", "i", &input()).unwrap();
    let mut t = turn();
    t.proposal.effects.push(t.proposal.effects[0].clone());
    assert!(db.commit(t).is_err());
    drop(db);
    let mut db = Journal::open(&path, &witness(&path)).unwrap();
    assert_eq!(db.read("a", None).unwrap(), None);
    assert_eq!(db.next("b", 20).unwrap(), None);
    assert_eq!(db.next("a", 20).unwrap(), Some(("i".into(), input())));
    assert!(db.claim("s", "a", None, &reference("e")).is_err());
    assert_eq!(db.commit(turn()).unwrap(), Commit::Committed);
}

#[test]
fn position_revision_and_limits_are_native() {
    let (_dir, _, mut db) = fixture();
    db.accept("a", "i", &input()).unwrap();
    for (rev, pos) in [(0, 2), (1, 1)] {
        let mut t = turn();
        t.expected_rev = rev;
        t.source_pos = pos;
        assert_eq!(db.commit(t).unwrap(), Commit::Stale);
    }
    let mut t = turn();
    t.proposal.log = vec!["x".into(); 129];
    assert!(db.commit(t).is_err());
    assert_eq!(
        db.item("a", "i").unwrap(),
        Some(Item {
            input: input(),
            status: Status::Waiting
        })
    );
    assert!(db.read("a", None).unwrap().is_none());
}

#[test]
fn only_one_claim_and_only_matching_evidence() {
    let (_dir, _, mut db) = fixture();
    prepared(&mut db);
    assert!(db.claim("s", "other", None, &reference("e")).is_err());
    let handles: Vec<_> = (0..6)
        .map(|_| {
            let db = db.clone();
            tasks::thread(move || db.claim("s", "a", Some("i"), &reference("e")))
        })
        .collect();
    let winners: Vec<_> = handles
        .into_iter()
        .filter_map(|h| h.join().unwrap().ok())
        .collect();
    assert_eq!(winners.len(), 1);
    let (a, e) = &winners[0];
    assert_eq!(e.payload, "p");
    assert_eq!(
        db.item("a", "i").unwrap().unwrap().status,
        Status::Possible(a.clone())
    );
    db.settle("s", a, &unknown()).unwrap();
    assert!(db.claim("s", "a", None, &reference("e")).is_err());
    for wrong in [
        Attempt {
            epoch: 9,
            ..a.clone()
        },
        Attempt {
            session: "b".into(),
            ..a.clone()
        },
        Attempt {
            number: 4,
            ..a.clone()
        },
    ] {
        assert!(db.settle("s", &wrong, &written()).is_err());
    }
    assert!(db.settle("z", a, &written()).is_err());
    db.settle("s", a, &written()).unwrap();
    db.settle("s", a, &written()).unwrap();
    assert!(db.settle("s", a, &unknown()).is_err());
    assert_eq!(
        db.item("a", "i").unwrap().unwrap().status,
        Status::Recorded(a.clone(), written())
    );
}

#[test]
fn numbers_span_destinations_and_survive_restart() {
    let (_dir, path, mut db) = fixture();
    prepared(&mut db);
    assert_eq!(claim(&db).number, 1);
    drop(db);
    let mut db = Journal::open(&path, &witness(&path)).unwrap();
    for (key, scope, number) in [("q", "s", 2), ("r", "z", 1)] {
        let mut t = turn();
        t.actor = key.into();
        t.proposal.messages.clear();
        t.proposal.effects[0].effect_id = key.into();
        db.accept(key, "i", &input()).unwrap();
        db.commit(t).unwrap();
        let mut dest = reference(key);
        dest.session = key.into();
        assert_eq!(db.claim(scope, key, None, &dest).unwrap().0.number, number);
    }
    assert!(db.claim("z", "a", None, &reference("e")).is_err());
    assert_eq!(db.attempt("e").unwrap().unwrap().2, Some(unknown()));
}

#[test]
fn two_places_of_an_account_take_their_numbers_from_one_sequence() {
    let (_dir, path, mut db) = fixture();
    prepared(&mut db);
    db.share("other", "s").unwrap();
    assert!(db.share("third", "other").is_err());
    assert!(db.share("s", "third").is_err());
    assert_eq!(db.account("other"), "s");
    assert_eq!(db.account("z"), "z");
    let clone = db.clone();
    assert_eq!(claim(&db).number, 1);
    for (key, scope, number) in [("q", "other", 2), ("r", "z", 1), ("t", "s", 3)] {
        let mut t = turn();
        t.actor = key.into();
        t.proposal.messages.clear();
        t.proposal.effects[0].effect_id = key.into();
        db.accept(key, "i", &input()).unwrap();
        db.commit(t).unwrap();
        let mut dest = reference(key);
        dest.session = key.into();
        let next = clone.read_with(|tx| clone.next_number(tx, scope)).unwrap();
        assert_eq!(next, number);
        assert_eq!(db.claim(scope, key, None, &dest).unwrap().0.number, number);
        assert_eq!(db.attempt(key).unwrap().unwrap().0, scope);
    }
    drop(clone);
    drop(db);
    Journal::open(&path, &witness(&path)).unwrap();
}

#[test]
fn snapshot_take_replaces_the_previous_owner() {
    let (_dir, path, db) = fixture();
    let first = db.take("s").unwrap();
    assert!(first.state.is_none());
    assert!(db.save("s", 0, &snapshot(1)).is_err());
    db.save("s", first.owner, &snapshot(1)).unwrap();
    db.save("s", first.owner, &snapshot(2)).unwrap();
    let second = db.clone().take("s").unwrap();
    assert!(second.owner > first.owner);
    assert_eq!(second.state.unwrap(), snapshot(2));
    assert!(db.save("s", first.owner, &snapshot(3)).is_err());
    assert!(!db.while_owned("s", first.owner, &mut || panic!("replaced")));
    assert!(db.save("s", second.owner, b"{}").is_err());
    drop(db);
    let db = Journal::open(&path, &witness(&path)).unwrap();
    let third = db.take("s").unwrap();
    assert!(third.owner > second.owner);
    assert_eq!(third.state.unwrap(), snapshot(2));
    assert!(!db.while_owned("s", second.owner, &mut || panic!("stale")));
    assert!(db.while_owned("s", third.owner, &mut || {}));
}

#[test]
fn old_copy_stays_closed_and_keeps_text() {
    let (dir, path, mut db) = fixture();
    let owner = db.take("s").unwrap().owner;
    db.save("s", owner, &snapshot(1)).unwrap();
    prepared(&mut db);
    let a = claim(&db);
    let file = path.join("ledger.sqlite");
    let saved = dir.path().join("saved");
    // As a cold copy after a kill takes it: the log belongs to the file.
    fs::copy(&file, &saved).unwrap();
    fs::copy(crate::upkeep::log_file(&file), dir.path().join("log")).unwrap();
    db.settle("s", &a, &written()).unwrap();
    drop(db);
    fs::copy(saved, &file).unwrap();
    fs::copy(dir.path().join("log"), crate::upkeep::log_file(&file)).unwrap();
    for _ in 0..2 {
        let db = Journal::open(&path, &witness(&path)).unwrap();
        assert!(db.needs_review());
        assert_eq!(
            db.item("a", "i").unwrap(),
            Some(Item {
                input: input(),
                status: Status::Recorded(a.clone(), unknown())
            })
        );
        assert!(db.take("s").is_err());
        assert!(db.save("s", owner, &snapshot(2)).is_err());
        assert!(db.accept("c", "u", &input()).is_err());
    }
}

#[test]
fn missing_witness_blocks_unclaimed_work() {
    let (_dir, path, mut db) = fixture();
    prepared(&mut db);
    drop(db);
    fs::remove_file(witness(&path)).unwrap();
    let db = Journal::open(&path, &witness(&path)).unwrap();
    assert!(db.needs_review());
    assert_eq!(
        db.item("a", "i").unwrap().unwrap().status,
        Status::Held("review required".into())
    );
    assert!(db.claim("s", "a", Some("i"), &reference("e")).is_err());
}

thread_local! {
    pub static ROOM: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

#[test]
fn a_full_disk_refuses_the_change_and_blocks_nothing() {
    let (_dir, path, db) = fixture();
    let stamp = fs::read(witness(&path)).unwrap();
    ROOM.set(Some((64 << 20) - 1));
    let refused = db.accept("a", "i", &input()).unwrap_err();
    assert_eq!(refused.to_string(), "storage full");
    assert!(!db.needs_review());
    assert_eq!(fs::read(witness(&path)).unwrap(), stamp);
    assert!(db.item("a", "i").unwrap().is_none());
    ROOM.set(None);
    db.accept("a", "i", &input()).unwrap();
}

#[test]
fn a_witness_that_cannot_be_written_blocks_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, path, db) = fixture();
    let aside = dir.path().join("aside");
    fs::create_dir(&aside).unwrap();
    drop(db);
    let stamp = aside.join("stamp");
    for name in ["stamp", "stamp.lock"] {
        fs::rename(dir.path().join(name), aside.join(name)).unwrap();
    }
    let db = Journal::open(&path, &stamp).unwrap();
    while !prepared_ahead(&db) {
        std::thread::yield_now();
    }
    let mode = |bits| fs::set_permissions(&aside, fs::Permissions::from_mode(bits)).unwrap();
    // Nobody but root can make the new file now. No descriptor left looks the same.
    mode(0o500);
    if fs::write(aside.join("probe"), "").is_ok() {
        return;
    }
    // Once with the files made ahead, once without.
    for _ in 0..2 {
        assert!(db.accept("a", "i", &input()).is_err());
        assert!(!db.needs_review());
    }
    mode(0o700);
    db.accept("a", "i", &input()).unwrap();
}

pub fn cut(point: &str) {
    if std::env::var("TEST_CUT").as_deref() == Ok(point) {
        std::process::exit(91);
    }
}

fn prepared_ahead(db: &Journal) -> bool {
    db.lock().unwrap().ahead.settled()
}

#[test]
fn child() {
    let Ok(dir) = std::env::var("TEST_JOURNAL") else {
        return;
    };
    if std::env::var("TEST_OP").as_deref() == Ok("exclude") {
        let path = Path::new(&dir);
        assert!(Journal::open(path, &witness(path)).is_err());
        assert!(Journal::open(path, &path.parent().unwrap().join("other")).is_err());
        return;
    }
    let mut db = Journal::open(Path::new(&dir), &witness(Path::new(&dir))).unwrap();
    while std::env::var("TEST_AHEAD").is_ok() && !prepared_ahead(&db) {
        std::thread::yield_now();
    }
    match std::env::var("TEST_OP").unwrap().as_str() {
        "accept" => {
            db.accept("a", "i", &input()).unwrap();
        }
        "commit" => {
            db.commit(turn()).unwrap();
        }
        "claim" => {
            claim(&db);
        }
        "settle" => {
            db.settle("s", &db.attempt("e").unwrap().unwrap().1, &written())
                .unwrap();
        }
        "erase" => {
            db.erase_with(&["a".into()], |_, _| Ok(())).unwrap();
        }
        "save" => {
            let owner = db.take("s").unwrap().owner;
            db.save("s", owner, &snapshot(1)).unwrap();
        }
        _ => unreachable!(),
    }
    panic!("cut missed");
}

#[test]
fn stop_at_each_boundary() {
    stop_each(false);
}

#[test]
fn stop_at_each_boundary_with_the_witness_prepared() {
    stop_each(true);
}

fn stop_each(ahead: bool) {
    for op in [
        "accept", "commit", "claim", "recover", "settle", "save", "erase",
    ] {
        for point in ["before", "published", "committed", "after", "result"] {
            if point == "result" && !matches!(op, "recover" | "settle") {
                continue;
            }
            let (_dir, path, mut db) = fixture();
            if op == "commit" {
                db.accept("a", "i", &input()).unwrap();
            }
            if matches!(op, "claim" | "settle" | "recover" | "erase") {
                prepared(&mut db);
            }
            if op == "recover" {
                claim(&db);
            }
            if matches!(op, "settle" | "erase") {
                // Make recovery a no-op so this cut targets the evidence commit.
                db.settle("s", &claim(&db), &unknown()).unwrap();
            }
            drop(db);
            let mut child = Command::new(std::env::current_exe().unwrap());
            // The writer finds its files for the witness ready, or it does not.
            if ahead {
                child.env("TEST_AHEAD", "1");
            }
            let status = child
                .args(["--exact", "tests::child"])
                .env("TEST_JOURNAL", &path)
                .env("TEST_OP", op)
                .env("TEST_CUT", point)
                .output()
                .unwrap()
                .status;
            assert_eq!(status.code(), Some(91), "{op} {point}");
            let db = Journal::open(&path, &witness(&path)).unwrap();
            assert!(!db.needs_review(), "{op} {point}");
            let applied = matches!(point, "after" | "committed");
            if matches!(op, "recover" | "settle") {
                let results = db
                    .items("a", 0, 20)
                    .unwrap()
                    .into_iter()
                    .filter_map(|e| match e.item.input {
                        Input::EffectResult(r) => Some(r.outcome),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                let expected = if op == "settle" && applied {
                    vec![unknown(), written()]
                } else {
                    vec![unknown()]
                };
                assert_eq!(results, expected, "{op} {point}");
            }
            match op {
                "accept" => assert_eq!(db.item("a", "i").unwrap().is_some(), applied),
                "commit" => {
                    assert_eq!(db.read("a", None).unwrap().is_some(), applied);
                    assert_eq!(db.next("b", 0).unwrap().is_some(), applied);
                }
                "claim" => assert_eq!(db.attempt("e").unwrap().is_some(), applied),
                "recover" => assert_eq!(db.attempt("e").unwrap().unwrap().2, Some(unknown())),
                "settle" => assert_eq!(
                    db.attempt("e").unwrap().unwrap().2,
                    Some(if applied { written() } else { unknown() })
                ),
                // All of it or nothing, whenever the process ends.
                "erase" => {
                    let gone = db
                        .read("a", None)
                        .unwrap()
                        .unwrap()
                        .proposal
                        .state
                        .is_empty();
                    assert_eq!(gone, applied, "{point}");
                    let item = db.item("a", "i").unwrap().unwrap().input;
                    assert_eq!(item == input(), !applied, "{point}");
                    assert!(db.next("b", 0).unwrap().is_some());
                }
                "save" if !db.needs_review() => {
                    assert_eq!(db.take("s").unwrap().state.is_some(), applied)
                }
                _ => {}
            }
        }
    }
}

#[test]
fn independent_read_and_corrupt_records() {
    let (_dir, _, mut db) = fixture();
    prepared(&mut db);
    let owner = db.take("s").unwrap().owner;
    db.save("s", owner, &snapshot(1)).unwrap();
    let a = claim(&db);
    db.settle("s", &a, &written()).unwrap();
    db.lock()
        .unwrap()
        .db
        .execute_batch("UPDATE log SET body=x'7b'; UPDATE snapshots SET state=x'7b';")
        .unwrap();
    assert!(db.read("a", None).is_err());
    assert!(db.take("s").is_err());
    assert!(db.save("s", owner, &snapshot(2)).is_err());
    assert_eq!(
        db.item("a", "i").unwrap(),
        Some(Item {
            input: input(),
            status: Status::Recorded(a, written())
        })
    );
}

#[test]
fn changed_witness_cannot_be_overwritten() {
    let (_dir, path, mut db) = fixture();
    prepared(&mut db);
    let witness = witness(&path);
    fs::write(&witness, [0; 32]).unwrap();
    assert!(db.claim("s", "a", None, &reference("e")).is_err());
    assert!(db.needs_review());
    assert_eq!(fs::read(witness).unwrap(), [0; 32]);
}

#[test]
fn earlier_item_has_one_attempt_even_across_turns() {
    let (_dir, _, mut db) = fixture();
    db.accept("a", "i", &input()).unwrap();
    let mut first = turn();
    first.proposal.effects.clear();
    db.commit(first).unwrap();
    let mut next = turn();
    next.input_id = "t".into();
    next.expected_rev = 1;
    next.source_pos = 2;
    next.proposal.timers.clear();
    next.proposal.messages.clear();
    next.proposal.effects[0].effect_id = "f".into();
    assert_eq!(
        db.commit_for(next.clone(), &[("f", "i")], |_| Ok(()))
            .unwrap(),
        Commit::Committed
    );
    assert!(db.commit(next.clone()).is_err());
    next.input_id = "later".into();
    next.expected_rev = 2;
    next.source_pos = 3;
    next.proposal.effects[0].effect_id = "another".into();
    db.accept("a", "later", &input()).unwrap();
    assert!(
        db.commit_for(next, &[("another", "i")], |_| Ok(()))
            .is_err()
    );
    assert!(db.claim("s", "a", Some("t"), &reference("f")).is_err());
    let a = db.claim("s", "a", None, &reference("f")).unwrap().0;
    assert_eq!(
        db.item("a", "i").unwrap().unwrap().status,
        Status::Possible(a)
    );
    assert_eq!(db.next("a", 12).unwrap().unwrap().0, "later");
}

#[test]
fn pending_limit_is_per_recipient() {
    let (_dir, _, db) = fixture();
    db.lock()
        .unwrap()
        .db
        .execute_batch(
            "WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<1024)
         INSERT INTO deliveries(recipient,input_id,payload,due_at_ms)
         SELECT 'a', 'row'||n,x'00',0 FROM ids;",
        )
        .unwrap();
    assert!(db.accept("a", "new", &input()).is_err());
    assert!(db.accept("b", "new", &input()).unwrap());
}

#[test]
fn position_and_turn_commit_together() -> anyhow::Result<()> {
    let (_dir, path, mut db) = fixture();
    db.accept("a", "i", &input())?;
    db.write_with(|tx| Ok(tx.execute_batch("CREATE TABLE positions(n INTEGER) STRICT;")?))?;
    db.write_with(|tx| Ok(tx.execute_batch("INSERT INTO positions VALUES(0);")?))?;
    let position = |db: &Journal| {
        db.read_with(|tx| Ok(tx.query_row("SELECT n FROM positions", [], |r| r.get::<_, u64>(0))?))
    };
    let mut stale = turn();
    stale.expected_rev = 1;
    assert_eq!(db.commit_with(stale, |_| panic!("stale"))?, Commit::Stale);
    assert!(
        db.commit_with(turn(), |tx| {
            tx.execute("UPDATE positions SET n=1", [])?;
            anyhow::bail!("cancel")
        })
        .is_err()
    );
    drop(db);
    let mut db = Journal::open(&path, &witness(&path))?;
    assert_eq!(position(&db)?, 0);
    assert_eq!(db.read("a", None)?, None);
    assert_eq!(
        db.commit_with(turn(), |tx| Ok(
            tx.execute_batch("UPDATE positions SET n=1")?
        ))?,
        Commit::Committed
    );
    assert_eq!(
        db.commit_with(turn(), |_| panic!("duplicate"))?,
        Commit::AlreadyApplied
    );
    assert_eq!(position(&db)?, 1);
    Ok(())
}

#[test]
fn callback_cannot_finish_a_partial_turn() {
    let (_dir, _, mut db) = fixture();
    db.accept("a", "i", &input()).unwrap();
    for statement in ["COMMIT", "DELETE FROM log", "UPDATE home SET blocked=0"] {
        assert!(
            db.commit_with(turn(), |tx| {
                let _ = tx.execute_batch(statement);
                Ok(())
            })
            .is_err()
        );
        assert!(db.read("a", None).unwrap().is_none());
    }
    assert!(
        db.read_with(|tx| Ok(tx.execute_batch("CREATE TABLE extra(k)")?))
            .is_err()
    );
}

#[test]
fn recorded_interface() {
    let mut api = Vec::new();
    for file in fs::read_dir("src").unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_none_or(|ext| ext != "rs") || path.ends_with("tests.rs") {
            continue;
        }
        let source = fs::read_to_string(path).unwrap();
        let mut lines = source.lines().map(str::trim);
        while let Some(line) = lines.next() {
            let mut entry = line.to_owned();
            if line.starts_with("pub fn ")
                || (line.starts_with("impl ") && line.ends_with(" for Journal {"))
            {
                while !entry.ends_with('{') {
                    entry.push(' ');
                    entry.push_str(lines.next().unwrap());
                }
                entry = entry.trim_end_matches('{').trim_end().into();
            } else if line.starts_with("pub struct Journal(") {
                entry = "pub struct Journal".into();
            } else if line.starts_with("pub enum ") || line.starts_with("pub struct ") {
                while !entry.ends_with('}') {
                    entry.push(' ');
                    entry.push_str(lines.next().unwrap());
                }
            } else if !line.starts_with("pub ") {
                continue;
            }
            api.push(entry);
        }
    }
    api.sort();
    assert_eq!(api.join("\n"), include_str!("../api.txt").trim_end());
}

#[test]
fn command_requires_explicit_acceptance() {
    let (_dir, _, mut db) = fixture();
    let mut t = turn();
    assert!(
        db.command_with(t.clone(), &input(), |_| panic!("missing"))
            .is_err()
    );
    t.proposal.answer = Some(decode(br#"{"tag":"not_accepted","reason":"full"}"#).unwrap());
    assert!(
        db.command_with(t.clone(), &input(), |_| panic!("refused"))
            .is_err()
    );
    assert!(db.commit(t.clone()).is_err());
    assert!(db.item("a", "i").unwrap().is_none());
    t.proposal.answer = Some(decode(br#"{"tag":"accepted"}"#).unwrap());
    assert!(
        db.command_with(t.clone(), &input(), |_| anyhow::bail!("cancel"))
            .is_err()
    );
    assert!(db.item("a", "i").unwrap().is_none());
    assert_eq!(
        db.command_with(t.clone(), &input(), |_| Ok(())).unwrap(),
        Commit::Committed
    );
    assert_eq!(db.item("a", "i").unwrap().unwrap().input, input());
    assert_eq!(
        db.command_with(t.clone(), &input(), |_| panic!("duplicate"))
            .unwrap(),
        Commit::AlreadyApplied
    );
    let different = Input::Message(Message {
        tag: MessageTag::Message,
        payload: "other".into(),
    });
    assert!(
        db.command_with(t, &different, |_| panic!("changed"))
            .is_err()
    );
}

#[test]
fn one_destination_keeps_its_scope() {
    let (_dir, _, mut db) = fixture();
    prepared(&mut db);
    claim(&db);
    let mut t = turn();
    t.input_id = "t".into();
    t.source_pos = 2;
    t.expected_rev = 1;
    t.proposal.effects[0].effect_id = "f".into();
    t.proposal.timers.clear();
    t.proposal.messages.clear();
    db.commit(t).unwrap();
    assert!(db.claim("z", "a", None, &reference("f")).is_err());
    assert_eq!(
        db.claim("s", "a", None, &reference("f")).unwrap().0.number,
        2
    );
}

#[test]
fn paired_command_does_not_publish_an_effect_without_the_other_actor() {
    let (_dir, _, mut db) = fixture();
    let mut effect = turn();
    effect.proposal.answer = Some(decode(br#"{"tag":"accepted"}"#).unwrap());
    effect.proposal.messages.clear();
    effect.proposal.timers.clear();
    let mut removal = effect.clone();
    removal.actor = "b".into();
    removal.proposal.effects.clear();
    let mut stale = removal.clone();
    stale.expected_rev = 1;
    stale.source_pos = 2;
    let body = input();
    let first = (effect, &body);
    let second = (removal, &body);
    assert!(
        db.command_pair_with(first.clone(), (stale, &body), |_| panic!("stale"))
            .is_err()
    );
    assert!(db.item("a", "i").unwrap().is_none());
    assert!(
        db.command_pair_with(first.clone(), second.clone(), |_| anyhow::bail!(
            "target changed"
        ))
        .is_err()
    );
    for actor in ["a", "b"] {
        assert!(db.item(actor, "i").unwrap().is_none());
    }
    assert_eq!(
        db.command_pair_with(first, second, |_| Ok(())).unwrap(),
        Commit::Committed
    );
    for actor in ["a", "b"] {
        assert_eq!(db.item(actor, "i").unwrap().unwrap().input, body);
    }
}

/// An End between the last look and the first byte would be accepted and not
/// seen. It waits for the hold that came with the look.
#[test]
fn nothing_is_committed_between_a_last_look_and_what_follows_it() {
    let dir = tempfile::tempdir().unwrap();
    let db = Journal::create(&dir.path().join("db"), &dir.path().join("witness")).unwrap();
    db.write_with(|tx| Ok(tx.execute_batch("CREATE TABLE ends(id)")?))
        .unwrap();
    let count = |tx: &rusqlite::Transaction<'_>| {
        Ok(tx.query_row("SELECT count(*) FROM ends", [], |r| r.get::<_, u64>(0))?)
    };
    let (seen, still) = db.still_with(count).unwrap();
    assert_eq!(seen, 0);
    let other = db.clone();
    let end = tasks::thread(move || {
        other.write_with(|tx| Ok(tx.execute("INSERT INTO ends VALUES(1)", [])?))
    });
    while db.0.line.waiting() == 0 {
        std::thread::yield_now();
    }
    assert_eq!(db.read_with(count).unwrap(), 0);
    drop(still);
    end.join().unwrap().unwrap();
    assert_eq!(db.still_with(count).unwrap().0, 1);
}

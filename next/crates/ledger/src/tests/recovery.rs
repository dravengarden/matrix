use super::*;
use crate::Cause;

#[test]
fn result_is_atomic_and_unique() {
    let (_dir, path, mut db) = fixture();
    prepared(&mut db);
    let a = claim(&db);
    db.settle("s", &a, &written()).unwrap();
    db.settle("s", &a, &written()).unwrap();
    drop(db);
    let db = Journal::open(&path, &witness(&path)).unwrap();
    let page = db.items("a", 0, 10).unwrap();
    assert_eq!(
        page.iter()
            .filter(|x| matches!(x.item.input, Input::EffectResult(_)))
            .count(),
        1
    );
    assert_eq!(db.next("a", 0).unwrap().unwrap().0, "result:written:e");
}

#[test]
fn restored_directory_requires_recorded_release() {
    let (dir, path, mut db) = fixture();
    let before = State {
        handover: 1,
        steps: vec![account_authority::Step::Enabled],
        run: 2,
        owner: account_authority::Owner::New,
        looping: false,
        strangers: false,
        crashes: vec![account_authority::Stamp {
            run: 2,
            boot: None,
            up_ms: 17,
        }],
        ..State::default()
    };
    let owner = db.take("s").unwrap().owner;
    db.save("s", owner, &before.write().unwrap()).unwrap();
    prepared(&mut db);
    drop(db);
    let saved = dir.path().join("copy");
    fs::create_dir(&saved).unwrap();
    for f in fs::read_dir(&path).unwrap() {
        let f = f.unwrap();
        fs::copy(f.path(), saved.join(f.file_name())).unwrap();
    }
    let db = Journal::open(&path, &witness(&path)).unwrap();
    let a = claim(&db);
    db.settle("s", &a, &written()).unwrap();
    drop(db);
    fs::rename(&path, dir.path().join("latest")).unwrap();
    fs::rename(saved, &path).unwrap();
    assert!(Journal::open(&path, &path.join("stamp")).is_err());
    let db = Journal::open(&path, &witness(&path)).unwrap();
    assert!(db.needs_review());
    assert!(db.unclaimed(0, 1).is_err());
    db.release("reviewer", 10).unwrap();
    assert!(!db.needs_review());
    drop(db);
    let mut db = Journal::open(&path, &witness(&path)).unwrap();
    assert!(!db.needs_review());
    assert!(db.claim("s", "a", None, &reference("e")).is_err());
    assert!(db.unclaimed(0, 1).unwrap().is_empty());
    assert_eq!(db.older("s").unwrap(), Some(10));
    let taken = db.take("s").unwrap();
    assert!(taken.owner > owner);
    assert!(!db.while_owned("s", taken.owner, &mut || panic!("not recovered")));
    let state = State::read(&taken.state.unwrap()).unwrap();
    assert!(db.save("s", taken.owner, &state.write().unwrap()).is_err());
    assert_eq!(state.crashes, before.crashes);
    assert_eq!(state.owner, account_authority::Owner::Unknown);
    assert!(state.looping && state.strangers && state.used.spent);
    assert_eq!(
        db.read_with(
            |tx| Ok(tx.query_row("SELECT reviewer FROM reviews", [], |r| r
                .get::<_, String>(0))?)
        )
        .unwrap(),
        "reviewer"
    );
    let mut next = turn();
    next.actor = "new".into();
    next.proposal.messages.clear();
    next.proposal.effects[0].effect_id = "new".into();
    db.accept("new", "i", &input()).unwrap();
    db.commit(next).unwrap();
    assert_eq!(
        db.claim("s", "new", None, &reference("new"))
            .unwrap()
            .0
            .number,
        11
    );
}

#[test]
fn an_unreadable_effect_hides_no_other_one() {
    let (_dir, path, mut db) = fixture();
    prepared(&mut db);
    let mut t = turn();
    t.input_id = "t".into();
    t.expected_rev = 1;
    t.source_pos = 2;
    t.proposal.messages.clear();
    t.proposal.timers.clear();
    t.proposal.effects[0].effect_id = "f".into();
    db.commit(t).unwrap();
    drop(db);
    let raw = rusqlite::Connection::open(path.join("ledger.sqlite")).unwrap();
    raw.execute(
        "UPDATE effects SET payload=CAST('x' AS BLOB) WHERE effect_id='e'",
        [],
    )
    .unwrap();
    drop(raw);
    let db = Journal::open(&path, &witness(&path)).unwrap();
    let page = db.unclaimed(0, 9).unwrap();
    let kinds: Vec<_> = page
        .iter()
        .map(|p| (p.effect.effect_id.as_str(), p.effect.kind.as_str()))
        .collect();
    assert_eq!(kinds[0], ("e", "unreadable"));
    assert!(kinds[1].0 == "f" && kinds[1].1 != "unreadable");
}

#[test]
fn restart_pages_include_earlier_effects() {
    let (_dir, path, mut db) = fixture();
    prepared(&mut db);
    let mut t = turn();
    t.input_id = "t".into();
    t.expected_rev = 1;
    t.source_pos = 2;
    t.proposal.messages.clear();
    t.proposal.timers.clear();
    t.proposal.effects[0].effect_id = "f".into();
    db.commit(t).unwrap();
    drop(db);
    let db = Journal::open(&path, &witness(&path)).unwrap();
    let first = db.unclaimed(0, 1).unwrap();
    assert_eq!(first[0].effect.effect_id, "e");
    assert_eq!(first[0].revision, 1);
    assert_eq!(
        db.unclaimed(first[0].cursor, 1).unwrap()[0]
            .effect
            .effect_id,
        "f"
    );
    assert_eq!(db.due(0, "", 1).unwrap(), ["b"]);
    assert!(db.due(0, "b", 1).unwrap().is_empty());
    assert_eq!(db.items("a", 0, 1).unwrap()[0].input_id, "i");
    let a = claim(&db);
    assert_eq!(db.unclaimed(0, 10).unwrap().len(), 1);
    assert_eq!(db.unresolved(0, 1).unwrap()[0].attempt, a);
    drop(db);
    let db = Journal::open(&path, &witness(&path)).unwrap();
    assert_eq!(db.unresolved(0, 1).unwrap()[0].outcome, Some(unknown()));
    assert_eq!(db.next("a", 0).unwrap().unwrap().0, "result:unknown:e");
    db.settle("s", &a, &written()).unwrap();
    assert!(db.unresolved(0, 1).unwrap().is_empty());
    assert!(db.items("a", 0, 129).is_err());
}

#[test]
fn held_input_keeps_evidence_and_does_not_starve_others() {
    let (_dir, path, mut db) = fixture();
    db.accept("a", "i", &input()).unwrap();
    db.accept("a", "j", &input()).unwrap();
    for left in [2, 1, 0] {
        db.set_aside("a", "i", 0, Cause::NotEvaluated, "busy", None)
            .unwrap();
        assert_eq!(
            db.next("a", 0).unwrap().unwrap().0,
            if left == 0 { "j" } else { "i" }
        );
    }
    assert_eq!(
        db.item("a", "i").unwrap().unwrap().status,
        Status::Held("busy".into())
    );
    assert!(db.commit(turn()).is_err());
    db.resume("a", "i").unwrap();
    db.commit(turn()).unwrap();
    let a = claim(&db);
    db.settle("s", &a, &written()).unwrap();
    db.set_aside(
        "a",
        "result:written:e",
        1,
        Cause::AnswerRefused,
        &"🌐".repeat(400),
        Some(b"raw"),
    )
    .unwrap();
    drop(db);
    let db = Journal::open(&path, &witness(&path)).unwrap();
    let page = db.items("a", 0, 10).unwrap();
    let blocked = page.iter().find(|e| e.blocks).unwrap();
    assert_eq!(blocked.reason.as_ref().unwrap().len(), 1024);
    assert_eq!(blocked.raw.as_deref(), Some(b"raw".as_slice()));
    assert!(db.next("a", 99).unwrap().is_none());
    assert_eq!(db.due(99, "", 10).unwrap(), ["b"]);
    db.resume("a", "result:written:e").unwrap();
    assert!(db.next("a", 99).unwrap().is_some());
    assert!(db.claim("s", "a", None, &reference("e")).is_err());
}

#[test]
fn consumed_input_and_refusal_are_visible() {
    let (_dir, _, mut db) = fixture();
    let mut missing = turn();
    missing.proposal.effects.clear();
    assert!(db.commit(missing).is_err());
    db.accept("a", "i", &input()).unwrap();
    let mut refused = turn();
    refused.proposal.messages.clear();
    refused.proposal.timers.clear();
    refused.proposal.effects.clear();
    let answer: CommandAnswer = decode(br#"{"tag":"not_accepted","reason":"full"}"#).unwrap();
    refused.proposal.answer = Some(answer.clone());
    db.commit(refused).unwrap();
    assert_eq!(
        db.item("a", "i").unwrap().unwrap().status,
        Status::Evaluated(Some(answer))
    );
    assert!(db.next("a", 0).unwrap().is_none());
}

#[test]
fn held_reason_is_nonblank_after_reopen() {
    let (_dir, path, db) = fixture();
    db.accept("a", "i", &input()).unwrap();
    db.set_aside("a", "i", 0, Cause::Failed, "   ", None)
        .unwrap();
    drop(db);
    let db = Journal::open(&path, &witness(&path)).unwrap();
    let page = db.items("a", 0, 1).unwrap();
    assert_eq!(page[0].reason.as_deref(), Some("evaluation unavailable"));
    assert_eq!(
        page[0].item.status,
        Status::Held("evaluation unavailable".into())
    );
    assert!(db.next("a", 0).unwrap().is_none());
}

#[test]
fn release_keeps_unknown_and_its_single_result() {
    let (_dir, path, mut db) = fixture();
    prepared(&mut db);
    let attempt = db.claim("s", "a", None, &reference("e")).unwrap().0;
    drop(db);
    fs::remove_file(witness(&path)).unwrap();
    let db = Journal::open(&path, &witness(&path)).unwrap();
    assert!(db.needs_review());
    assert!(db.release("reviewer", 0).is_err());
    assert!(db.needs_review());
    db.release("reviewer", attempt.number).unwrap();
    drop(db);

    let db = Journal::open(&path, &witness(&path)).unwrap();
    assert!(!db.needs_review());
    assert_eq!(
        db.item("a", "i").unwrap().unwrap().status,
        Status::Recorded(attempt.clone(), unknown())
    );
    assert!(db.claim("s", "a", None, &reference("e")).is_err());
    assert!(db.unclaimed(0, 1).unwrap().is_empty());
    let open = db.unresolved(0, 2).unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].attempt, attempt);
    assert_eq!(open[0].outcome, Some(unknown()));
    let results = db
        .items("a", 0, 10)
        .unwrap()
        .into_iter()
        .filter_map(|entry| match entry.item.input {
            Input::EffectResult(result) => Some((result.attempt_id, result.outcome)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(results, [(attempt.attempt_id, unknown())]);
}

#[test]
fn take_waits_for_poll_and_excludes_other_processes() {
    let (_dir, path, db) = fixture();
    let old = db.take("s").unwrap().owner;
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "tests::child"])
        .env("TEST_JOURNAL", &path)
        .env("TEST_OP", "exclude")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let (started, wait) = std::sync::mpsc::channel();
    let (done, result) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let other = db.clone();
        assert!(db.while_owned("s", old, &mut || {
            let db = other.clone();
            let started = started.clone();
            let done = done.clone();
            scope.spawn(move || {
                started.send(()).unwrap();
                done.send(db.take("s").unwrap().owner).unwrap();
            });
            wait.recv().unwrap();
            assert!(matches!(
                clock::recv_timeout(&result, std::time::Duration::from_millis(30)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ));
        }));
    });
    let current = result.recv().unwrap();
    assert!(current > old);
    let _busy = db.lock().unwrap();
    let mut calls = 0;
    assert!(db.while_owned("s", current, &mut || calls += 1));
    assert_eq!(calls, 1);
}

#[test]
fn mismatch_revokes_current_poll_rights() {
    let (_dir, path, db) = fixture();
    let owner = db.take("s").unwrap().owner;
    fs::remove_file(witness(&path)).unwrap();
    assert!(db.save("s", owner, &snapshot(1)).is_err());
    assert!(!db.while_owned("s", owner, &mut || panic!("closed")));
}

#[test]
fn missing_owner_counter_never_restarts_numbering() {
    let (_dir, path, db) = fixture();
    db.take("s").unwrap();
    drop(db);
    let stamp = witness(&path);
    let counter = stamp.with_extension("lock");
    fs::remove_file(&counter).unwrap();
    assert!(Journal::open(&path, &stamp).is_err());
    assert!(!counter.exists());
}

#[test]
fn releasing_the_same_image_twice_changes_the_review_generation() {
    let (dir, path, db) = fixture();
    drop(db);
    let saved = dir.path().join("saved");
    fs::copy(path.join("ledger.sqlite"), &saved).unwrap();
    rusqlite::Connection::open(&saved)
        .unwrap()
        .execute("UPDATE home SET blocked=1", [])
        .unwrap();
    let release = || {
        fs::copy(&saved, path.join("ledger.sqlite")).unwrap();
        let db = Journal::open(&path, &witness(&path)).unwrap();
        assert!(db.needs_review());
        db.release("reviewer", 10).unwrap();
        db.read_with(|tx| {
            Ok(tx.query_row("SELECT generation FROM reviews", [], |r| {
                r.get::<_, Vec<u8>>(0)
            })?)
        })
        .unwrap()
    };
    let db = Journal::open(&path, &witness(&path)).unwrap();
    db.take("s").unwrap();
    drop(db);
    assert_ne!(release(), release());
}

#[test]
fn a_sweep_holds_only_effects_without_a_reservation() {
    let (_dir, path, mut db) = fixture();
    let open = |db: &Journal| {
        // Only the writer's connection has it.
        db.lock()
            .unwrap()
            .db
            .query_row("SELECT count(*) FROM unclaimed_effects", [], |r| {
                r.get::<_, u32>(0)
            })
            .unwrap()
    };
    assert_eq!(open(&db), 0);
    // A watcher replaces its own triggers when it begins.
    db.watch(|_| String::new(), None).unwrap();
    prepared(&mut db);
    assert_eq!(open(&db), 1);
    assert_eq!(db.unclaimed(0, 9).unwrap().len(), 1);
    drop(db);
    let db = Journal::open(&path, &witness(&path)).unwrap();
    assert_eq!(open(&db), 1);
    let a = claim(&db);
    assert_eq!(open(&db), 0);
    db.settle("s", &a, &written()).unwrap();
    drop(db);
    assert_eq!(open(&Journal::open(&path, &witness(&path)).unwrap()), 0);
}

#[test]
fn troubled_finds_what_a_walk_through_all_inputs_finds() {
    let (_dir, _, mut db) = fixture();
    prepared(&mut db);
    for (name, critical) in [("one", false), ("two", false), ("three", true)] {
        let sent = if critical {
            Input::WorkerEvent(WorkerEvent {
                tag: WorkerEventTag::WorkerEvent,
                payload: "{}".into(),
            })
        } else {
            input()
        };
        db.accept("a", name, &sent).unwrap();
        if name != "one" {
            db.set_aside("a", name, 1, Cause::Failed, "review required", None)
                .unwrap();
        }
        let walk: Vec<_> = db
            .items("a", 0, 128)
            .unwrap()
            .into_iter()
            .filter(|x| x.blocks || x.reason.is_some())
            .map(|x| (x.cursor, x.input_id, x.blocks))
            .collect();
        let found: Vec<_> = db
            .troubled("a")
            .unwrap()
            .into_iter()
            .map(|x| (x.cursor, x.input_id, x.blocks))
            .collect();
        assert_eq!(found, walk);
        assert_eq!(db.holds("a").unwrap(), critical);
    }
    assert_eq!(db.troubled("a").unwrap().len(), 2);
    assert!(!db.holds("b").unwrap());
}

/// The backup of this ledger in an empty directory, with no witness beside it.
fn copied(dir: &TempDir, db: &Journal, name: &str) -> std::path::PathBuf {
    let path = dir.path().join(name).join("journal");
    fs::create_dir_all(&path).unwrap();
    let copies = dir.path().join(format!("{name}-copies"));
    fs::create_dir(&copies).unwrap();
    fs::copy(db.backup(&copies).unwrap(), path.join("ledger.sqlite")).unwrap();
    path
}

#[test]
fn a_release_is_above_every_number_of_the_copy() {
    let (dir, _, db) = fixture();
    let owner = db.take("s").unwrap().owner;
    let state = State {
        handover: 30,
        floor: 30,
        lost: 20,
        next_hold: 45,
        logins: [(
            "m".to_owned(),
            account_authority::SignedIn {
                generation: 41,
                usable: false,
            },
        )]
        .into(),
        ..State::default()
    };
    db.save("s", owner, &state.write().unwrap()).unwrap();
    let path = copied(&dir, &db, "second");
    let db = Journal::restore(&path, &witness(&path)).unwrap();
    assert_eq!(db.highest().unwrap(), 44);
    assert!(db.release("reviewer", 40).is_err());
    db.release("reviewer", 1000).unwrap();
    // The lost numbers up to this review are the only trace in the next copy.
    let path = copied(&dir, &db, "third");
    let db = Journal::restore(&path, &witness(&path)).unwrap();
    assert_eq!(db.highest().unwrap(), 1000);
    assert!(db.release("reviewer", 999).is_err());
    db.release("reviewer", 2000).unwrap();
}

#[test]
fn a_refused_closing_leaves_the_copy_blocked() {
    let (dir, _, db) = fixture();
    db.write_with(|tx| {
        Ok(tx.execute_batch("CREATE TABLE mine(n INTEGER); INSERT INTO mine VALUES(1)")?)
    })
    .unwrap();
    let path = copied(&dir, &db, "second");
    let db = Journal::restore(&path, &witness(&path)).unwrap();
    let left = |db: &Journal| {
        db.read_with(
            |tx| Ok(tx.query_row("SELECT count(*) FROM mine", [], |r| r.get::<_, u64>(0))?),
        )
        .unwrap()
    };
    let refused = db.release_with("reviewer", 10, |tx| {
        tx.execute("DELETE FROM mine", [])?;
        anyhow::bail!("unknown")
    });
    assert!(refused.is_err() && db.needs_review());
    assert_eq!(left(&db), 1);
    // Rows of the journal are not the callback's.
    assert!(
        db.release_with("reviewer", 10, |tx| Ok(
            tx.execute_batch("UPDATE effects SET held=0")?
        ))
        .is_err()
    );
    assert!(db.needs_review());
    db.release_with("reviewer", 10, |tx| {
        Ok(tx.execute_batch("DELETE FROM mine")?)
    })
    .unwrap();
    assert_eq!(left(&db), 0);
    assert!(!db.needs_review());
}

#[test]
fn a_damaged_page_is_refused_before_anything_is_written() {
    let (dir, _, db) = fixture();
    db.write_with(|tx| {
        Ok(tx.execute_batch(
            "CREATE TABLE old(n INTEGER PRIMARY KEY,body BLOB);
             WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM c WHERE n<400)
             INSERT INTO old SELECT n,zeroblob(900) FROM c",
        )?)
    })
    .unwrap();
    let path = copied(&dir, &db, "second");
    let file = path.join("ledger.sqlite");
    let good = fs::read(&file).unwrap();
    // The header of a page of history that no opening reads.
    let mut bad = good.clone();
    let at = bad.len() - 2 * 4096;
    bad[at..at + 64].fill(0xff);
    fs::write(&file, bad).unwrap();
    assert!(Journal::restore(&path, &witness(&path)).is_err());
    assert!(!witness(&path).with_extension("lock").exists());
    fs::write(&file, good).unwrap();
    assert!(
        Journal::restore(&path, &witness(&path))
            .unwrap()
            .needs_review()
    );
}

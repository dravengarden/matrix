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
        rev: 1,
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
    db.save("s", 0, &serde_json::to_vec(&before).unwrap())
        .unwrap();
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
    let state = State::read(&db.load("s").unwrap().unwrap()).unwrap();
    assert_eq!(state.rev, before.rev + 1);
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

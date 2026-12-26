use super::*;
use crate::session_commits::Writer;
use crate::transcript::position::Position;
use ingest::{Completion, Event, Input, Refusal, partition};
use operations::Answer;
use serde_json::json;

fn release(version: &str) -> Release {
    Release {
        version: Some(version.into()),
        digest: Some(format!("digest-{version}")),
        behavior: Some(json!({"extra": [1, null, {"mode":"original"}]})),
    }
}

fn target() -> Target<'static> {
    Target {
        version: "new",
        digest: "digest-new",
    }
}

fn placement() -> Placement {
    Placement {
        machine: "node".into(),
        provider: "provider".into(),
        account: Account::Named("named".into()),
        execution: Some(json!({"site":"one"})),
    }
}

fn initial(id: &str) -> Snapshot {
    let mut retired = placement();
    retired.machine = "former".into();
    let old = Native {
        id: "released".into(),
        agent_no: 1,
        created_at_ms: 1,
        released_at_ms: Some(2),
        cleared_at_ms: Some(3),
    };
    Snapshot {
        identity: Identity {
            session: id.into(),
            incarnation: 3,
            owner: "owner".into(),
        },
        stored: Stored {
            revision: 10,
            binding: Binding {
                agent_no: 2,
                release: release("old"),
                auth_generation: Some(4),
                execution: placement().execution,
                cwd: "/work".into(),
                native_id: Some("live".into()),
                colocated_failure: Some(Value::Null),
                colocated_request: Some("request".into()),
                cleared_natives: Some(json!(["discarded"])),
                reload_rollback: None,
                auth_recovery: Some(json!({"opaque":true})),
                update_when_idle: Some(Value::Null),
                mcp: Some(json!({"revision":9, "value": [false]})),
            },
        },
        agents: BTreeMap::from([
            (
                1,
                Agent {
                    placement: retired,
                    retired_root: Some("retired".into()),
                },
            ),
            (
                2,
                Agent {
                    placement: placement(),
                    retired_root: None,
                },
            ),
        ]),
        natives: BTreeMap::from([(old.id.clone(), old)]),
        workers: Workers::default(),
        starts: BTreeMap::new(),
        history: BTreeMap::new(),
        last: None,
        ingest: ingest::Journal::default(),
    }
}

fn gate(s: &Snapshot) -> Gate {
    Gate {
        identity: s.identity.clone(),
        placement: placement(),
        agent: 2,
        login: Login::Generation(Some(4)),
        allowed: true,
    }
}

fn connection(epoch: &str) -> Connection {
    Connection {
        epoch: epoch.into(),
        placement: placement(),
        admitted: false,
        launch: Launch {
            agent_no: 2,
            cwd: "/work".into(),
            version: release("old").version,
            digest: release("old").digest,
            login: Login::Generation(Some(4)),
        },
    }
}

fn connected(id: &str) -> Snapshot {
    let s = initial(id);
    let (s, seen) = s.reconnect(&gate(&s), &[connection("worker")], 4).unwrap();
    assert_eq!(seen, Seen::Current);
    s
}

fn operation<'a>(s: &Snapshot, id: &'a str, change: Change<'a>) -> Operation<'a> {
    Operation {
        id,
        read: s.stored.revision,
        change,
    }
}

fn rollback(id: &str) -> Value {
    json!({
        "operation_id":id, "phase":"before_stop_attempt",
        "target_version":"new", "target_digest":"digest-new", "unknown": {"keep": true}
    })
}

fn reload<'a>(s: &Snapshot, id: &'a str) -> Operation<'a> {
    operation(
        s,
        id,
        Change::Reload {
            release: release("new"),
            login: gate(s).login,
            rollback: Some(rollback(id)),
        },
    )
}

fn stop<'a>(s: &Snapshot, id: &'a str, reload: &'a str, command: &str) -> Operation<'a> {
    let mut record = rollback(reload);
    record["phase"] = "stop_attempted".into();
    record["stop_command_id"] = command.into();
    operation(
        s,
        id,
        Change::StopAttempted {
            operation: reload,
            target: target(),
            rollback: record,
        },
    )
}

fn undo(s: &Snapshot) -> Operation<'static> {
    operation(
        s,
        "undo-one",
        Change::Undo {
            release: release("old"),
            target: target(),
            login: gate(s).login,
        },
    )
}

fn done(s: &Snapshot, op: &Operation<'_>) -> (Snapshot, Answer) {
    let (next, answer) = s.propose(&gate(s), op, 12).unwrap();
    assert!(!answer.duplicate);
    assert_eq!(
        answer.outcome,
        Operated::Done(Box::new(next.stored.clone()))
    );
    assert_eq!(next.stored.revision, s.stored.revision + 1);
    (next, answer)
}

fn clear(s: &Snapshot) -> Snapshot {
    let op = operation(
        s,
        "clear",
        Change::Clear {
            discarded: json!(["discarded", "live"]),
        },
    );
    done(s, &op).0
}

#[test]
fn state_late_undo_after_same_target() {
    let start = connected("one");
    let op = reload(&start, "first");
    let (first, first_answer) = done(&start, &op);
    let attempt = stop(&first, "marker", "first", "command");
    let (stopping, marker) = done(&first, &attempt);
    let (after_undo, late) = done(&stopping, &undo(&stopping));
    let (second, _) = done(&after_undo, &reload(&after_undo, "second"));
    // A committed finish consumed the rollback record. Its absence
    // says nothing about which operation won.
    let mut latest = second;
    latest.stored.binding.reload_rollback = None;
    latest.stored.revision += 1;
    let latest = latest.returned(true).unwrap();
    let view = latest.reconcile(&late).unwrap();
    assert_eq!(view.binding.release, release("new"));
    assert_eq!(view, &latest.stored);
    assert_eq!(latest.reconcile(&first_answer), Some(view));
    assert_eq!(latest.reconcile(&marker), Some(view));
    assert_eq!(latest.workers.get("worker"), Some(Epoch::Outdated));

    for (request, original) in [(&op, first_answer), (&attempt, marker)] {
        let (unchanged, answer) = latest.propose(&gate(&latest), request, 99).unwrap();
        assert!(answer.duplicate);
        assert_eq!(answer.outcome, original.outcome);
        assert_eq!(unchanged, latest);
    }
    let mut changed = op.clone();
    changed.change = Change::Native(Some("changed".into()));
    assert_eq!(
        latest.propose(&gate(&latest), &changed, 99),
        Err(Fence::Moved)
    );
    let mut unknown = late.clone();
    unknown.id = "missing".into();
    assert!(latest.reconcile(&unknown).is_none());
    let mut contradicted = late;
    contradicted.outcome = Operated::Refused;
    assert!(latest.reconcile(&contradicted).is_none());
}

#[test]
fn state_undo_then_second_login_refusal() {
    let start = connected("one");
    let (first, _) = done(&start, &reload(&start, "first"));
    let pending = reload(&first, "second");
    let (mut committed, late) = done(&first, &undo(&first));
    // The second request was prepared against the view before undo.
    // The account generation has changed by the time the writer decides.
    let mut changed = gate(&committed);
    changed.login = Login::Generation(Some(5));
    let (refused, reply) = committed.propose(&changed, &pending, 21).unwrap();
    assert_eq!(reply.outcome, Operated::Fenced(Fence::Moved));
    assert_eq!(
        refused.reconcile(&reply).unwrap().binding.release,
        release("old")
    );
    assert_eq!(
        refused.reconcile(&late).unwrap().binding.release,
        release("old")
    );
    assert_eq!(refused.workers.current(), Some("worker"));
    assert!(refused.stored.binding.reload_rollback.is_none());

    let repeated = refused.propose(&gate(&refused), &pending, 22).unwrap();
    assert!(repeated.1.duplicate);
    assert_eq!(repeated.1.outcome, reply.outcome);
    assert_eq!(repeated.0, refused);
    let (next, stale) = committed.propose(&gate(&committed), &pending, 23).unwrap();
    assert_eq!(stale.outcome, Operated::Stale);
    assert_eq!(next.stored, committed.stored);
    committed.stored.binding.auth_generation = Some(5);
    committed.stored.revision += 1;
    let mut prepared = pending;
    prepared.read = committed.stored.revision;
    let (_, answer) = committed.propose(&changed, &prepared, 24).unwrap();
    assert_eq!(answer.outcome, Operated::Refused);
}

#[test]
fn state_reconnect_and_clear_keep_one_epoch() {
    let s = connected("one");
    let other = connection("another");
    for pair in [
        [connection("worker"), other.clone()],
        [other.clone(), connection("worker")],
    ] {
        assert_eq!(s.reconnect(&gate(&s), &pair, 7), Err(Fence::OtherWorker));
    }
    let (second, seen) = s.reconnect(&gate(&s), &[other.clone(), other], 7).unwrap();
    assert!(seen.takes_prompts());
    let cleared = clear(&second);
    let restored = cleared.returned(true).unwrap().returned(true).unwrap();
    assert_eq!(restored, cleared);
    assert_eq!(restored.workers.current(), None);
    assert_eq!(restored.workers.get("worker"), Some(Epoch::Ended));
    assert_eq!(restored.workers.get("another"), Some(Epoch::Cleared));
    assert_eq!(restored.starts["worker"].changed_at_ms, 7);
    assert_eq!(restored.starts["another"].changed_at_ms, 12);
    assert!(restored.returned(false).is_none());
    for (epoch, expected) in [("worker", Seen::Held), ("another", Seen::Replaceable)] {
        let (same, result) = restored
            .reconnect(&gate(&restored), &[connection(epoch)], 18)
            .unwrap();
        assert_eq!(result, expected);
        assert!(!result.takes_prompts());
        assert!(!result.output_counts());
        assert!(!result.replaced_by(false));
        assert_eq!(same, restored);
    }
    let mut next = connection("third");
    assert_eq!(
        restored.reconnect(&gate(&restored), std::slice::from_ref(&next), 19),
        Err(Fence::Worker(Seen::Replaceable))
    );
    next.admitted = true;
    let (new, seen) = restored.reconnect(&gate(&restored), &[next], 19).unwrap();
    assert_eq!(seen, Seen::Current);
    assert_eq!(new.workers.current(), Some("third"));
    assert_eq!(new.workers.get("another"), Some(Epoch::Ended));
    assert_eq!(
        new.workers
            .iter()
            .filter(|(_, e)| *e == Epoch::Current)
            .count(),
        1
    );
    assert_eq!(new.natives["live"].cleared_at_ms, Some(12));
}

fn event(epoch: &str, n: u64) -> Event {
    Event {
        position: Position {
            worker_epoch: epoch.into(),
            durable: n,
        },
        transcript: json!({"seq":n}),
        observed: json!({"options": ["one"]}),
        usage: json!({"amount":n}),
        inbox: vec![json!({"event":n})],
        completion: Some(Completion {
            context: 1,
            message: format!("m{n}"),
            value: json!({"finished":true}),
        }),
    }
}

fn input(s: &Snapshot) -> Input {
    Input {
        gate: gate(s),
        read: s.stored.revision,
        report: Some(Report {
            writer: Writer {
                part: 1,
                owner: 1,
                tracks_natives: true,
            },
            epoch: "worker".into(),
            launch: None,
            native: Some("used".into()),
        }),
        events: vec![event("worker", 1), event("worker", 2)],
    }
}

#[test]
fn state_report_ack_needs_commit() {
    let mut checked = BTreeMap::new();
    let mut batch = BTreeMap::new();
    for id in [
        "missing", "mixed", "late", "retired", "valid", "stale", "cleared",
    ] {
        let mut state = connected(id);
        let mut report = input(&state);
        match id {
            "missing" => report.report = None,
            "mixed" => report.events[1].position.worker_epoch = "other".into(),
            "retired" => report.report.as_mut().unwrap().native = Some("retired".into()),
            "stale" => report.read -= 1,
            "cleared" => {
                state = clear(&state);
                report.read = state.stored.revision;
            }
            _ => {}
        }
        checked.insert(id.to_owned(), state);
        batch.insert(id.to_owned(), report);
    }
    let decisions = partition(&checked, batch.clone(), 20);
    assert_eq!(decisions.len(), 7);
    assert_eq!(
        decisions["missing"].as_ref().unwrap_err(),
        &Refusal::Missing
    );
    assert_eq!(
        decisions["mixed"].as_ref().unwrap_err(),
        &Refusal::Fenced(Fence::OtherWorker)
    );
    assert_eq!(decisions["stale"].as_ref().unwrap_err(), &Refusal::Changed);
    assert_eq!(
        decisions["retired"].as_ref().unwrap_err(),
        &Refusal::Fenced(Fence::Discarded)
    );
    assert_eq!(
        decisions["cleared"].as_ref().unwrap_err(),
        &Refusal::Fenced(Fence::Worker(Seen::Replaceable))
    );
    let late = decisions["late"].as_ref().unwrap();
    let cleared = clear(&checked["late"]);
    assert!(late.recheck(&cleared, &gate(&cleared)).is_none());
    assert!(late.acknowledgements(Some(&cleared)).is_empty());

    let valid = decisions["valid"].as_ref().unwrap();
    let before = &checked["valid"];
    assert!(valid.acknowledgements(None).is_empty());
    assert!(valid.acknowledgements(Some(before)).is_empty());
    let committed = valid.recheck(before, &gate(before)).unwrap();
    let expected = batch["valid"]
        .events
        .iter()
        .map(|e| e.position.clone())
        .collect::<Vec<_>>();
    assert_eq!(valid.acknowledgements(Some(committed)), expected);
    assert_eq!(committed.ingest.through["worker"], 2);
    assert_eq!(committed.ingest.events.len(), 2);
    assert_eq!(committed.ingest.completions.len(), 2);
    assert_eq!(
        committed.ingest.events[&("worker".into(), 2)],
        event("worker", 2)
    );
    assert_eq!(committed.natives["live"].released_at_ms, Some(20));
    assert_eq!(committed.stored.binding.native_id.as_deref(), Some("used"));

    let restarted = committed.returned(true).unwrap();
    let mut replay = batch.remove("valid").unwrap();
    replay.read = restarted.stored.revision;
    let again = partition(
        &BTreeMap::from([("valid".into(), restarted.clone())]),
        BTreeMap::from([("valid".into(), replay)]),
        22,
    );
    let replay = again["valid"].as_ref().unwrap();
    assert_eq!(
        replay.recheck(&restarted, &gate(&restarted)),
        Some(&restarted)
    );
    assert_eq!(replay.acknowledgements(Some(&restarted)), expected);
}

#[test]
fn binding_image_and_exclusion_cover_retired_agents() {
    let mut s = connected("one");
    let image = Image::capture(&s.stored);
    assert_eq!(image.columns.len(), 9);
    assert_eq!(image.retained.len(), 5);
    assert_eq!(image.retained[SETTINGS[1]], None);
    assert_eq!(image.retained[SETTINGS[3]], Some(Value::Null));
    assert_eq!(image.decode().as_ref(), Some(&s.stored));
    for name in COLUMNS {
        let mut lost = image.clone();
        lost.columns.remove(name);
        assert_eq!(lost.decode(), None);
    }
    for name in SETTINGS {
        let mut lost = image.clone();
        lost.retained.remove(name);
        assert_eq!(lost.decode(), None);
    }
    let returned = s.returned(true).unwrap();
    assert_eq!(s, returned);
    let publications = returned.publications().unwrap();
    let required = [
        ("former", 1, "retired"),
        ("former", 1, "released"),
        ("node", 2, "live"),
    ]
    .map(|(machine, agent, native)| Publication {
        machine: machine.into(),
        agent,
        native: native.into(),
    });
    assert_eq!(publications, BTreeSet::from(required));
    assert_eq!(returned.natives["released"].created_at_ms, 1);
    assert_eq!(returned.natives["released"].released_at_ms, Some(2));
    assert_eq!(returned.natives["released"].cleared_at_ms, Some(3));
    s.agents.remove(&1);
    assert!(s.publications().is_none());
    assert!(s.returned(true).is_none());
}

#[test]
fn only_the_default_login_is_exempt() {
    let s = connected("one");
    let mut checks = vec![gate(&s); 9];
    checks[0].login = Login::Default;
    checks[1].login = Login::Generation(None);
    checks[2].login = Login::Generation(Some(0));
    checks[3].placement.machine = "other".into();
    checks[4].placement.provider = "different".into();
    checks[5].placement.account = Account::Default;
    checks[6].placement.execution = None;
    checks[7].agent = 1;
    checks[8].allowed = false;
    for denied in checks {
        assert_eq!(
            s.reconnect(&denied, &[connection("worker")], 8),
            Err(Fence::Moved)
        );
        let (unchanged, refused) = s.propose(&denied, &reload(&s, "new"), 8).unwrap();
        assert_eq!(refused.outcome, Operated::Fenced(Fence::Moved));
        assert_eq!(unchanged.stored, s.stored);
    }
    let mut unknown = initial("two");
    unknown.stored.binding.auth_generation = None;
    let mut check = gate(&unknown);
    check.login = Login::Generation(None);
    assert!(!check.admits(&unknown));
    unknown.stored.binding.auth_generation = Some(0);
    assert!(!check.admits(&unknown));

    let mut default = initial("default");
    default.agents.get_mut(&2).unwrap().placement.account = Account::Default;
    let mut checked = gate(&default);
    checked.placement.account = Account::Default;
    checked.login = Login::Default;
    let mut launch = connection("worker");
    launch.placement.account = Account::Default;
    launch.launch.login = Login::Default;
    let (mut ready, seen) = default.reconnect(&checked, &[launch], 7).unwrap();
    assert!(seen.takes_prompts());
    ready.stored.binding.auth_generation = Some(8);
    assert!(checked.admits(&ready));
    assert_eq!(
        ready.returned(true).unwrap().workers.current(),
        Some("worker")
    );
}

#[test]
fn an_outdated_worker_cannot_publish_or_repeat_a_stop() {
    let s = connected("one");
    let (first, _) = done(&s, &reload(&s, "first"));
    let restarted = first.returned(true).unwrap();
    assert_eq!(restarted.workers.get("worker"), Some(Epoch::Outdated));
    let mut old = input(&restarted);
    old.report.as_mut().unwrap().launch = Some(connection("worker").launch);
    let reports = partition(
        &BTreeMap::from([("one".into(), restarted.clone())]),
        BTreeMap::from([("one".into(), old)]),
        22,
    );
    assert_eq!(
        reports["one"].as_ref().unwrap_err(),
        &Refusal::Fenced(Fence::Worker(Seen::Outdated))
    );
    let (first_stop, _) = done(&first, &stop(&first, "record", "first", "command"));
    for (operation, command) in [
        ("first", "command"),
        ("first", "different"),
        ("second", "command"),
    ] {
        let request = stop(&first_stop, "another", operation, command);
        let (after, denied) = first_stop
            .propose(&gate(&first_stop), &request, 24)
            .unwrap();
        assert_eq!(denied.outcome, Operated::Refused);
        assert_eq!(after.stored, first_stop.stored);
    }
    let (original, _) = done(&first_stop, &undo(&first_stop));
    assert_eq!(original.workers.current(), Some("worker"));
    let (unchanged, stale) = original
        .propose(&gate(&original), &stop(&first, "late", "first", "cmd"), 25)
        .unwrap();
    assert_eq!(stale.outcome, Operated::Stale);
    assert_eq!(unchanged.stored, original.stored);
}

#[test]
fn ingest_rechecks_the_exact_commit() {
    let s = connected("one");
    let proposal = |s: &Snapshot, report| {
        partition(
            &BTreeMap::from([("one".into(), s.clone())]),
            BTreeMap::from([("one".into(), report)]),
            10,
        )
        .remove("one")
        .unwrap()
    };
    let ready = proposal(&s, input(&s)).unwrap();
    let mut revoked = gate(&s);
    revoked.allowed = false;
    assert!(ready.recheck(&s, &revoked).is_none());
    let mut changed = s.clone();
    changed.identity.incarnation += 1;
    assert!(ready.recheck(&changed, &gate(&changed)).is_none());
    let after = ready.recheck(&s, &gate(&s)).unwrap();
    let mut partial = after.clone();
    partial.ingest.completions.clear();
    assert!(ready.acknowledgements(Some(&partial)).is_empty());
    let mut altered = input(after);
    altered.events[0].transcript = json!("different");
    assert_eq!(proposal(after, altered).unwrap_err(), Refusal::Conflict);
    let mut gap = input(after);
    gap.events = vec![event("worker", 4)];
    assert_eq!(proposal(after, gap).unwrap_err(), Refusal::Gap);
    let mut duplicate = input(after);
    duplicate.events = vec![event("worker", 3)];
    duplicate.events[0].completion = event("worker", 1).completion;
    assert_eq!(proposal(after, duplicate).unwrap_err(), Refusal::Conflict);
    assert_eq!(after.ingest.through["worker"], 2);
}

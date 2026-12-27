use super::*;

#[test]
fn notice_matrix_requires_the_same_kind() {
    use NoticeSource as N;
    let pairs = [
        (N::ManagedCall, NoticeKind::Call),
        (N::BackgroundCommand, NoticeKind::BackgroundCommand),
        (N::Subagent, NoticeKind::Subagent),
        (N::Swarm, NoticeKind::Swarm),
        (N::Workflow, NoticeKind::Workflow),
        (N::SessionNotice, NoticeKind::Peer),
        (N::ApprovalNotice, NoticeKind::Approval),
    ];
    assert_eq!(pairs.map(|p| p.1), NoticeKind::ALL);
    for (source, kind) in pairs {
        for actual in NoticeKind::ALL.map(Some).into_iter().chain([None]) {
            let expected = if actual == Some(kind) {
                Ok(Route::Notice(kind))
            } else {
                Err(Denial::NoticeMismatch)
            };
            assert_eq!(classify(Producer::Notice(source), actual), expected);
        }
    }
}

#[test]
fn gate_stays_closed_for_every_source() {
    use Producer as P;
    let facts = Capabilities {
        scope: fixtures::snapshot().scope,
        bindings: vec![Binding {
            provider: "codex".into(),
            named: false,
            machine: "m1".into(),
            release: "r1".into(),
            retired: false,
        }],
        producers: vec![
            P::Person,
            P::FirstPrompt,
            P::Queued,
            P::ScheduledDraft,
            P::Wakeup,
            P::Transfer,
            P::Handover,
            P::Child,
            P::SupervisedWake,
            P::SupervisedFollowUp,
            P::Steer,
            P::Interrupt,
            P::WrapUp,
            P::SideQuestion,
            P::WidgetClick,
            P::Peer,
            P::Automation,
        ],
        per_machine_revocation_live: false,
        exact_stop: true,
        recovery_ready: true,
    };
    for &p in &facts.producers {
        assert_eq!(
            may_enter(&facts, classify(p, None).unwrap()),
            Err(Denial::Closed)
        );
        for kind in NoticeKind::ALL {
            assert_eq!(classify(p, Some(kind)), Err(Denial::NoticeMismatch));
        }
    }
    for kind in NoticeKind::ALL {
        assert_eq!(may_enter(&facts, Route::Notice(kind)), Err(Denial::Closed));
    }
}

#[test]
fn copy_only_for_own_kept_draft() {
    let reader = fixtures::snapshot();
    let (key, _, mut record) = reader.rows[0].clone();
    let mut scope = reader.scope;
    let can_copy = |scope: &Scope, row: &Record| {
        matches!(
            read_entry(scope, &key, row.clone()),
            Row::Item { copy: Some(_), .. }
        )
    };
    record.personal_draft = Some(scope.owner.clone());
    assert!(!can_copy(&scope, &record));
    record.entry.as_mut().unwrap().view = View::Kept;
    assert!(can_copy(&scope, &record));
    for id in [None, Some("other".into())] {
        assert!(!can_copy(
            &scope,
            &Record {
                personal_draft: id,
                ..record.clone()
            }
        ));
    }
    for who in [
        Reader::Agent("o1".into()),
        Reader::Delegated("o1".into()),
        Reader::Person {
            id: "o1".into(),
            can_copy: false,
        },
        Reader::Person {
            id: "other".into(),
            can_copy: true,
        },
    ] {
        scope.reader = who;
        assert!(!can_copy(&scope, &record));
    }
}

#[test]
fn busy_owner_finishes_both_stores() {
    use fixtures::Admission::{Home, Main};
    let mut reader = fixtures::snapshot();
    for (n, position) in [(2, Home(3)), (3, Main(6)), (4, Home(4)), (5, Main(8))] {
        let (mut key, _, mut record) = reader.rows[0].clone();
        key.item.session = format!("s{n}");
        record.entry.as_mut().unwrap().item = key.item.clone();
        reader.rows.push((key, position, record));
    }
    let mut cursor = None;
    for n in 1..=3 {
        let page = history_page(&reader, &reader.scope, cursor.as_ref(), 1).unwrap();
        assert!(
            matches!(&page.rows[..], [Row::Item { entry, .. }] if entry.item.session == format!("s{n}"))
        );
        assert_eq!(page.revision, reader.scope.revision);
        cursor = page.next;
        assert_eq!(cursor.is_some(), n < 3);
        reader.scope.revision.main += 1;
        reader.scope.revision.home += 1;
    }
}

#[test]
fn one_gap_keeps_neighbors_and_attachment_text() {
    let mut reader = fixtures::snapshot();
    let (mut key, at, mut record) = reader.rows[0].clone();
    key.item.version += 1;
    reader.rows.push((key.clone(), at, record.clone()));
    key.item.version += 1;
    let entry = record.entry.as_mut().unwrap();
    entry.item = key.item.clone();
    let body = example::receipt().input.body;
    entry.wording = Wording::MissingAttachments {
        missing: body.pins.clone(),
        body: body.clone(),
    };
    reader.rows.push((key, at, record));
    for undecodable in [false, true] {
        if undecodable {
            reader.rows[1].2.entry = None;
        }
        let page = history_page(&reader, &reader.scope, None, 3).unwrap();
        assert!(
            matches!(&page.rows[..], [Row::Item { .. }, Row::InconsistentRow { key }, Row::Item { entry, copy: None }]
            if key == &reader.rows[1].0 && matches!(&entry.wording, Wording::MissingAttachments { body: b, missing } if b == &body && missing == &body.pins))
        );
    }
}

fn admitted() -> fixtures::Fake {
    let mut fake = fixtures::Fake::default();
    fake.record_acceptance(example::receipt()).unwrap();
    fake.record_attempt(fixtures::attempt()).unwrap();
    fake
}

#[test]
fn only_owner_classifies_reports() {
    let mut fake = admitted();
    fake.known.written = true;
    let mut report = Report {
        command_id: "command1".into(),
        speaker: Speaker::Worker {
            machine: "m1".into(),
            worker: "w1".into(),
            epoch: 5,
        },
        observation: Observation::ReportedUnused,
    };
    assert_eq!(fake.record_evidence(report.clone()), Ok(Proof::Nothing));
    report.speaker = Speaker::Worker {
        machine: "m1".into(),
        worker: "w1".into(),
        epoch: 4,
    };
    report.command_id = "other".into();
    assert_eq!(
        fake.record_evidence(report.clone()),
        Err(Denial::InexactTarget)
    );
    report.command_id = "command1".into();
    assert_eq!(fake.record_evidence(report.clone()), Ok(Proof::NotUsed));
    assert_eq!(fake.record_evidence(report), Ok(Proof::Nothing));
}

#[test]
fn admission_distinguishes_replay() {
    let mut fake = fixtures::Fake::default();
    let mut request = example::receipt();
    assert_eq!(
        fake.record_acceptance(request.clone()),
        Ok(Acceptance::New(request.clone()))
    );
    let original = request.clone();
    request.accepted_revision += 1;
    request.item.id = "item2".into();
    assert_eq!(
        fake.record_acceptance(request.clone()),
        Ok(Acceptance::Repeated(original))
    );
    request.input.body.text.push('!');
    assert_eq!(fake.record_acceptance(request), Err(Denial::ChangedInput));
}

#[test]
fn park_preserves_budget_and_stop_is_exact() {
    let mut fake = admitted();
    let mut other = fixtures::attempt();
    other.target.turn = None;
    assert_eq!(ExactStop::new(other), Err(Denial::InexactTarget));
    for mutate in 0..3 {
        let mut other = fixtures::attempt();
        match mutate {
            0 => other.target.epoch += 1,
            1 => other.command_id.push('2'),
            _ => other.target.turn = Some("other".into()),
        }
        assert_eq!(
            fake.stop(&ExactStop::new(other).unwrap()),
            Err(Denial::InexactTarget)
        );
    }
    let stop = ExactStop::new(fixtures::attempt()).unwrap();
    fake.stop(&stop).unwrap();
    assert_eq!(fake.stopped, Some(stop));
    let park = Park {
        expected_revision: fake.revision,
        item: example::receipt().item,
        reason: "Waiting for review".into(),
        due_ms: Some(82),
        charged: 4,
    };
    fake.park(park.clone()).unwrap();
    assert_eq!(fake.parked, Some(park));
}

#[test]
fn parking_preserves_charged_count() {
    let receipt = example::receipt();
    let park = Park {
        expected_revision: receipt.accepted_revision,
        item: receipt.item.clone(),
        reason: "Waiting for review".into(),
        due_ms: None,
        charged: 4,
    };
    let mut fake = fixtures::Fake {
        revision: receipt.accepted_revision,
        receipt: Some(receipt),
        ..Default::default()
    };
    fake.park(park.clone()).unwrap();
    assert_eq!(fake.parked.as_ref().unwrap().charged, 4);
    let revision = park.expected_revision + 1;
    let mut late = park.clone();
    late.reason = "Previous version".into();
    late.charged += 1;
    assert_eq!(fake.park(late), Err(Denial::StaleRevision));
    let mut lower = park.clone();
    lower.expected_revision = revision;
    lower.charged -= 1;
    assert_eq!(fake.park(lower), Err(Denial::StaleRevision));
    assert_eq!(fake.revision, revision);
    assert_eq!(fake.charged, 4);
    assert_eq!(fake.parked, Some(park.clone()));
    fake.park(Park {
        expected_revision: revision,
        ..park
    })
    .unwrap();
}

#[test]
fn shared_example_round_trips_through_fake() {
    use crate::matrix_session_rules::delivery_history::example::receipt;
    let fake = admitted();
    assert_eq!(fake.receipt, Some(receipt()));
    assert_eq!(fake.current, Some(fixtures::attempt()));
    assert!(
        !fake
            .capabilities_at(&fake.scope)
            .unwrap()
            .per_machine_revocation_live
    );
    assert!(fake.reports.is_empty());
}

#[test]
fn caller_input_replays_after_worker_change() {
    let mut fake = admitted();
    let original = example::receipt();
    let mut repeat = original.clone();
    let mut replacement = fixtures::attempt().target;
    replacement.worker = "w2".into();
    replacement.epoch += 1;
    fake.scope.generation.authority += 1;
    fake.current.as_mut().unwrap().target = replacement.clone();
    repeat.accepted_revision = fake.revision + 1;
    assert_eq!(
        fake.record_acceptance(repeat.clone()),
        Ok(Acceptance::Repeated(original.clone()))
    );
    let mut changed = repeat.clone();
    changed.input.target = Some(replacement);
    assert_eq!(fake.record_acceptance(changed), Err(Denial::ChangedInput));
    repeat.input.body.pins.clear();
    assert_eq!(fake.record_acceptance(repeat), Err(Denial::ChangedInput));
    assert_eq!(fake.receipt, Some(original));
}

#[test]
fn another_workers_ack_for_the_same_command_bars_retry() {
    let mut fake = admitted();
    fake.known.written = true;
    let mut report = Report {
        command_id: "command1".into(),
        speaker: Speaker::Worker {
            machine: "m1".into(),
            worker: "w2".into(),
            epoch: 5,
        },
        observation: Observation::Acknowledged,
    };
    assert_eq!(fake.record_evidence(report.clone()), Ok(Proof::Nothing));
    assert!(fake.known.used);
    assert!(!fake.known.settled);
    report.speaker = Speaker::Worker {
        machine: "m1".into(),
        worker: "w1".into(),
        epoch: 4,
    };
    report.observation = Observation::ReportedUnused;
    assert_eq!(fake.record_evidence(report), Ok(Proof::Nothing));
    assert_eq!(fake.charged, 0);
}

#[test]
fn open_outcome_blocks_even_personal_session_purge() {
    let mut fake = admitted();
    let original = example::receipt();
    for proof in [
        Retirement::PersonDeletedItem {
            operation: "delete".into(),
        },
        Retirement::PersonPurgedSession {
            operation: "purge".into(),
        },
        Retirement::VerifiedReadableCopy {
            reference: "copy".into(),
        },
    ] {
        assert_eq!(fake.retire_body(&original.item, proof), Err(Denial::Held));
    }
    assert_eq!(fake.receipt, Some(original));
}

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
fn read_rejects_mixed_versions() {
    let mut reader = fixtures::snapshot();
    let page = history_page(&reader, &reader.scope, None, 1).unwrap();
    assert_eq!(page.rows, [reader.rows[0].1.clone()]);
    reader.rows[0].0.item.version += 1;
    assert_eq!(
        history_page(&reader, &reader.scope, None, 1),
        Err(Denial::Unavailable)
    );
}

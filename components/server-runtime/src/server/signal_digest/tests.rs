use super::*;
use signal_codes::Disposition;

fn coverage(complete: bool) -> Coverage {
    Coverage {
        source: "ui".into(),
        complete,
        traffic: 1,
        issues: if complete {
            Vec::new()
        } else {
            vec!["retention_limited".into()]
        },
    }
}
fn row(code: SignalCode, owner: &str, build: &str, count: u64, failures: u64) -> Row {
    Row {
        source: "ui".into(),
        owner: Some(owner.into()),
        code: code.as_str().into(),
        submitted_code: None,
        build: Some(build.into()),
        path: "session".into(),
        count,
        failures,
        lost: 0,
    }
}
fn day(number: i64, rows: Vec<Row>, complete: bool) -> Day {
    Day {
        day: number,
        rows,
        coverage: vec![coverage(complete)],
        notice: Notice::Unread,
        settled_at_ms: Some((number + 1) * DAY_MS + SETTLE_MS),
        expected_sources: vec!["ui".into()],
    }
}

#[test]
fn signal_digest_reports_new_unknown_over_budget_and_unassigned_codes() {
    let mut ledger = Ledger::default();
    for d in 1..=7 {
        triage::apply_day(
            &mut ledger,
            day(
                d,
                vec![row(
                    SignalCode::NetworkHttpCompleted,
                    "owner-a",
                    "build-a",
                    10,
                    0,
                )],
                true,
            ),
        );
    }
    let mut unknown = row(SignalCode::SignalsUnknownCode, "owner-a", "build-a", 2, 2);
    unknown.submitted_code = Some("future.registered.code".into());
    let today = day(
        8,
        vec![
            unknown,
            row(SignalCode::NetworkHttpFailed, "owner-a", "build-a", 5, 5),
            row(SignalCode::NetworkWsLifecycle, "owner-a", "build-a", 3, 0),
            row(
                SignalCode::SignalsClientDropped,
                "owner-b",
                "build-b",
                12,
                12,
            ),
        ],
        true,
    );
    triage::apply_day(&mut ledger, today);
    let today = ledger.days.last().unwrap();
    let findings = triage::findings(&ledger, today, Some("owner-a"), |code| {
        if code == SignalCode::NetworkHttpFailed.as_str() {
            triage::Policy {
                owner: "http",
                disposition: Disposition::Budget,
                budget: Some(2.0),
                locked_by: &[],
            }
        } else {
            triage::policy(code)
        }
    });
    let flags: Vec<_> = findings
        .iter()
        .flat_map(|f| f.flags.iter().copied())
        .collect();
    for expected in ["new_code", "unknown_code", "over_budget", "unassigned"] {
        assert!(
            flags.contains(&expected),
            "missing {expected}: {findings:?}"
        );
    }
    assert!(findings.iter().all(|f| !f.key.contains("owner-b")));
    assert!(findings.iter().all(|f| f.previous_7d == Some(0)));
    let scoped = digest(&ledger, DigestQuery::default(), Some("owner-a"));
    assert_eq!(scoped["unknown_code"], 2);
    assert_eq!(scoped["client_dropped_records"], 0);
    assert!(
        scoped["findings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| !f["key"].as_str().unwrap().contains("owner-b"))
    );

    let key = row(SignalCode::NetworkHttpFailed, "owner-a", "build-a", 0, 0).key();
    triage::update(
        &mut ledger,
        &key,
        Some("owner-a"),
        "acknowledge",
        None,
        None,
    )
    .unwrap();
    assert!(
        triage::update(
            &mut ledger,
            &key,
            Some("owner-b"),
            "acknowledge",
            None,
            None
        )
        .is_err()
    );
    let same = row(SignalCode::NetworkHttpFailed, "owner-a", "build-a", 5, 5);
    triage::apply_day(&mut ledger, day(9, vec![same], true));
    assert!(matches!(
        ledger.triage[&key].status,
        Status::Acknowledged { count: 5 }
    ));
    triage::apply_day(
        &mut ledger,
        day(
            10,
            vec![row(
                SignalCode::NetworkHttpFailed,
                "owner-a",
                "build-a",
                6,
                6,
            )],
            true,
        ),
    );
    assert!(matches!(ledger.triage[&key].status, Status::Open));
}

#[test]
fn signal_triage_confirms_only_with_complete_coverage() {
    let fail = SignalCode::NetworkHttpFailed;
    let ok = SignalCode::NetworkHttpCompleted;
    let mut ledger = Ledger::default();
    ledger.builds.observe("ui", "old".into(), 0, Some(1));
    ledger
        .builds
        .observe("ui", "fixed".into(), 2 * DAY_MS, Some(2));
    let failure = row(fail, "owner", "old", 1, 1);
    let key = failure.key();
    triage::apply_day(&mut ledger, day(1, vec![failure], true));
    triage::update(
        &mut ledger,
        &key,
        Some("owner"),
        "fixed_pending_confirm",
        Some("fixed"),
        None,
    )
    .unwrap();
    for d in 2..9 {
        let rows = if d == 5 {
            Vec::new()
        } else {
            vec![row(ok, "owner", "fixed", 10, 0)]
        };
        triage::apply_day(&mut ledger, day(d, rows, d != 7));
    }
    assert!(matches!(
        ledger.triage[&key].status,
        Status::FixedPendingConfirm { .. }
    ));
    // The next seven full days have the exact affected route traffic.
    for d in 9..16 {
        triage::apply_day(
            &mut ledger,
            day(d, vec![row(ok, "owner", "fixed", 10, 0)], true),
        );
    }
    assert!(matches!(ledger.triage[&key].status, Status::Closed { .. }));
    triage::apply_day(
        &mut ledger,
        day(16, vec![row(fail, "owner", "old", 20, 20)], true),
    );
    assert!(matches!(ledger.triage[&key].status, Status::Closed { .. }));
    ledger
        .builds
        .observe("ui", "unwitnessed".into(), 17 * DAY_MS, Some(0));
    triage::apply_day(
        &mut ledger,
        day(17, vec![row(fail, "owner", "unwitnessed", 1, 1)], true),
    );
    assert!(matches!(ledger.triage[&key].status, Status::Closed { .. }));
    ledger
        .builds
        .observe("ui", "newer".into(), 18 * DAY_MS, Some(3));
    let mut recurrence = row(fail, "owner", "newer", 1, 1);
    recurrence.path = "document".into();
    triage::apply_day(&mut ledger, day(18, vec![recurrence], true));
    assert!(matches!(ledger.triage[&key].status, Status::Open));
    assert!(ledger.triage[&key].reopened);
    assert!(
        ledger.triage[&key]
            .paths
            .iter()
            .any(|path| path.path == "document")
    );
}

#[test]
fn incomplete_source_inventory_cannot_prove_a_full_seven_day_baseline() {
    let mut ledger = Ledger::default();
    for d in 1..=7 {
        let mut past = day(d, Vec::new(), true);
        if d == 4 {
            past.coverage.clear();
        }
        triage::apply_day(&mut ledger, past);
    }
    triage::apply_day(
        &mut ledger,
        day(
            8,
            vec![row(SignalCode::NetworkHttpFailed, "owner", "new", 1, 1)],
            true,
        ),
    );
    let findings = triage::findings(
        &ledger,
        ledger.days.last().unwrap(),
        Some("owner"),
        triage::policy,
    );
    assert_eq!(findings[0].previous_7d, None);
    assert!(!findings[0].flags.contains(&"new_code"));
}

#[test]
fn acknowledged_signal_only_reopens_on_comparable_complete_window() {
    let mut ledger = Ledger::default();
    let failure = |count| row(SignalCode::NetworkHttpFailed, "owner", "same", count, count);
    let key = failure(2).key();
    triage::apply_day(&mut ledger, day(1, vec![failure(2)], true));
    triage::update(&mut ledger, &key, Some("owner"), "acknowledge", None, None).unwrap();
    triage::apply_day(&mut ledger, day(2, vec![failure(1)], false));
    assert!(matches!(
        ledger.triage[&key].status,
        Status::Acknowledged { count: 2 }
    ));
    let mut different = day(3, vec![failure(3)], true);
    different.expected_sources.push("new-source".into());
    different.coverage.push(Coverage {
        source: "new-source".into(),
        complete: true,
        traffic: 1,
        issues: vec![],
    });
    triage::apply_day(&mut ledger, different.clone());
    assert!(matches!(
        ledger.triage[&key].status,
        Status::Acknowledged { count: 2 }
    ));
    different.day = 4;
    different.settled_at_ms = Some(5 * DAY_MS + SETTLE_MS);
    different.rows = vec![failure(4)];
    triage::apply_day(&mut ledger, different);
    assert!(matches!(ledger.triage[&key].status, Status::Open));
}

#[test]
fn observations_wait_for_settled_windows_and_legacy_checkpoint_is_not_proof() {
    let mut ledger = Ledger::default();
    triage::apply_day(&mut ledger, day(8, Vec::new(), true));
    assert_eq!(
        next_day(&ledger, settled_today(10 * DAY_MS + SETTLE_MS - 1)),
        None
    );
    assert_eq!(
        next_day(&ledger, settled_today(10 * DAY_MS + SETTLE_MS)),
        Some(9)
    );
    let mut old = serde_json::to_value(day(8, Vec::new(), true)).unwrap();
    old.as_object_mut().unwrap().remove("settled_at_ms");
    old.as_object_mut().unwrap().remove("expected_sources");
    let old: Day = serde_json::from_value(old).unwrap();
    assert!(!old.complete());
    assert!(!old.source_complete("ui"));
}

#[test]
fn daily_checkpoint_recovery_preserves_notice_and_does_not_repeat_day() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("checkpoint.json");
    let mut ledger = load(&path).unwrap();
    assert_eq!(next_day(&ledger, 10), Some(2));
    let mut first = day(2, Vec::new(), false);
    let target = Target {
        session: "sess-same".into(),
        owner: Some("owner".into()),
        created_at: 42,
    };
    first.notice = Notice::Pending {
        target,
        cmid: "session-notice:signal-digest:one".into(),
        text: "immutable".into(),
    };
    triage::apply_day(&mut ledger, first);
    let target = Target {
        session: "sess-same".into(),
        owner: Some("owner".into()),
        created_at: 42,
    };
    let (claim, changed) = claim_latest_notice(&mut ledger, &target, 10);
    assert!(!changed);
    assert_eq!(claim.unwrap().2, "immutable");
    save(&path, &ledger).unwrap();
    let mut recovered = load(&path).unwrap();
    assert_eq!(next_day(&recovered, 10), Some(3));
    triage::apply_day(&mut recovered, day(2, vec![], true));
    assert_eq!(recovered.days.len(), 1);
    assert!(
        matches!(&recovered.days[0].notice, Notice::Pending { cmid, text, .. }
        if cmid == "session-notice:signal-digest:one" && text == "immutable")
    );
    for d in 3..60 {
        triage::apply_day(&mut recovered, day(d, vec![], true));
    }
    assert_eq!(recovered.days.len(), 45);
    assert_eq!(recovered.days.first().unwrap().day, 15);
}

#[test]
fn signal_triage_remote_fix_stays_pending_until_build_is_witnessed() {
    let mut ledger = Ledger::default();
    let mut failure = row(SignalCode::NetworkHttpFailed, "owner", "remote-old", 1, 1);
    failure.source = "machine:fixture".into();
    let key = failure.key();
    triage::apply_day(&mut ledger, day(1, vec![failure], true));
    assert!(
        triage::update(
            &mut ledger,
            &key,
            Some("owner"),
            "fixed_pending_confirm",
            Some("remote-fixed"),
            None
        )
        .is_err()
    );
    triage::update(
        &mut ledger,
        &key,
        Some("owner"),
        "fixed_pending_confirm",
        Some("remote-fixed"),
        Some(2 * DAY_MS),
    )
    .unwrap();
    for d in 2..10 {
        let mut traffic = row(
            SignalCode::NetworkHttpCompleted,
            "owner",
            "remote-fixed",
            10,
            0,
        );
        traffic.source = "machine:fixture".into();
        let mut coverage = coverage(true);
        coverage.source = traffic.source.clone();
        triage::apply_day(
            &mut ledger,
            Day {
                day: d,
                rows: vec![traffic],
                coverage: vec![coverage],
                notice: Notice::Unread,
                settled_at_ms: Some((d + 1) * DAY_MS + SETTLE_MS),
                expected_sources: vec!["machine:fixture".into()],
            },
        );
    }
    assert!(matches!(
        ledger.triage[&key].status,
        Status::FixedPendingConfirm { .. }
    ));
    assert!(!ledger.builds.witnessed.contains_key("remote-fixed"));
}

/// Whether the digest arrived is not known while the session cannot be read.
#[tokio::test]
async fn signal_digest_waits_while_the_triage_session_cannot_be_read() {
    use crate::server::peer_notices::tests::{attach_store_hub, fixture};
    let mut fixture = fixture().await;
    fixture.add("triage", "claude-code", false).await;
    let (stop, writer) = attach_store_hub(&mut fixture);
    let state = &fixture.state;
    let hub = &state.hub;
    hub.set_status("triage", crate::core::Status::Exited, None);
    hub.set_paused("triage", true);
    let config = crate::config::check_text(
        crate::config::Scope::Service,
        "schema = 1\n[diagnostics]\nsignal_digest_triage_session = [\"triage\"]\n",
        None,
    );
    state.service_config.reload(&config).unwrap();
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("checkpoint.json");
    let mut ledger = Ledger::default();
    let today = chrono::Utc::now().timestamp_millis().div_euclid(DAY_MS);
    triage::apply_day(&mut ledger, day(today - 1, Vec::new(), true));
    save(&path, &ledger).unwrap();
    let queued = || hub.queue_and_drafts("triage", |_| true).unwrap().0;
    let store = state.store.as_ref().unwrap();

    store.hide_transcript("triage", true).await.unwrap();
    assert!(deliver_latest(state, &path).await.is_err());
    assert!(queued().is_empty());
    let ledger = load(&path).unwrap();
    let Notice::Pending { cmid, .. } = &ledger.days[0].notice else {
        panic!("the digest is still to be sent")
    };
    assert!(store.peer_notice("triage", cmid).await.unwrap().is_none());

    store.hide_transcript("triage", false).await.unwrap();
    for _ in 0..2 {
        deliver_latest(state, &path).await.unwrap();
        assert_eq!(queued().len(), 1);
        assert_eq!(queued()[0].cmid.as_ref(), Some(cmid));
    }
    stop.send(true).unwrap();
    writer.await.unwrap();
}

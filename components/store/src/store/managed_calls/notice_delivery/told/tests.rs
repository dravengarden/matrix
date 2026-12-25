use super::super::accept_echo_sql;
use super::super::tests::{complete_steps, make_notify_call};
use super::handing_over::HandingOver;
use super::*;
use crate::store::agent_api_operations::peer_watches::PeerWatch;
use crate::store::background_commands::{AdmitBackgroundCommand, AdmitBackgroundCommandOutcome};
use crate::store::fixtures::session;
use crate::store::{NewPeerNotice, PeerNoticeCommit, PeerNoticeKind, PeerWatchKey};

/// The old row of a session that has moved: nobody keeps it up to date, so here
/// it says "in the Trash" of a session that is not.
async fn moved(store: &Store, id: &str) {
    store.insert_session(&session(id)).await.unwrap();
    on_pool!(store, db => {
        sql::query("UPDATE sessions SET trashed_at_ms = 1 WHERE id = $1")
            .bind(id)
            .execute(&db.pool)
            .await
            .map(|_| ())
            .unwrap();
    });
}

fn command(session: &str, clear_generation: i64) -> AdmitBackgroundCommand {
    AdmitBackgroundCommand {
        command_id: format!("bg-{session}"),
        session_id: session.into(),
        owner_user_id: format!("owner-{session}"),
        provider_account_id: String::new(),
        target_machine_id: "hawk".into(),
        operation_id: "op".into(),
        args_hash: "hash".into(),
        expected_clear_generation: Some(clear_generation),
        command_preview: "true".into(),
        cwd: "/tmp".into(),
        deadline_ms: 2_000,
        now_ms: 1_000,
    }
}

fn notice(session: &str) -> NewPeerNotice {
    NewPeerNotice {
        completion_id: format!("session-notice:{session}-t:p"),
        parent_session_id: session.into(),
        notice_kind: PeerNoticeKind::Single,
        membership_available: true,
        member_keys: vec![format!("{session}-t:p")],
        startup_failure_json: None,
        clear_generation: 7,
        notice_text: "done".into(),
        now_ms: 3_000,
    }
}

fn watch() -> PeerWatch {
    PeerWatch {
        sender: "s".into(),
        target: "s-t".into(),
        prompt: "p".into(),
        owner: None,
        kind: "submit".into(),
        started_at_ms: 1,
        generation: "g".into(),
        sender_created_at_ms: None,
        target_created_at_ms: None,
        terminal: None,
        reminders: "[]".into(),
    }
}

/// What the projection runs when it reads the echo of a notice of `s`.
async fn echo(store: &Store, cmid: &str, actor: bool) -> bool {
    let max = match store.backend {
        StorageBackend::Postgres(_) => "GREATEST",
        StorageBackend::Sqlite(_) => "MAX",
    };
    let accept = accept_echo_sql(cmid, max, actor);
    let settled = on_pool!(store, db => sql::query(&accept)
        .bind("s")
        .bind(cmid)
        .bind(1_i64)
        .bind(6_000_i64)
        .execute(&db.pool)
        .await
        .unwrap()
        .rows_affected());
    settled == 1
}

/// `peer` has no readable echo, `call-notice:c` was only unconfirmed.
async fn late_echoes(store: &Store, peer: &str) {
    let unreadable = async || store.notice_echo_unreadable("s", peer).await.unwrap();
    // It counts for the actor's sessions only.
    assert!(!echo(store, peer, false).await);
    assert!(unreadable().await);
    assert!(echo(store, peer, true).await);
    assert!(!unreadable().await);
    // The other settles for all, as before.
    assert!(echo(store, "call-notice:c", false).await);
}

/// The call `c` is over, and the audit finds it once.
async fn completed_once(store: &Store) {
    let done = store.completed_calls(0, 9).await.unwrap();
    assert_eq!(done.len(), 1);
    let document: serde_json::Value = serde_json::from_str(&done[0].document).unwrap();
    assert_eq!(document["call_id"], "c");
    let request: serde_json::Value = serde_json::from_str(&done[0].request_document).unwrap();
    assert!(request.is_object());
    let after = store.completed_calls(done[0].admission_order, 9);
    assert!(after.await.unwrap().is_empty());
}

/// A command counts on the lease too, and on the conversation it was granted in.
async fn admitted_commands(store: &Store) {
    let refused = store.admit_background_command(command("s", 7)).await;
    assert!(matches!(
        refused.unwrap(),
        AdmitBackgroundCommandOutcome::Refused { .. }
    ));
    let AdmitBackgroundCommandOutcome::Refused { code, .. } = store
        .admit_leased_background_command(command("s", 6), 7)
        .await
        .unwrap()
    else {
        panic!("the conversation was cleared")
    };
    assert_eq!(code, "session_cleared");
    let AdmitBackgroundCommandOutcome::Admitted(running) = store
        .admit_leased_background_command(command("s", 7), 7)
        .await
        .unwrap()
    else {
        panic!("admitted")
    };
    assert_eq!(running.clear_generation, 7);
}

/// Another session took over, and gets what `s-t` was never sent.
async fn a_notice_goes_over(store: &Store) {
    let (session, id) = ("s-t", "session-notice:s-t-t:p");
    let recorded = store.record_told_peer_notice(&notice(session), &[]).await;
    assert_eq!(recorded.unwrap(), PeerNoticeCommit::Inserted);
    let open = async || {
        let open = store.open_peer_notices().await.unwrap();
        open.iter().any(|(of, open, _)| of == session && open == id)
    };
    let row = async || {
        let row = store
            .peer_notice(session, id)
            .await
            .unwrap()
            .unwrap()
            .ledger;
        (row.state, row.reason)
    };
    let to = |to: &str| HandingOver {
        to: to.into(),
        text: "it's done".into(),
    };
    assert!(open().await);
    let (no_row, a) = ("session-notice:x:y", to("a"));
    let not_there = store.hand_notice_over(session, no_row, &a, 1).await;
    assert!(!not_there.unwrap());
    for next in ["a", "b"] {
        let noted = store.hand_notice_over(session, id, &to(next), 1).await;
        assert!(noted.unwrap());
        let leaving = store.leaving_notices().await.unwrap();
        assert_eq!(leaving.len(), 1);
        assert_eq!((&*leaving[0].session, &*leaving[0].notice), (session, id));
        assert_eq!(leaving[0].over, to(next));
    }
    // No word of the session ends it now, and nobody tells it again.
    let gone = (NoticeDeliveryState::Unknown, "withdrawn");
    let ended = store.settle_told_notice(session, id, gone, 2).await;
    assert!(!ended.unwrap() && !open().await);
    assert_eq!(store.waiting_notices(session).await.unwrap(), [id]);

    store.notice_stays(session, id, 3).await.unwrap();
    assert_eq!(row().await, (NoticeDeliveryState::Enqueued, None));
    assert!(open().await && store.leaving_notices().await.unwrap().is_empty());
    // Only one that was noted before goes over.
    store.notice_was_handed_over(session, id, 4).await.unwrap();
    assert!(open().await);

    let noted = store.hand_notice_over(session, id, &to("a"), 5).await;
    assert!(noted.unwrap());
    store.notice_was_handed_over(session, id, 6).await.unwrap();
    let over = (NoticeDeliveryState::Unknown, Some("handed_off".into()));
    assert_eq!(row().await, over);
    let late = store.hand_notice_over(session, id, &to("a"), 7).await;
    assert!(!late.unwrap(), "it has an end");
}

async fn rows_of_a_moved_session(url: &str) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect(url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    moved(&store, "s").await;
    moved(&store, "s-t").await;

    // Admission counts on the lease, not on the old row.
    let (record, request) = make_notify_call("s", "c", "r", true);
    assert!(store.admit_managed_call(&record, &request).await.is_err());
    let leased = Leased {
        parent: true,
        ..Leased::default()
    };
    let admitted = store.admit_leased_managed_call(&record, &request, Some(4), leased);
    assert!(admitted.await.unwrap() == record);
    let mut started = record.clone();
    started.state = State::Running;
    let refused = store.admit_leased_managed_call(&started, &request, None, leased);
    assert!(refused.await.is_err());

    admitted_commands(&store).await;

    let watch = watch();
    for _ in 0..2 {
        store.insert_peer_watch(&watch).await.unwrap();
    }
    let watches = store.peer_watches_before_generation("later").await.unwrap();
    assert_eq!(watches.len(), 1);

    // A notice waits in its row.
    let key = PeerWatchKey {
        sender: "s".into(),
        target: "s-t".into(),
        prompt: "p".into(),
        generation: "g".into(),
    };
    let recorded = |watches| store.record_told_peer_notice_owned(notice("s"), watches);
    assert_eq!(
        recorded(vec![key.clone()]).await.unwrap(),
        PeerNoticeCommit::Inserted
    );
    assert!(
        store
            .peer_watches_before_generation("later")
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        recorded(vec![key]).await.unwrap(),
        PeerNoticeCommit::AlreadyExists
    );
    let steps = complete_steps(&record, 4_000);
    assert!(
        store
            .advance_managed_call_through(&record, &steps)
            .await
            .unwrap()
    );
    completed_once(&store).await;
    assert_eq!(
        store.waiting_notices("s").await.unwrap(),
        ["session-notice:s-t:p", "call-notice:c"]
    );
    a_notice_goes_over(&store).await;
    assert!(store.waiting_notices("s-t").await.unwrap().is_empty());

    // Its session's answer ends it once, and only while it waits.
    let unconfirmed = (NoticeDeliveryState::Unknown, "dispatch_unconfirmed");
    let settle = |id, end| store.settle_told_notice("s", id, end, 5_000);
    assert!(settle("call-notice:c", unconfirmed).await.unwrap());
    assert!(!settle("call-notice:c", unconfirmed).await.unwrap());
    let read = (NoticeDeliveryState::Consumed, "result_read");
    assert!(!settle("call-notice:c", read).await.unwrap());
    let unreadable = async |session, id| store.notice_echo_unreadable(session, id).await.unwrap();
    assert!(!unreadable("s", "call-notice:c").await, "another reason");
    let peer = "session-notice:s-t:p";
    assert!(!unreadable("s", peer).await, "it still waits");
    let lost = (NoticeDeliveryState::Unknown, ECHO_UNREADABLE);
    assert!(settle(peer, lost).await.unwrap());
    assert!(unreadable("s", peer).await);
    assert!(!unreadable("s-t", peer).await, "another session");
    assert!(!settle(peer, read).await.unwrap());
    late_echoes(&store, peer).await;
    for state in [NoticeDeliveryState::Enqueued, NoticeDeliveryState::Accepted] {
        assert!(settle("call-notice:c", (state, "x")).await.is_err());
    }
    assert!(store.waiting_notices("s").await.unwrap().is_empty());
}

impl Store {
    async fn record_told_peer_notice_owned(
        &self,
        notice: NewPeerNotice,
        watches: Vec<PeerWatchKey>,
    ) -> Result<PeerNoticeCommit> {
        self.record_told_peer_notice(&notice, &watches).await
    }
}

#[tokio::test]
async fn a_moved_session_answers_for_its_rows() {
    rows_of_a_moved_session("sqlite::memory:").await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_a_moved_session_answers_for_its_rows() {
    let url = std::env::var("COWBOY_TEST_POSTGRES_URL").expect("isolated database URL");
    rows_of_a_moved_session(&url).await;
}

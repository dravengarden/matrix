//! Watches of an actor's session over the real Store and a real ledger. A crash is a
//! step that never ends: the next process knows nothing of it, and finds only what is
//! stored.
use super::{
    super::recovery::{RecoveryJob, Terminal},
    *,
};
use crate::{
    core::SessionMark,
    server::{
        client_commands::actor::tests::{ACTOR, Desk, HUB},
        session_actor::commands::Fault,
    },
};

const TARGET: &str = "a-target";
const TEXT: &str = "the turn ended";

pub(super) async fn until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    let wait = async {
        while !done().await {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let limit = Duration::from_secs(20);
    tokio::time::timeout(limit, wait).await.expect(what);
}

fn watch(sender: &str, target: &str, prompt: &str) -> PeerWatch {
    let (sender, target) = (sender.to_owned(), target.to_owned());
    Watch::new(sender, None, target, prompt.into(), false).record
}

/// A watch of an earlier Controller, asked for as an agent does it. Whether it was
/// admitted.
pub(in crate::server) async fn watch_from_before(
    state: &AppState,
    sender: &str,
    target: &str,
    prompt: &str,
) -> bool {
    let mut record = watch(sender, target, prompt);
    let info = state.hub.session_info(sender).unwrap();
    record.owner = info.meta.owner_user_id;
    record.generation = "an earlier one".into();
    let store = state.store.as_ref().unwrap();
    recovery::persist(state, store, &record).await == Some(PeerWatchAdmission::Admitted)
}

/// What a start does with the watches of earlier Controllers, once no Machine has to
/// come back any more.
pub(in crate::server) async fn takes_up_all(state: &Arc<AppState>) {
    let store = state.store.as_ref().unwrap();
    let of_now = &super::super::GENERATION;
    let rows = store.peer_watches_before_generation(of_now).await.unwrap();
    for row in rows {
        let job = RecoveryJob::new(row);
        let left = recovery::recover_one(state, store, job, Duration::MAX).await;
        assert!(left.is_none(), "it is tried again");
    }
    follow_all(state).await;
}

pub(super) struct Case(pub(super) Desk);

impl Case {
    pub(super) async fn new() -> Self {
        Self::on(Desk::new("codex").await).await
    }

    pub(super) async fn on(mut desk: Desk) -> Self {
        // What is for the session stays in its queue.
        let pause = json!({"type": "set_paused", "paused": true});
        assert!(desk.ask(ACTOR, &pause).await);
        desk.fixture.add(TARGET, "codex", false).await;
        let store = desk.fixture.state.store.as_ref().unwrap();
        store.fence_session_for_test(ACTOR).await.unwrap();
        let moved = "UPDATE settings SET value='{\"state\":\"moved\",\"generation\":1}' \
                     WHERE substr(key, 1, 15)='session_ledger:'";
        store.execute_for_test(moved).await.unwrap();
        Self(desk)
    }

    pub(super) fn state(&self) -> &Arc<AppState> {
        &self.0.fixture.state
    }

    pub(super) fn store(&self) -> &Store {
        self.state().store.as_ref().unwrap()
    }

    /// As the owner of both sessions asks for it.
    fn watch(&self, sender: &str, target: &str) -> PeerWatch {
        let mut record = watch(sender, target, "prompt");
        let owner = self.state().hub.session_info(sender);
        record.owner = owner.unwrap().meta.owner_user_id;
        record
    }

    async fn admit(&self, record: &PeerWatch) -> PeerWatchAdmission {
        let live = PeerWatchAdmissionMode::Live;
        let admitted = admit(self.state(), self.store(), record, live).await;
        admitted.unwrap()
    }

    async fn admitted(&self, sender: &str, target: &str) -> PeerWatch {
        let record = self.watch(sender, target);
        assert_eq!(self.admit(&record).await, PeerWatchAdmission::Admitted);
        record
    }

    /// What the watch task or a start does with the outcome.
    async fn ends(&self, record: &PeerWatch) -> anyhow::Result<()> {
        let key = format!("{}:{}", record.target, record.prompt);
        let mut record = record.clone();
        let end = Terminal::notice(key, TEXT.into());
        record.terminal = Some(serde_json::to_string(&end).unwrap());
        let mut job = RecoveryJob::new(record);
        job.settle_for_test(self.state(), self.store()).await
    }

    pub(super) async fn next_process(&self) {
        let leases = &self.state().peer_watches.leased;
        leases.about.lock().clear();
        for _ in 0..2 {
            follow_all(self.state()).await;
        }
    }

    fn leases(&self) -> i64 {
        self.0
            .scalar("SELECT COUNT(*) FROM core_session_leases WHERE state<>'ended'")
    }

    async fn rows(&self) -> Vec<PeerWatch> {
        self.store().watches_in_main().await.unwrap().unwrap()
    }

    /// The notices in the queue of the session.
    fn queued(&self) -> Vec<String> {
        self.queued_in(ACTOR)
    }

    pub(super) fn queued_in(&self, session: &str) -> Vec<String> {
        let value = self.0.value(session);
        let rows = value["queue"].as_array().unwrap().iter();
        rows.map(|row| row["cmid"].as_str().unwrap().to_owned())
            .collect()
    }
}

fn notice_of(record: &PeerWatch) -> String {
    let PeerWatch { target, prompt, .. } = record;
    format!(
        "{}{target}:{prompt}",
        crate::agent_model::PEER_NOTICE_PREFIX
    )
}

#[tokio::test]
async fn a_watch_has_a_lease_of_the_actor_only_and_its_end_is_told_once() {
    let case = Case::new().await;
    let record = case.admitted(ACTOR, TARGET).await;
    let beside = case.admitted(HUB, ACTOR).await;
    assert_eq!((case.rows().await.len(), case.leases()), (2, 2));
    // Two sessions of the Hub have the way of today.
    let hub = case.admitted(HUB, TARGET).await;
    assert_eq!(case.leases(), 2);
    case.next_process().await;
    assert_eq!((case.rows().await.len(), case.leases()), (3, 2));

    case.ends(&record).await.unwrap();
    assert_eq!((case.rows().await.len(), case.leases()), (2, 1));
    // The end may be found again, with another text.
    case.ends(&record).await.unwrap();
    case.next_process().await;
    assert_eq!(case.queued(), [notice_of(&record)]);

    // As the watch task ends one that nobody has to hear of.
    case.store().delete_peer_watch(&beside).await.unwrap();
    changed(case.state(), &[&beside.sender, &beside.target]).await;
    assert_eq!(case.leases(), 0);
    case.store().delete_peer_watch(&hub).await.unwrap();
    assert_eq!(case.queued().len(), 1);
}

/// Before and after each commit, whichever of the two has the actor.
#[tokio::test]
async fn a_crash_at_any_step_of_a_new_watch_leaves_both_or_nothing() {
    use Fault::{DiesAfter, DiesBefore, Nothing};
    for (sender, target) in [(ACTOR, TARGET), (HUB, ACTOR)] {
        for (faults, recorded) in [
            (&[DiesBefore][..], 0),
            (&[DiesAfter], 0),
            (&[Nothing, DiesBefore], 1),
            (&[Nothing, DiesAfter], 1),
        ] {
            let case = Case::new().await;
            let record = case.watch(sender, target);
            case.0.fail(faults);
            let died = case.0.commands.died.notified();
            let state = Arc::clone(case.state());
            let new = record.clone();
            let admission = tokio::spawn(async move {
                let store = state.store.as_ref().unwrap();
                admit(&state, store, &new, PeerWatchAdmissionMode::Live).await
            });
            let limit = Duration::from_secs(20);
            tokio::time::timeout(limit, died).await.expect("it dies");
            admission.abort();
            let _ = admission.await;
            case.next_process().await;
            let there = (case.rows().await.len(), case.leases());
            let expected = (recorded, i64::try_from(recorded).unwrap());
            assert_eq!(there, expected, "{sender} {faults:?}");
            assert!(case.queued().is_empty());
            // The receipt was not given, but the end of a watch that is there is told.
            if recorded == 1 && sender == ACTOR {
                case.ends(&record).await.unwrap();
                case.next_process().await;
                assert_eq!((case.queued().len(), case.leases()), (1, 0));
            }
        }
    }
}

/// Before and after the commit in which the session takes the notice, and the one in
/// which its lease ends.
#[tokio::test]
async fn a_crash_while_an_end_is_told_tells_it_once() {
    use Fault::{After, Before, DiesAfter, DiesBefore, Nothing};
    for faults in [
        &[DiesBefore][..],
        &[DiesAfter],
        &[Before],
        &[After],
        &[Nothing, DiesBefore],
        &[Nothing, DiesAfter],
        &[Nothing, Before],
        &[Nothing, After],
    ] {
        let case = Case::new().await;
        let record = case.admitted(ACTOR, TARGET).await;
        case.0.fail(faults);
        {
            let end = std::pin::pin!(case.ends(&record));
            let tried = until("the step is tried", async || {
                case.0.commands.faults.lock().is_empty()
            });
            tokio::select! {
                () = async { let _ = end.await; std::future::pending().await } => {}
                () = tried => {}
            }
        }
        assert!(case.rows().await.is_empty(), "{faults:?}");
        case.next_process().await;
        until("the lease ends", async || {
            case.next_process().await;
            case.leases() == 0
        })
        .await;
        assert_eq!(case.queued(), [notice_of(&record)], "{faults:?}");
    }
}

/// Of a session that nobody has, nothing is concluded, and an end for it is kept.
#[tokio::test]
async fn a_watch_waits_while_one_of_its_sessions_is_held_or_moves() {
    for mark in [
        SessionMark::Moving,
        SessionMark::Unavailable("somebody has to look".into()),
    ] {
        let case = Case::new().await;
        let record = case.admitted(ACTOR, TARGET).await;
        let watched = case.admitted(HUB, ACTOR).await;
        let hub = &case.state().hub;
        hub.mark_session(ACTOR, mark);
        assert!(case.ends(&record).await.is_err());
        case.next_process().await;
        assert_eq!((case.rows().await.len(), case.leases()), (2, 2));
        assert!(case.queued().is_empty());
        for waits_for in [&record, &watched] {
            let look = until_nobody_waits(case.state(), waits_for);
            let limit = Duration::from_millis(50);
            assert!(tokio::time::timeout(limit, look).await.is_err());
            let mut job = RecoveryJob::new(waits_for.clone());
            let age = Duration::MAX;
            job = recovery::recover_one(case.state(), case.store(), job, age)
                .await
                .expect("a start tries again");
            drop(job);
        }
        let new = watch(ACTOR, TARGET, "another");
        assert_eq!(
            case.admit(&new).await,
            PeerWatchAdmission::SenderUnavailable
        );
        let new = watch(HUB, ACTOR, "another");
        assert_eq!(
            case.admit(&new).await,
            PeerWatchAdmission::TargetUnavailable
        );

        hub.mark_session(ACTOR, SessionMark::Moved);
        case.ends(&record).await.unwrap();
        case.next_process().await;
        assert_eq!((case.queued().len(), case.leases()), (1, 1));
    }
}

/// The end was recorded, and then nobody has the session before it is told.
#[tokio::test]
async fn a_notice_waits_until_the_session_has_an_actor_again() {
    let case = Case::new().await;
    let record = case.admitted(ACTOR, TARGET).await;
    let spec = durable::Spec {
        sender: ACTOR,
        owner: None,
        cmid: &notice_of(&record),
        kind: PeerNoticeKind::Single,
        member_keys: vec![durable::member_key(&record)],
        startup_failure_json: None,
        text: TEXT,
        watches: vec![durable::watch_key(&record)],
    };
    super::record(case.store(), &spec).await.unwrap();
    let hub = &case.state().hub;
    hub.mark_session(ACTOR, SessionMark::Moving);
    case.next_process().await;
    assert!(case.queued().is_empty());
    assert_eq!(case.leases(), 1);
    hub.mark_session(ACTOR, SessionMark::Moved);
    case.next_process().await;
    assert_eq!((case.queued().len(), case.leases()), (1, 0));
}

/// The Controller was away for longer than a lease that nobody kept.
#[tokio::test]
async fn a_watch_whose_lease_is_over_goes_on() {
    let case = Case::new().await;
    let record = case.admitted(ACTOR, TARGET).await;
    let (desk, work) = (desk(case.state()), work(&record));
    end(&desk, &work, &[ACTOR]).await.unwrap();
    case.next_process().await;
    assert_eq!((case.rows().await.len(), case.leases()), (1, 0));
    assert!(case.store().waits_in_a_watch(ACTOR).await.unwrap());
    case.ends(&record).await.unwrap();
    case.next_process().await;
    assert_eq!(case.queued(), [notice_of(&record)]);
}

/// A reminder ends no watch, and is taken back when it holds no longer.
#[tokio::test]
async fn a_reminder_is_told_and_taken_back() {
    let case = Case::new().await;
    let record = case.admitted(ACTOR, TARGET).await;
    let cmid = format!("{}:r1", notice_of(&record));
    let spec = durable::Spec {
        sender: ACTOR,
        owner: record.owner.as_deref(),
        cmid: &cmid,
        kind: PeerNoticeKind::Reminder,
        member_keys: vec![durable::member_key(&record)],
        startup_failure_json: None,
        text: "idle",
        watches: Vec::new(),
    };
    let sent = durable::commit(case.state(), case.store(), &record, spec);
    sent.await.unwrap();
    assert_eq!(case.queued(), std::slice::from_ref(&cmid));
    assert_eq!((case.rows().await.len(), case.leases()), (1, 1));

    let mut reminders = Reminders {
        actors: Some(desk(case.state())),
        ..Reminders::default()
    };
    reminders.track(Reminder::Idle, Vec::new(), Some(cmid.clone()));
    let hub = &case.state().hub;
    reminders.withdraw_all(hub, Some(case.store()), ACTOR).await;
    assert!(case.queued().is_empty());
    let row = case.store().peer_notice(ACTOR, &cmid).await.unwrap();
    assert_eq!(row.unwrap().ledger.state, NoticeDeliveryState::Unknown);
    case.next_process().await;
    assert!(case.queued().is_empty());
    assert_eq!(case.leases(), 1);
}

/// The daily digest is written as its sender does it, and once more because the sender
/// stopped before it noted that.
#[tokio::test]
async fn the_daily_digest_reaches_a_session_with_an_actor_once() {
    let case = Case::new().await;
    let hub = &case.state().hub;
    // As every start does.
    hub.set_residency_store(case.store().clone());
    let cmid = format!("{}signal-digest:d1", crate::agent_model::PEER_NOTICE_PREFIX);
    for _ in 0..2 {
        let commit = recovery::begin_confirmed_notice(hub, ACTOR).await;
        let row = recovery::write_confirmed_notice(hub, &commit, None, &cmid, TEXT).await;
        assert_eq!(row.unwrap(), "");
        drop(commit);
        recovery::wake_confirmed_notice(hub, ACTOR, "");
        case.next_process().await;
        assert_eq!(case.queued(), std::slice::from_ref(&cmid));
    }
}

/// The new session has an actor. Its lease comes first, and the end is told there.
#[tokio::test]
async fn a_watch_moves_to_an_actor_that_takes_over() {
    let case = Case::new().await;
    let record = case.admitted(HUB, TARGET).await;
    assert_eq!(case.leases(), 0);
    let given = hand_over(case.state(), case.store(), &record, ACTOR).await;
    let PeerWatchRetarget::Moved { .. } = given.unwrap() else {
        panic!("it did not move")
    };
    assert_eq!(case.leases(), 1);
    case.next_process().await;
    let mut there = case.rows().await;
    let moved = there.remove(0);
    assert_eq!((moved.sender.as_str(), there.len()), (ACTOR, 0));
    // The same watch twice is one.
    assert_eq!(
        case.store()
            .retarget_peer_watch(&record, TARGET)
            .await
            .unwrap(),
        PeerWatchRetarget::Missing
    );
    case.ends(&moved).await.unwrap();
    case.next_process().await;
    assert_eq!((case.queued(), case.leases()), (vec![notice_of(&moved)], 0));
}

/// The deletion may still be refused after this, so nobody hears that it happened.
#[tokio::test]
async fn a_deletion_drops_only_the_watches_that_the_session_has() {
    let case = Case::new().await;
    let its = case.admitted(ACTOR, TARGET).await;
    let of_another = case.admitted(HUB, ACTOR).await;
    for _ in 0..2 {
        give_up(case.state(), ACTOR).await.unwrap();
        let rows = case.rows().await;
        assert_eq!((rows.len(), case.leases()), (1, 0));
        assert_eq!(rows[0].sender, HUB);
    }
    assert!(is_given_up(case.state(), &its));
    assert!(!is_given_up(case.state(), &of_another));
    case.next_process().await;
    assert!(case.queued().is_empty());
    assert!(case.store().open_peer_notices().await.unwrap().is_empty());
}

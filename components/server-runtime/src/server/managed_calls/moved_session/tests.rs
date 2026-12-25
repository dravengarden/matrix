use std::collections::{BTreeMap, HashSet};

use cowboy::matrix_session_rules::work::NoticeSource;
use parking_lot::Mutex;

use super::*;
use crate::store::fixtures::session;
use crate::store::{NewPeerNotice, PeerNoticeKind};

const DEADLINE: i64 = 1_000;

/// When a command or question fails: before the session took it, or after.
#[derive(Clone, Copy, Debug)]
pub(in crate::server) enum Lost {
    Command,
    Answer,
}

#[derive(Default)]
struct Sessions {
    now_ms: i64,
    refuse: Option<Refusal>,
    /// Operations that were taken. A repeat of one is not answered.
    taken: HashSet<String>,
    leases: BTreeMap<(String, Work), LeaseState>,
    notices: BTreeMap<String, NoticeState>,
    rounds: BTreeMap<String, RoundState>,
    /// How often each prompt or notice was queued.
    queued: Vec<String>,
    fail: Option<(usize, Lost)>,
    /// Its leases end before anybody keeps them.
    late: bool,
}

impl Sessions {
    fn expire(&mut self) {
        if self.now_ms >= DEADLINE {
            for state in self.leases.values_mut() {
                if *state == LeaseState::Granted {
                    *state = LeaseState::Ended;
                }
            }
        }
    }

    fn decide(&mut self, session: &str, command: Command) -> Answer {
        self.expire();
        let refused = self.refuse;
        let mut lease = |work: Work, from: &[LeaseState], to| {
            let state = self.leases.entry((session.to_owned(), work));
            let state = state.or_insert(LeaseState::Ended);
            if from.contains(state) {
                *state = to;
            }
            *state
        };
        match command {
            Command::Lease { work, .. } => {
                if let Some(reason) = refused {
                    return Answer::Refused { reason };
                }
                let key = (session.to_owned(), work);
                self.leases.entry(key).or_insert(LeaseState::Granted);
                Answer::Granted {
                    born_at_ms: 5,
                    clear_generation: 2,
                }
            }
            Command::Keep { work } if self.late => {
                lease(work, &[LeaseState::Granted], LeaseState::Ended);
                Answer::Ended
            }
            Command::Keep { work } => match lease(work, &[LeaseState::Granted], LeaseState::Kept) {
                LeaseState::Kept => Answer::Kept,
                _ => Answer::Ended,
            },
            Command::Cleanup { work } => {
                lease(work, &[LeaseState::Kept], LeaseState::Cleanup);
                Answer::CleaningUp
            }
            Command::End { work } => {
                let open = [LeaseState::Granted, LeaseState::Kept, LeaseState::Cleanup];
                lease(work, &open, LeaseState::Ended);
                Answer::Ended
            }
            Command::Tell { notice, .. } => {
                if let Some(reason) = refused {
                    return Answer::Refused { reason };
                }
                match self.notices.get(&notice) {
                    None => {
                        self.queued.push(notice.clone());
                        self.notices.insert(notice, NoticeState::Waiting);
                        Answer::Queued
                    }
                    Some(NoticeState::Withdrawn) => Answer::Withdrawn,
                    Some(_) => Answer::Cleared,
                }
            }
            Command::Untell { notice } => {
                if let Some(reason) = refused
                    && matches!(reason, Refusal::Deleted | Refusal::Closing)
                {
                    return Answer::Refused { reason };
                }
                let state = self.notices.entry(notice).or_insert(NoticeState::Withdrawn);
                if *state == NoticeState::Waiting {
                    *state = NoticeState::Withdrawn;
                }
                match state {
                    NoticeState::Withdrawn => Answer::Withdrawn,
                    _ => Answer::Late,
                }
            }
            Command::Round { call, .. } => {
                if let Some(reason) = refused {
                    return Answer::Refused { reason };
                }
                match self.rounds.get(&call) {
                    Some(RoundState::NeverStarted) => return Answer::NeverStarted,
                    Some(_) => {}
                    None => {
                        self.queued.push(call.clone());
                        self.rounds.insert(call, RoundState::Waiting);
                    }
                }
                Answer::Taken
            }
            Command::Drop { call } => {
                if let Some(reason) = refused
                    && matches!(reason, Refusal::Deleted | Refusal::Closing)
                {
                    return Answer::Refused { reason };
                }
                let state = self.rounds.entry(call).or_insert(RoundState::NeverStarted);
                if *state == RoundState::Waiting {
                    *state = RoundState::NeverStarted;
                }
                match state {
                    RoundState::NeverStarted => Answer::NeverStarted,
                    _ => Answer::Late,
                }
            }
        }
    }
}

#[derive(Default)]
pub(in crate::server) struct Fake(Mutex<Sessions>);

impl Fake {
    fn failing(at: usize, lost: Lost) -> Self {
        let fake = Self::default();
        fake.0.lock().fail = Some((at, lost));
        fake
    }

    /// From now on: which command fails, what a lease is refused with, and whether it
    /// ends too early.
    pub(in crate::server) fn does(
        &self,
        fail: Option<(usize, Lost)>,
        refuse: Option<Refusal>,
        late: bool,
    ) {
        let mut all = self.0.lock();
        (all.fail, all.refuse, all.late) = (fail, refuse, late);
    }

    pub(in crate::server) fn has_round(&self, call: &str, state: RoundState) {
        self.0.lock().rounds.insert(call.into(), state);
    }

    /// The prompts and notices that were queued.
    pub(in crate::server) fn queued(&self) -> Vec<String> {
        self.0.lock().queued.clone()
    }

    /// How many leases are held now.
    pub(in crate::server) fn held(&self) -> usize {
        let all = self.0.lock();
        let held = |state: &&LeaseState| **state == LeaseState::Kept;
        all.leases.values().filter(held).count()
    }

    fn lost(&self) -> Option<Lost> {
        let mut all = self.0.lock();
        let (left, lost) = all.fail?;
        all.fail = left.checked_sub(1).map(|left| (left, lost));
        (left == 0).then_some(lost)
    }

    fn at(&self, now_ms: i64) {
        let mut all = self.0.lock();
        all.now_ms = now_ms;
        all.expire();
    }

    fn leases(&self) -> Vec<LeaseState> {
        self.0.lock().leases.values().copied().collect()
    }
}

impl Desk for Fake {
    async fn give(&self, session: &str, command: Command) -> Result<Option<Answer>> {
        let lost = self.lost();
        if matches!(lost, Some(Lost::Command)) {
            bail!("the command got lost")
        }
        let mut all = self.0.lock();
        let id = command.operation_id(session);
        let answer = if all.taken.contains(&id) {
            None
        } else {
            let answer = all.decide(session, command);
            if !matches!(answer, Answer::Refused { .. }) {
                all.taken.insert(id);
            }
            Some(answer)
        };
        if lost.is_some() {
            bail!("the answer got lost")
        }
        Ok(answer)
    }

    async fn look(&self, session: &str, items: Look) -> Result<Seen> {
        if self.lost().is_some() {
            bail!("no answer")
        }
        let mut all = self.0.lock();
        all.expire();
        Ok(Seen {
            leases: items
                .leases
                .into_iter()
                .map(|work| all.leases.get(&(session.to_owned(), work)).copied())
                .map(|state| state.unwrap_or(LeaseState::Unknown))
                .collect(),
            notices: items
                .notices
                .iter()
                .map(|id| all.notices.get(id).copied().unwrap_or(NoticeState::Unknown))
                .collect(),
            rounds: items
                .rounds
                .iter()
                .map(|id| all.rounds.get(id).copied().unwrap_or(RoundState::Unknown))
                .collect(),
        })
    }
}

fn call(id: &str) -> Work {
    Work {
        kind: WorkKind::Call,
        id: id.into(),
    }
}

const BOTH: [(&str, Role); 2] = [("parent", Role::Owner), ("child", Role::Participant)];
const NAMES: [&str; 2] = ["parent", "child"];

/// Every place where an admission can break off, a slow start afterwards, and
/// a row that the Store wrote although it reported an error.
#[tokio::test]
async fn a_call_starts_only_while_both_sessions_hold_it() {
    let mut reached = HashSet::new();
    for at in 0..8 {
        for lost in [Lost::Command, Lost::Answer] {
            for (slow, unclear) in [(false, false), (true, false), (false, true), (true, true)] {
                let desk = Fake::failing(at, lost);
                let row = Mutex::new(false);
                let admitted = admit(&desk, &call("c"), &BOTH, DEADLINE, async |grants| {
                    assert_eq!(grants.len(), 2);
                    assert_eq!(grants[0].born_at_ms, 5);
                    *row.lock() = true;
                    if unclear {
                        bail!("the commit was not answered")
                    }
                    Ok(Recorded::Yes(()))
                })
                .await;
                let recorded = *row.lock();
                desk.0.lock().fail = None;
                let started = match admitted {
                    Ok(Admitted::Ready(())) => true,
                    Ok(other) => panic!("{other:?}"),
                    Err(_) => {
                        // The next start of the Controller finds the row, or not.
                        if slow {
                            desk.at(DEADLINE);
                        }
                        recorded && keep(&desk, &call("c"), &NAMES).await.unwrap()
                    }
                };
                desk.at(DEADLINE);
                let leases = desk.leases();
                let case = format!("{at} {lost:?} slow {slow} unclear {unclear}");
                if started {
                    assert_eq!(leases, [LeaseState::Kept; 2], "{case}");
                    // A repeat says the same.
                    assert!(keep(&desk, &call("c"), &NAMES).await.unwrap());
                } else {
                    let open = leases.iter().any(|state| *state != LeaseState::Ended);
                    assert!(!open, "{case}: {leases:?}");
                }
                reached.insert((recorded, started));
            }
        }
    }
    assert_eq!(reached.len(), 3, "{reached:?}");
}

#[tokio::test]
async fn an_admission_that_is_refused_leaves_no_lease() {
    let desk = Fake::default();
    let [a, b, c] = ["a", "b", "c"].map(call);
    desk.0.lock().refuse = Some(Refusal::Trashed);
    let refused = admit(&desk, &a, &BOTH, DEADLINE, async |_| Ok(Recorded::Yes(())));
    assert_eq!(
        refused.await.unwrap(),
        Admitted::Refused {
            holder: 0,
            reason: Refusal::Trashed
        },
        "nothing is recorded"
    );
    desk.0.lock().refuse = None;
    let refused = admit(&desk, &b, &BOTH, DEADLINE, async |_| {
        Ok(Recorded::No("limit"))
    });
    assert_eq!(refused.await.unwrap(), Admitted::NotRecorded("limit"));
    let late = admit(&desk, &c, &BOTH, DEADLINE, async |_| {
        desk.at(DEADLINE);
        Ok(Recorded::Yes(()))
    });
    assert_eq!(late.await.unwrap(), Admitted::TooLate(()));
    assert!(
        desk.leases()
            .iter()
            .all(|state| *state == LeaseState::Ended)
    );
}

pub(in crate::server) const NOTICE: &str = "session-notice:child:p";

pub(in crate::server) async fn waiting() -> (Store, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    store.insert_session(&session("parent")).await.unwrap();
    let notice = NewPeerNotice {
        completion_id: NOTICE.into(),
        parent_session_id: "parent".into(),
        notice_kind: PeerNoticeKind::Single,
        membership_available: true,
        member_keys: vec!["child:p".into()],
        startup_failure_json: None,
        clear_generation: 0,
        notice_text: "done".into(),
        now_ms: 1,
    };
    store.record_told_peer_notice(&notice, &[]).await.unwrap();
    (store, dir)
}

pub(in crate::server) async fn row(store: &Store) -> (NoticeDeliveryState, Option<String>) {
    let row = store.peer_notice("parent", NOTICE).await.unwrap().unwrap();
    (row.ledger.state, row.ledger.reason)
}

pub(in crate::server) fn told_notice() -> Command {
    Command::Tell {
        notice: NOTICE.into(),
        text: "done".into(),
        source: NoticeSource::SessionNotice,
        clear_generation: Some(0),
        ends: None,
    }
}

#[tokio::test]
async fn a_notice_is_queued_once_wherever_the_answer_got_lost() {
    for at in 0..3 {
        for lost in [Lost::Command, Lost::Answer] {
            let (store, _dir) = waiting().await;
            let desk = Fake::failing(at, lost);
            let first = tell(&desk, &store, "parent", told_notice(), 2).await;
            assert_eq!(first.is_err(), at < 2);
            assert_eq!(store.waiting_notices("parent").await.unwrap(), [NOTICE]);
            desk.0.lock().fail = None;
            for _ in 0..2 {
                let again = tell(&desk, &store, "parent", told_notice(), 2).await;
                assert_eq!(again.unwrap(), Told::Queued);
            }
            assert_eq!(desk.0.lock().queued, [NOTICE]);
        }
    }
}

#[tokio::test]
async fn a_row_ends_as_its_session_says() {
    use NoticeDeliveryState::{Consumed, Enqueued, Unknown};
    for (state, result, end) in [
        (NoticeState::Waiting, Told::Queued, (Enqueued, None)),
        (NoticeState::Sending, Told::Queued, (Enqueued, None)),
        (
            NoticeState::Sent { turn_over: false },
            Told::Queued,
            (Enqueued, None),
        ),
        (
            NoticeState::Unconfirmed,
            Told::Over,
            (Unknown, Some("dispatch_unconfirmed")),
        ),
        (
            NoticeState::Dropped,
            Told::Over,
            (Consumed, Some("session_cleared")),
        ),
        (
            NoticeState::Withdrawn,
            Told::Over,
            (Unknown, Some("withdrawn")),
        ),
    ] {
        let (store, _dir) = waiting().await;
        let desk = Fake::default();
        desk.0.lock().notices.insert(NOTICE.into(), state);
        for _ in 0..2 {
            let told = tell(&desk, &store, "parent", told_notice(), 2).await;
            assert_eq!(told.unwrap(), result);
        }
        assert_eq!(row(&store).await, (end.0, end.1.map(str::to_owned)));
        assert!(desk.0.lock().queued.is_empty(), "{state:?} is not queued");
    }

    // Its rows decide once the turn is over. Unread rows decide nothing.
    let (store, _dir) = waiting().await;
    let desk = Fake::default();
    let over = NoticeState::Sent { turn_over: true };
    desk.0.lock().notices.insert(NOTICE.into(), over);
    let unread = tell(&desk, &store, "parent", told_notice(), 2).await;
    assert!(unread.is_err(), "the transcript is not in the ledger");
    assert_eq!(row(&store).await, (Enqueued, None));

    let (store, _dir) = waiting().await;
    let desk = Fake::default();
    desk.0.lock().refuse = Some(Refusal::Reserved);
    let told_now = tell(&desk, &store, "parent", told_notice(), 2).await;
    assert_eq!(told_now.unwrap(), Told::Later);
    assert_eq!(row(&store).await.0, Enqueued);
    desk.0.lock().refuse = Some(Refusal::Deleted);
    let told_now = tell(&desk, &store, "parent", told_notice(), 2).await;
    assert_eq!(told_now.unwrap(), Told::Over);
    assert_eq!(row(&store).await.0, Unknown);
}

#[tokio::test]
async fn a_result_that_was_read_takes_only_a_waiting_notice_back() {
    let read = (NoticeDeliveryState::Consumed, "result_read");
    for (state, taken) in [(NoticeState::Waiting, true), (NoticeState::Sending, false)] {
        for lost in [None, Some(Lost::Command), Some(Lost::Answer)] {
            let (store, _dir) = waiting().await;
            let desk = Fake::default();
            desk.0.lock().notices.insert(NOTICE.into(), state);
            desk.0.lock().fail = lost.map(|lost| (0, lost));
            let first = untell(&desk, &store, "parent", NOTICE, read, 2).await;
            assert_eq!(first.is_err(), lost.is_some());
            if first.is_err() {
                assert_eq!(row(&store).await.0, NoticeDeliveryState::Enqueued);
            }
            let again = untell(&desk, &store, "parent", NOTICE, read, 2).await;
            assert_eq!(again.unwrap(), taken);
            let consumed = row(&store).await.0 == NoticeDeliveryState::Consumed;
            assert_eq!(consumed, taken);
        }
    }
    // Taken back before the session heard of it: it is not queued later.
    let (store, _dir) = waiting().await;
    let desk = Fake::default();
    assert!(
        untell(&desk, &store, "parent", NOTICE, read, 2)
            .await
            .unwrap()
    );
    tell(&desk, &store, "parent", told_notice(), 3)
        .await
        .unwrap();
    assert!(desk.0.lock().queued.is_empty());
}

#[tokio::test]
async fn the_prompt_of_a_call_is_queued_once() {
    for at in 0..3 {
        for lost in [Lost::Command, Lost::Answer] {
            let desk = Fake::failing(at, lost);
            assert_eq!(round(&desk, "child", "c", "do it").await.is_err(), at < 2);
            desk.0.lock().fail = None;
            for _ in 0..2 {
                let state = round(&desk, "child", "c", "do it").await.unwrap();
                assert_eq!(state, Round::Waiting);
            }
            assert_eq!(desk.0.lock().queued, ["c"]);
        }
    }
    for (state, seen) in [
        (
            RoundState::Unconfirmed { from_seq: Some(4) },
            Round::Unconfirmed { from_seq: Some(4) },
        ),
        (
            RoundState::Started { from_seq: 0 },
            Round::Started { from_seq: 0 },
        ),
        (RoundState::NeverStarted, Round::NeverStarted),
    ] {
        let desk = Fake::default();
        desk.0.lock().rounds.insert("c".into(), state);
        assert_eq!(round(&desk, "child", "c", "do it").await.unwrap(), seen);
        assert!(
            desk.0.lock().queued.is_empty(),
            "{state:?} is not sent again"
        );
    }
}

#[tokio::test]
async fn a_cancelled_prompt_never_starts() {
    let desk = Fake::default();
    desk.0.lock().refuse = Some(Refusal::Reserved);
    let state = round(&desk, "child", "c", "do it").await;
    assert_eq!(state.unwrap(), Round::Later);
    desk.0.lock().refuse = Some(Refusal::NoLease);
    let state = round(&desk, "child", "c", "do it").await;
    assert_eq!(state.unwrap(), Round::Refused(Refusal::NoLease));
    desk.0.lock().refuse = None;
    desk.0.lock().fail = Some((0, Lost::Answer));
    assert!(drop_round(&desk, "child", "c").await.is_err());
    assert!(drop_round(&desk, "child", "c").await.unwrap());
    let state = round(&desk, "child", "c", "do it").await;
    assert_eq!(state.unwrap(), Round::NeverStarted);
    assert!(desk.0.lock().queued.is_empty());

    let started = RoundState::Started { from_seq: 3 };
    desk.0.lock().rounds.insert("d".into(), started);
    assert!(!drop_round(&desk, "child", "d").await.unwrap());
}

/// Another command may overtake the look before it.
#[tokio::test]
async fn an_answer_that_ends_it_counts_like_the_state() {
    struct Blind(Fake);
    impl Desk for Blind {
        async fn give(&self, session: &str, command: Command) -> Result<Option<Answer>> {
            self.0.give(session, command).await
        }
        async fn look(&self, _: &str, items: Look) -> Result<Seen> {
            Ok(Seen {
                leases: vec![],
                notices: vec![NoticeState::Unknown; items.notices.len()],
                rounds: vec![RoundState::Unknown; items.rounds.len()],
            })
        }
    }
    let read = (NoticeDeliveryState::Consumed, "result_read");
    let (store, _dir) = waiting().await;
    let desk = Blind(Fake::default());
    let all = &desk.0.0;
    all.lock()
        .notices
        .insert(NOTICE.into(), NoticeState::Withdrawn);
    all.lock()
        .rounds
        .insert("c".into(), RoundState::NeverStarted);
    let state = tell(&desk, &store, "parent", told_notice(), 2).await;
    assert_eq!(state.unwrap(), Told::Over);
    let state = round(&desk, "child", "c", "do it").await;
    assert_eq!(state.unwrap(), Round::NeverStarted);

    // Nothing is certain about a session that is gone, or not yet.
    all.lock().refuse = Some(Refusal::Deleted);
    assert!(!drop_round(&desk, "child", "d").await.unwrap());
    assert!(
        !untell(&desk, &store, "parent", "session-notice:x", read, 2)
            .await
            .unwrap()
    );
    all.lock().refuse = Some(Refusal::Closing);
    assert!(drop_round(&desk, "child", "d").await.is_err());
    let state = untell(&desk, &store, "parent", "session-notice:x", read, 2);
    assert!(state.await.is_err());
    assert!(all.lock().queued.is_empty());
}

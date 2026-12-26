//! The row of a notice in the main Store follows what the actor of its session heard
//! later. A real actor, a real ledger and a real Store.
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;
use crate::{
    actor_ledger::Connection,
    matrix_session_rules::{
        queue::Drain,
        work::{Answer, Look, NoticeState, Seen},
    },
    server::{
        delivery_checks::ChangedNotice,
        managed_calls::moved_session::{
            self as moved, Told,
            follow::{Follower, Waiting},
            project::{project, repair, repair_all},
        },
    },
    store::NoticeDeliveryState,
};

const NOTICE: &str = "bg-command-notice:c";
const TEXT: &str = "the command is over";
const NOW: i64 = 9_000;

type Row = (String, Option<String>);

/// The way to the actor of [`S`].
struct Way<'a>(&'a Host);

impl moved::Desk for Way<'_> {
    async fn give(&self, session: &str, command: ToSession) -> Result<Option<Answer>> {
        static OPS: AtomicU64 = AtomicU64::new(0);
        let op = OPS.fetch_add(1, Ordering::Relaxed);
        let op = format!("session/{session}/way/{op}");
        let command = Command::Work {
            command,
            open: false,
            unread: false,
            context: Ctx::Open,
        };
        let turn = Turn {
            component: Some("session"),
            input: serde_json::to_value(command)?,
            ..request(self.0.ledger().epoch(), "session:sess-1", &op, 0)
        };
        let reply = self.0.turn_reply(&turn, None).await?.reply;
        match reply.map(serde_json::from_value).transpose()? {
            Some(Reply::Worked { answer }) => Ok(answer),
            other => anyhow::bail!("{other:?}"),
        }
    }

    async fn look(&self, session: &str, items: Look) -> Result<Seen> {
        let of = |id: &String| {
            let read = |db: &Connection| rows::notice(db, session, id);
            let row = self.0.ledger().read(read)?;
            let state = row.map(|row| NoticeState::of_row(&row.state).unwrap());
            anyhow::Ok(state.unwrap_or(NoticeState::Unknown))
        };
        Ok(Seen {
            leases: Vec::new(),
            notices: items.notices.iter().map(of).collect::<Result<_>>()?,
            rounds: Vec::new(),
        })
    }
}

impl Desk {
    /// Its actor has the session, and a command of it is over.
    async fn with_notice() -> Self {
        let desk = Self::new(Seed::default()).await;
        desk.moves().to_actor(S).await.unwrap();
        desk.record(NOTICE).await;
        desk
    }

    async fn record(&self, notice: &str) {
        let command = notice.strip_prefix("bg-command-notice:").unwrap();
        self.command_is_over(command, TEXT).await;
    }

    /// What the follower of commands does with it.
    async fn followed(&self, follower: &Follower, notice: &str) {
        let waiting = Waiting {
            id: notice.into(),
            text: TEXT.into(),
            source: NoticeSource::BackgroundCommand,
            clear_generation: Some(0),
        };
        let stored = async || Ok(());
        let way = Way(&self.host);
        let told = follower.tell(&way, &self.store, S, waiting, None, stored);
        assert!(told.await.unwrap());
    }

    /// It leaves, also if it came back before.
    async fn leaves(&mut self) -> u64 {
        for by in [Drain::Automatic, Drain::WorkerBack] {
            let drain = Rule::Drain {
                by,
                row: None,
                revive: true,
            };
            if self.state().sent.is_none() {
                self.give(drain, None).await.unwrap();
            }
        }
        self.state().sent.unwrap().epoch
    }

    /// The notice left, and nobody knows whether it arrived. Its row says so.
    async fn unconfirmed(&mut self, follower: &Follower) -> u64 {
        self.followed(follower, NOTICE).await;
        let epoch = self.leaves().await;
        self.give(Rule::Unconfirmed { epoch }, None).await.unwrap();
        self.followed(follower, NOTICE).await;
        assert_eq!(self.main_row(NOTICE).await, doubt());
        epoch
    }

    /// Its Machine proves that no agent had it.
    async fn returned(&mut self, epoch: u64) {
        let returned = Rule::Returned {
            epoch,
            keeps_request: false,
            passes: false,
            reason: None,
        };
        self.give(returned, None).await.unwrap();
    }

    async fn main_row(&self, notice: &str) -> Row {
        let row = self.store.told_row(S, notice).await.unwrap().unwrap();
        (row.state.code().to_owned(), row.reason)
    }

    fn actor_row(&self) -> rows::Notice {
        let read = |db: &Connection| rows::notice(db, S, NOTICE);
        self.host.ledger().read(read).unwrap().unwrap()
    }

    fn changed(&self) -> ChangedNotice {
        ChangedNotice {
            session: S.into(),
            generation: self.owned().unwrap(),
            notice: NOTICE.into(),
            revision: self.actor_row().revision,
        }
    }

    async fn project(&self, changed: &ChangedNotice) -> Result<Option<u64>> {
        project(self.host.ledger(), &self.store, changed, NOW).await
    }

    async fn repair(&self) -> Result<()> {
        repair(self.host.ledger(), &self.store, S, NOW).await
    }

    /// Everything about the row, also when it was changed.
    async fn exact(&self) -> String {
        format!("{:?}", self.store.told_row(S, NOTICE).await.unwrap())
    }

    /// The Controller is gone, and a new one opens the same files.
    async fn restarted(self) -> Self {
        self.stop.send_replace(true);
        drop(self.hub);
        self.writer.await.unwrap();
        drop((self.router, self.host, self.store));
        let store = store(self.dir.path()).await;
        store.runs_session_actors();
        let home = self.dir.path().join("home");
        store.settle_session_marks(Some(home), None).await.unwrap();
        let desk = Self {
            // The ledger knows the operations from before.
            ops: self.ops,
            ..Self::open(store, self.dir).await
        };
        let hub = &desk.hub;
        restore_hub_from_store(&desk.store, hub).await.unwrap();
        let reports = Reports::new(Arc::clone(&desk.host), SCOPE.to_owned(), hub.clone());
        reports.show_all().unwrap();
        let awaited = hub.awaited_actors();
        let there = awaited.iter().filter(|(_, there)| *there);
        hub.admit_left_out(there.map(|(session, _)| session.as_str()));
        desk.flushed().await;
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![worker(S, "running")]);
        desk.router.install("local".into(), runtime);
        desk
    }
}

fn waits() -> Row {
    ("enqueued".into(), None)
}

fn doubt() -> Row {
    ended("unknown", "dispatch_unconfirmed")
}

fn ended(state: &str, reason: &str) -> Row {
    (state.into(), Some(reason.into()))
}

/// How often the notice stands in the queue of its actor, or is on its way.
fn copies(state: &State) -> usize {
    let its = |cmid: &Option<String>| cmid.as_deref() == Some(NOTICE);
    let queued = state.queue.iter().filter(|item| its(&item.cmid)).count();
    let sent = state.sent.as_ref().filter(|sent| its(&sent.item.cmid));
    queued + usize::from(sent.is_some())
}

/// The row ended in doubt, and then the notice certainly came back: before its turn
/// was over, and after it seemed so.
#[tokio::test]
async fn delivery_a4_projection_follows_a_late_proved_return() {
    for came_back in [false, true] {
        let mut desk = Desk::with_notice().await;
        let follower = Follower::default();
        let epoch = desk.unconfirmed(&follower).await;
        if came_back {
            let arrived = Rule::Delivered {
                epoch,
                from_seq: None,
            };
            desk.give(arrived, None).await.unwrap();
            let over = Rule::Over { epoch: Some(epoch) };
            desk.give(over, None).await.unwrap();
            let back = Rule::CameBack {
                epoch,
                new: New {
                    id: NOTICE.into(),
                    cmid: Some(NOTICE.into()),
                    kind: Kind::Notice,
                    text: Given::Given,
                },
                origin: None,
                by: None,
                parked: false,
                stored: None,
            };
            desk.give(back, Some(TEXT)).await.unwrap();
        } else {
            desk.returned(epoch).await;
        }
        assert_eq!(desk.actor_row().state, "waiting");
        // The look for notices that wait does not find it.
        assert!(desk.store.waiting_notices(S).await.unwrap().is_empty());
        assert_eq!(desk.main_row(NOTICE).await, doubt());

        let changed = desk.changed();
        let state = desk.state();
        let followed = desk.project(&changed).await.unwrap();
        assert_eq!(followed, Some(changed.revision));
        assert_eq!(desk.main_row(NOTICE).await, waits());
        assert_eq!(desk.store.waiting_notices(S).await.unwrap(), [NOTICE]);
        // The same again changes nothing at all.
        let exact = desk.exact().await;
        desk.project(&changed).await.unwrap();
        desk.repair().await.unwrap();
        desk.followed(&follower, NOTICE).await;
        assert_eq!(desk.exact().await, exact);
        assert_eq!(desk.state(), state, "nothing was told or sent");
        assert_eq!(copies(&state), 1);

        // It leaves again as the same notice, and its row follows it, although the
        // follower had finished with it once.
        let epoch = desk.leaves().await;
        desk.give(Rule::Unconfirmed { epoch }, None).await.unwrap();
        desk.followed(&follower, NOTICE).await;
        assert_eq!(desk.main_row(NOTICE).await, doubt());
        assert_eq!(copies(&desk.state()), 1);
        desk.end().await;
    }
}

/// Nobody reported the change, or nobody heard that the row was written.
#[tokio::test]
async fn delivery_a4_projection_needs_only_the_committed_rows() {
    for written in [false, true] {
        let mut desk = Desk::with_notice().await;
        let epoch = desk.unconfirmed(&Follower::default()).await;
        desk.returned(epoch).await;
        if written {
            _ = desk.project(&desk.changed()).await;
        }
        let state = desk.state();
        for start in 0..2 {
            desk = desk.restarted().await;
            let held = repair_all(desk.host.ledger(), &desk.store, NOW).await;
            assert!(held.unwrap().is_empty());
            assert_eq!(desk.main_row(NOTICE).await, waits(), "start {start}");
            assert_eq!(desk.state(), state, "nothing was told or sent");
        }
        // The other way round: the actor committed a doubt that nobody heard of.
        let epoch = desk.leaves().await;
        desk.give(Rule::Unconfirmed { epoch }, None).await.unwrap();
        desk = desk.restarted().await;
        desk.repair().await.unwrap();
        assert_eq!(desk.main_row(NOTICE).await, doubt());
        desk.end().await;
    }
}

/// The first prompt of an actor can leave before the start has compared every row.
#[tokio::test]
async fn delivery_a4_projection_comes_before_the_first_dispatch() {
    let mut desk = Desk::with_notice().await;
    let epoch = desk.unconfirmed(&Follower::default()).await;
    desk.returned(epoch).await;
    desk = desk.restarted().await;
    desk.repair().await.unwrap();
    assert_eq!(desk.main_row(NOTICE).await, waits(), "before it leaves");
    let epoch = desk.leaves().await;
    let arrived = Rule::Delivered {
        epoch,
        from_seq: None,
    };
    desk.give(arrived, None).await.unwrap();
    let (exact, state) = (desk.exact().await, desk.state());
    let held = repair_all(desk.host.ledger(), &desk.store, NOW).await;
    assert!(held.unwrap().is_empty());
    assert_eq!(desk.exact().await, exact);
    assert_eq!(desk.state(), state);
    desk.end().await;
}

/// An older report comes last, or at the same time as a newer one.
#[tokio::test]
async fn delivery_a4_projection_lets_the_newer_word_win() {
    let mut desk = Desk::with_notice().await;
    let epoch = desk.unconfirmed(&Follower::default()).await;
    let older = desk.changed();
    desk.returned(epoch).await;
    let newer = desk.changed();
    assert!(newer.revision > older.revision);
    let before = desk.store.told_row(S, NOTICE).await.unwrap().unwrap();
    let both = tokio::join!(desk.project(&older), desk.project(&newer));
    assert_eq!(both.0.unwrap(), Some(newer.revision));
    assert_eq!(both.1.unwrap(), Some(newer.revision));
    assert_eq!(desk.main_row(NOTICE).await, waits());
    // Whoever read the row before that writes nothing any more.
    let withdrawn = (NoticeDeliveryState::Unknown, Some("withdrawn"));
    let store = &desk.store;
    let late = store.change_told_row(S, NOTICE, &before, withdrawn, NOW);
    assert!(!late.await.unwrap());
    // Nobody knows a revision that the ledger does not have.
    let future = ChangedNotice {
        revision: newer.revision + 1,
        ..newer.clone()
    };
    assert!(desk.project(&future).await.is_err());
    // Another ownership says nothing.
    let other = ChangedNotice {
        generation: newer.generation + 1,
        ..newer
    };
    assert_eq!(desk.project(&other).await.unwrap(), None);
    assert_eq!(desk.main_row(NOTICE).await, waits());
    desk.end().await;
}

/// A row with a proven end, or with an end that another cause gave it, stays.
#[tokio::test]
async fn delivery_a4_projection_wakes_nothing_that_has_an_end() {
    for (change, stays) in [
        (
            "state='consumed', reason='result_read'",
            ended("consumed", "result_read"),
        ),
        ("reason='withdrawn'", ended("unknown", "withdrawn")),
        (
            "reason='superseded_by_user_turn'",
            ended("unknown", "superseded_by_user_turn"),
        ),
        ("reason='handed_off'", ended("unknown", "handed_off")),
        (
            "state='accepted', reason=NULL, echo_seq=4",
            ("accepted".into(), None),
        ),
        ("echo_seq=4", doubt()),
    ] {
        let mut desk = Desk::with_notice().await;
        let epoch = desk.unconfirmed(&Follower::default()).await;
        desk.returned(epoch).await;
        let before = desk.store.told_row(S, NOTICE).await.unwrap().unwrap();
        // This comes while a repair is between its look and its write.
        desk.sql(&format!(
            "UPDATE background_command_notices SET {change} WHERE completion_id='{NOTICE}'"
        ))
        .await;
        let again = (NoticeDeliveryState::Enqueued, None);
        let store = &desk.store;
        let late = store.change_told_row(S, NOTICE, &before, again, NOW);
        assert!(!late.await.unwrap(), "{change}");
        let exact = desk.exact().await;
        desk.project(&desk.changed()).await.unwrap();
        desk.repair().await.unwrap();
        assert_eq!(desk.exact().await, exact, "{change}");
        assert_eq!(desk.main_row(NOTICE).await, stays);
        desk.end().await;
    }
}

/// The session took the notice back after all, so its row does not wait again.
#[tokio::test]
async fn delivery_a4_projection_keeps_a_notice_that_was_taken_back() {
    let mut desk = Desk::with_notice().await;
    let epoch = desk.unconfirmed(&Follower::default()).await;
    let notice = NOTICE.to_owned();
    desk.ask(ToSession::Untell { notice }).await;
    desk.returned(epoch).await;
    assert_eq!(desk.actor_row().state, "withdrawn");
    desk.repair().await.unwrap();
    assert_eq!(desk.main_row(NOTICE).await, ended("unknown", "withdrawn"));
    assert!(desk.store.waiting_notices(S).await.unwrap().is_empty());
    assert_eq!(copies(&desk.state()), 0);
    desk.end().await;
}

/// The two sides contradict each other. Nothing changes, and the error tells the
/// caller to hold the session.
#[tokio::test]
async fn delivery_a4_projection_holds_on_a_contradiction() {
    let key = format!("{}{S}", crate::session_import::MARK);
    let marked = |mark: Value| format!("UPDATE settings SET value='{mark}' WHERE key='{key}'");
    for broken in [
        "UPDATE background_command_notices SET clear_generation=3".to_owned(),
        marked(json!({"state": "moved", "generation": 9})),
        marked(json!({"state": "moving", "generation": 1})),
        format!("DELETE FROM settings WHERE key='{key}'"),
    ] {
        let mut desk = Desk::with_notice().await;
        let epoch = desk.unconfirmed(&Follower::default()).await;
        desk.returned(epoch).await;
        desk.sql(&broken).await;
        let exact = desk.exact().await;
        assert!(desk.repair().await.is_err(), "{broken}");
        assert!(desk.project(&desk.changed()).await.is_err(), "{broken}");
        assert_eq!(desk.exact().await, exact, "{broken}");
        let held = repair_all(desk.host.ledger(), &desk.store, NOW).await;
        let held: Vec<_> = held.unwrap().into_iter().map(|(id, _)| id).collect();
        assert_eq!(held, [S], "{broken}");
        desk.end().await;
    }
}

/// One that waits as it should, and one that this actor was never told of.
#[tokio::test]
async fn delivery_a4_projection_leaves_every_other_notice_alone() {
    const OPEN: &str = "bg-command-notice:open";
    const UNTOLD: &str = "bg-command-notice:untold";
    let mut desk = Desk::with_notice().await;
    let epoch = desk.unconfirmed(&Follower::default()).await;
    for notice in [OPEN, UNTOLD] {
        desk.record(notice).await;
    }
    desk.followed(&Follower::default(), OPEN).await;
    let old = format!(
        "UPDATE background_command_notices SET state='unknown', reason='dispatch_unconfirmed'
         WHERE completion_id='{UNTOLD}'"
    );
    desk.sql(&old).await;
    desk.returned(epoch).await;
    desk.repair().await.unwrap();
    assert_eq!(desk.main_row(NOTICE).await, waits());
    assert_eq!(desk.main_row(OPEN).await, waits(), "an ordinary one");
    assert_eq!(desk.main_row(UNTOLD).await, doubt(), "never told here");
    let wrong = ChangedNotice {
        notice: UNTOLD.into(),
        ..desk.changed()
    };
    assert_eq!(desk.project(&wrong).await.unwrap(), None);
    desk.end().await;
}

/// The first answer of its session is old when it arrives.
struct Late<'a>(Way<'a>, AtomicU64);

impl moved::Desk for Late<'_> {
    async fn give(&self, _: &str, _: ToSession) -> Result<Option<Answer>> {
        anyhow::bail!("nothing is told again")
    }

    async fn look(&self, session: &str, items: Look) -> Result<Seen> {
        let mut seen = self.0.look(session, items).await?;
        if self.1.fetch_add(1, Ordering::Relaxed) == 0 {
            seen.notices = vec![NoticeState::Unconfirmed];
        }
        Ok(seen)
    }
}

#[tokio::test]
async fn delivery_a4_projection_sees_a_change_during_the_follow() {
    let mut desk = Desk::with_notice().await;
    desk.followed(&Follower::default(), NOTICE).await;
    let epoch = desk.leaves().await;
    desk.returned(epoch).await;
    let tell = ToSession::Tell {
        notice: NOTICE.into(),
        text: TEXT.into(),
        source: NoticeSource::BackgroundCommand,
        clear_generation: Some(0),
        ends: None,
    };
    let late = Late(Way(&desk.host), AtomicU64::new(0));
    let told = moved::tell(&late, &desk.store, S, tell, NOW).await;
    assert_eq!(told.unwrap(), Told::Over);
    assert_eq!(desk.main_row(NOTICE).await, waits());
    desk.end().await;
}

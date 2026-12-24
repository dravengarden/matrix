//! A Clear, with both kinds of sessions and a worker in a turn. The main Store
//! is this test, so it says when the transcript is empty.
use tokio::{net::UnixStream, sync::watch, task::JoinHandle};

use super::*;
use crate::{
    core::{PersistenceHealth, StoreReceiver, StoreSink, StoreWrite},
    server::{peer_notices::tests::worker, send_delivery::tests::connect_workers},
};

struct Cleared {
    desk: Desk,
    writes: StoreReceiver,
    _worker: UnixStream,
    _stop: watch::Sender<bool>,
    reports: JoinHandle<()>,
}

pub(super) async fn soon<T>(what: &str, wait: impl Future<Output = T>) -> T {
    let limit = std::time::Duration::from_secs(30);
    let ended = tokio::time::timeout(limit, wait).await;
    ended.unwrap_or_else(|_| panic!("{what}"))
}

pub(super) async fn until(what: &str, done: impl Fn() -> bool) {
    let wait = async {
        while !done() {
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
    };
    soon(what, wait).await;
}

impl Cleared {
    /// Both sessions are in a turn, and two prompts wait in each.
    async fn new() -> Self {
        let health = Arc::new(PersistenceHealth::default());
        let (sink, writes) = StoreSink::channel(4096, health);
        let fixture = document_fixture_with_hub(Hub::with_store(Some(sink))).await;
        let mut desk = Desk::with(fixture, "default", "test-native").await;
        let hub = desk.hub().clone();
        let reports = Reports::new(Arc::clone(&desk.host), SCOPE.into(), hub.clone());
        let (stop, stopped) = watch::channel(false);
        let reports = tokio::spawn(reports.run(stopped));
        let workers = [HUB, ACTOR].map(|id| {
            let mut snapshot = worker(id, "busy");
            snapshot.current_turn_id = Some("turn-1".into());
            snapshot
        });
        let (_, peer) = connect_workers(&desk.fixture, workers.into()).await;
        for session in [HUB, ACTOR] {
            until("a turn", || hub.status(session) == Some(Status::Busy)).await;
            assert!(hub.session_has_in_flight_prompt(session));
            for cmid in ["a", "b"] {
                assert!(desk.ask(session, &submit(cmid)).await);
            }
        }
        until("the actor hears of the turn", || {
            state_of(&desk.host, ACTOR).flight.taken
        })
        .await;
        assert_eq!(desk.seen(HUB), desk.seen(ACTOR));
        Self {
            desk,
            writes,
            _worker: peer,
            _stop: stop,
            reports,
        }
    }

    async fn clear(&mut self, session: &str) -> u64 {
        let clear = json!({"type": "reset_session"});
        assert!(self.desk.ask(session, &clear).await);
        self.write().await
    }

    /// The Clear that the main Store has to commit.
    async fn write(&mut self) -> u64 {
        let next = async {
            loop {
                let write = self.writes.recv().await.expect("the queue is open");
                if let StoreWrite::ClearEvents {
                    ack_id: Some(id), ..
                } = write
                {
                    return id;
                }
            }
        };
        soon("a Clear", next).await
    }

    fn answer(&self, id: u64, said: Result<bool, String>) {
        self.desk.hub().store_ack_sink().complete(id, said);
    }

    async fn end(self) {
        self.reports.abort();
        self.desk.host.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn a_clear_holds_the_queue_until_the_transcript_is_empty() {
    let mut test = Cleared::new().await;
    let hub = test.desk.hub().clone();
    for session in [HUB, ACTOR] {
        let id = test.clear(session).await;
        // Even a session that could take a prompt sends none now.
        hub.set_status(session, Status::Running, None);
        assert!(test.desk.ask(session, &submit("c")).await);
        assert_eq!(test.desk.ids(session, "queue").len(), 3, "{session}");
        assert!(test.desk.left.try_recv().is_err());
        if session == ACTOR {
            assert!(test.desk.state().clear.is_some());
            // A second one is refused. In the Hub it waits and clears again.
            let clear = json!({"type": "reset_session"});
            assert!(test.desk.ask(session, &clear).await);
            let refused = |frame: &FanoutFrame| match frame.outbound() {
                Outbound::Error { message, .. } => message.contains("unavailable for Clear"),
                _ => false,
            };
            let heard = async { while !refused(&test.desk.heard.recv().await.unwrap()) {} };
            soon("the refusal", heard).await;
        }
        test.answer(id, Ok(true));
        until("the Clear is over", || !hub.clear_pending(session)).await;
    }
    until("the actor hears that", || test.desk.state().clear.is_none()).await;
    // The turn that ran is over, and a new worker is ready.
    for session in [HUB, ACTOR] {
        hub.set_status(session, Status::Starting, None);
        hub.set_status(session, Status::Running, None);
    }
    let first = soon("the first prompt", test.desk.left.recv()).await;
    assert_eq!(first.unwrap().text, "text of a");
    let sent = || test.desk.state().sent.and_then(|sent| sent.item.cmid);
    until("the actor sends it", || sent().as_deref() == Some("a")).await;
    // The Hub shows it only after the actor has it.
    until("the Hub shows it", || {
        test.desk.ids(ACTOR, "queue").len() == 2
    })
    .await;
    assert_eq!(test.desk.seen(HUB), test.desk.seen(ACTOR));
    assert_eq!(test.desk.scalar("SELECT count(*) FROM effects"), 1);
    test.end().await;
}

/// The conversation stays, and so does the turn.
#[tokio::test]
async fn a_clear_that_fails_changes_nothing_and_lets_the_queue_go_on() {
    let mut test = Cleared::new().await;
    let hub = test.desk.hub().clone();
    let before = test.desk.seen(ACTOR);
    // The actor does not take it.
    test.desk.fail(&[Fault::Before, Fault::Before]);
    let clear = json!({"type": "reset_session"});
    assert!(test.desk.ask(ACTOR, &clear).await);
    until("it was asked", || {
        test.desk.commands.faults.lock().is_empty()
    })
    .await;
    assert!(!hub.clear_pending(ACTOR));
    // Nobody knows. It is taken back.
    test.desk.fail(&[Fault::After, Fault::Before, Fault::Gone]);
    assert!(test.desk.ask(ACTOR, &clear).await);
    // The second try has to fail too, or the actor has said that it began.
    let gone = || test.desk.commands.faults.lock().len() < 2;
    until("nobody knows", gone).await;
    assert!(test.desk.state().clear.is_some());
    test.desk.commands.faults.lock().clear();
    until("it is taken back", || test.desk.state().clear.is_none()).await;
    assert!(!hub.clear_pending(ACTOR));
    // The main Store does not take it.
    for session in [HUB, ACTOR] {
        let id = test.clear(session).await;
        test.answer(id, Err("disk full".to_owned()));
        until("the Clear is over", || !hub.clear_pending(session)).await;
    }
    until("the actor hears that", || test.desk.state().clear.is_none()).await;
    assert_eq!(test.desk.seen(ACTOR), before);
    assert_eq!(test.desk.seen(HUB), before);
    assert!(test.desk.state().flight.taken, "the turn still runs");
    assert!(hub.session_has_in_flight_prompt(ACTOR));
    assert_eq!(test.desk.scalar("SELECT count(*) FROM effects"), 0);
    test.end().await;
}

/// A process ended during a Clear.
#[tokio::test]
async fn a_start_ends_the_clear_of_the_process_before() {
    for committed in [false, true] {
        let test = Cleared::new().await;
        let hub = test.desk.hub().clone();
        let operation = "request/before".to_owned();
        let begin = from_the_worker(Rule::Clear { operation });
        tell(&test.desk.host, "clear", &begin).await;
        if committed {
            // The ledger has to be emptied first.
            hub.restore_clear(ACTOR);
        }
        hub.settle_actor_clears();
        if committed {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            assert!(test.desk.state().clear.is_some());
            hub.end_clear_conversation(ACTOR);
        }
        until("it is over", || test.desk.state().clear.is_none()).await;
        test.end().await;
    }
}

/// The same worker program again, or an installed release of it.
#[tokio::test]
async fn a_reload_ends_the_turn_and_the_queue_goes_on_with_the_new_worker() {
    let mut test = Cleared::new().await;
    let hub = test.desk.hub().clone();
    let supervisor = Arc::clone(&test.desk.fixture.state.supervisor);
    let checkout = tempfile::tempdir().unwrap();
    for session in [HUB, ACTOR] {
        let cwd = checkout.path().display().to_string();
        hub.update_session_cwd(session, cwd).unwrap();
        let refused = supervisor.reload_session(session, false).unwrap_err();
        assert!(refused.contains("active turn"), "{refused}");
        assert!(hub.session_has_in_flight_prompt(session));
        supervisor.reload_session(session, true).unwrap();
        assert_eq!(hub.status(session), Some(Status::Starting), "{session}");
        // The new worker is not there yet.
        assert!(test.desk.ask(session, &submit("c")).await);
        assert_eq!(test.desk.ids(session, "queue").len(), 3, "{session}");
    }
    until("the actor hears that the turn is over", || {
        let state = test.desk.state();
        !state.flight.taken && state.status == RuleStatus::Starting
    })
    .await;
    assert!(test.desk.left.try_recv().is_err());
    assert_eq!(test.desk.scalar("SELECT count(*) FROM effects"), 0);
    for session in [HUB, ACTOR] {
        hub.set_status(session, Status::Running, None);
    }
    let first = soon("the first prompt", test.desk.left.recv()).await;
    assert_eq!(first.unwrap().text, "text of a");
    let sent = || test.desk.state().sent.and_then(|sent| sent.item.cmid);
    until("the actor sends it", || sent().as_deref() == Some("a")).await;
    // The Hub shows it only after the actor has it.
    until("the Hub shows it", || {
        test.desk.ids(ACTOR, "queue").len() == 2
    })
    .await;
    assert_eq!(test.desk.seen(HUB), test.desk.seen(ACTOR));
    test.end().await;
}

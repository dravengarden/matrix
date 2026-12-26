//! The handler that sends the prompts of session actors, over the real gates,
//! the real Hub, a real ledger and the Machine of these tests. Sessions of
//! Claude do not leave through the lane, so their cases ask the handler itself.
// A fresh ledger and broker per row. Keep the original test name as the
// filter for all its cases and let the runner bound their concurrency.
macro_rules! prompt_cases {
    ($name:ident, $check:ident, $($case:ident => ($($arg:expr),*)),+ $(,)?) => {
        mod $name {
            use super::*;
            $(
                #[tokio::test]
                async fn $case() {
                    $check($($arg),*).await;
                }
            )+
        }
    };
}

mod after_restarts;
mod approved_calls;
mod delivery_a3;
mod delivery_a6;
mod evidence;
mod interrupted_update;
mod lost_connections;
mod lost_workers;
mod notices;
mod refusals;
mod renamed;
mod repeated;
mod rewritten;
mod settled_pause;
mod slow_retry;
mod storms;
mod supervised;
mod unseen;
mod wakeups;
mod without_worker;

use std::{
    collections::VecDeque,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use futures::future::BoxFuture;
use parking_lot::Mutex;
use serde_json::{Value, json};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, watch},
    task::JoinHandle,
};

use super::{
    Controller, End,
    hub::{HubController, hold_account},
    login::MACHINE,
    machine::Machine,
};
use crate::{
    actor_ledger::{CoreMessage, CoreTx, EffectOutcome, WriteClass},
    actor_runtime::{
        ACCOUNT_REFUSED, EffectHandler, EffectHandlers, EffectReply, EffectRequest, PASSES, Turn,
        UNSTARTED,
        tests::{Backend, Executor, Host, open, request},
    },
    machine_protocol::MachineCapacity,
    matrix_session_rules::{
        Status,
        queue::Drain,
        session::{
            Command as Rule, Context, Identity, Kind, New, Origin, Session, Settings, Stage, State,
            Text as Given,
        },
        snapshot, stop,
    },
    server::session_actor::{
        Command, SessionActor, Text,
        dispatch::{KEEPS_REQUEST, KIND, Prompts},
        queue::Queues,
    },
    server::session_maintenance::actor_queues::{ActorDrain, ActorQueues, Heads},
    session_rows::SessionTables,
    store::admission_ledger::P10FreezeRequest,
    supervisor::p10::{P10_CAP_DELIVER, P10_SCOPE_GLOBAL},
};

const PROVIDER: &str = "matrix-pi-openai";

/// A Controller whose sessions are actors. Their prompts leave through the lane.
struct Actors {
    hub: HubController,
    host: Arc<Host>,
    stop: watch::Sender<bool>,
    killed: watch::Sender<bool>,
    tasks: Vec<JoinHandle<()>>,
}

/// The handler of a process that can be killed. From then on nobody hears how a
/// prompt ended, not even that the connection did. An aborted task may still run
/// once before it is dropped, and would store that the prompt never left.
struct Mortal<H> {
    handler: H,
    killed: watch::Receiver<bool>,
}

impl<H> Mortal<H> {
    async fn unless_killed(
        &self,
        reply: BoxFuture<'_, anyhow::Result<EffectReply>>,
    ) -> anyhow::Result<EffectReply> {
        let mut killed = self.killed.clone();
        tokio::select! {
            biased;
            true = async { killed.wait_for(|killed| *killed).await.is_ok() } => {
                std::future::pending().await
            }
            reply = reply => reply,
        }
    }
}

impl<H: EffectHandler> EffectHandler for Mortal<H> {
    fn dispatch(&self, request: EffectRequest) -> BoxFuture<'_, anyhow::Result<EffectReply>> {
        Box::pin(self.unless_killed(self.handler.dispatch(request)))
    }

    fn dispatch_from(
        &self,
        request: EffectRequest,
        place: OwnedSemaphorePermit,
    ) -> BoxFuture<'_, anyhow::Result<EffectReply>> {
        Box::pin(self.unless_killed(self.handler.dispatch_from(request, place)))
    }

    fn session_places(&self) -> Option<Arc<Semaphore>> {
        self.handler.session_places()
    }

    fn line(&self, request: &EffectRequest) -> Option<crate::actor_runtime::Line> {
        self.handler.line(request)
    }
}

async fn home(directory: &Path) -> Arc<Host> {
    home_of(directory, None).await
}

/// With a Hub, its readers see what the actors commit.
async fn home_of(directory: &Path, hub: Option<crate::core::Hub>) -> Arc<Host> {
    let directory = directory.join("actors");
    std::fs::create_dir_all(&directory).unwrap();
    // The last process may still let go of the lock.
    let mut host = open(&directory).await;
    for _ in 0..100 {
        if host.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        host = open(&directory).await;
    }
    let host = host.unwrap();
    let mut actor = SessionActor::new(host.cas().clone());
    if let Some(hub) = hub {
        for session in hub.session_list() {
            hub.mark_session(&session.id, crate::core::SessionMark::Moved);
        }
        actor = actor.shown_in(hub);
    }
    let host = host.with_rust_actor(actor);
    host.ledger().install_core::<SessionTables>().unwrap();
    Arc::new(host)
}

fn handler(hub: &HubController, host: &Host) -> Prompts {
    let state = Arc::clone(hub.state());
    Prompts::new(state, host.ledger().clone(), host.cas().clone())
}

async fn give(host: &Host, session: &str, op: &str, command: &Command) {
    try_give(host, session, op, command).await.unwrap();
}

async fn try_give(host: &Host, session: &str, op: &str, command: &Command) -> anyhow::Result<()> {
    let (actor, op) = (
        format!("session:{session}"),
        format!("session/{session}/{op}"),
    );
    let turn = Turn {
        component: Some("session"),
        input: serde_json::to_value(command).unwrap(),
        ..request(host.ledger().epoch(), &actor, &op, 0)
    };
    host.turn_reply(&turn, None).await.map(drop)
}

async fn begin(host: &Host, session: &str) {
    let command = Command::Begin {
        identity: Identity::default(),
        status: Status::Exited,
        settings: Settings::default(),
    };
    give(host, session, "begin", &command).await;
}

fn decide(rule: Rule, text: Option<&str>) -> Command {
    Command::Decide {
        rule,
        open: true,
        unread: false,
        context: Context::Open,
        text: text.map(|text| Text {
            text: text.into(),
            content: Vec::new(),
        }),
        request: None,
        again: false,
    }
}

fn submit(id: &str) -> Command {
    let new = New {
        id: id.into(),
        cmid: Some(id.into()),
        kind: Kind::Prompt,
        text: Given::Given,
    };
    let rule = Rule::Submit {
        new,
        origin: Some(Origin::Owner),
        by: Origin::Owner,
        front: false,
        managed: false,
    };
    decide(rule, Some(id))
}

fn drain() -> Command {
    let by = Drain::Retry;
    let rule = Rule::Drain {
        by,
        row: None,
        revive: true,
    };
    decide(rule, None)
}

fn state(host: &Host, session: &str) -> State {
    let actor = format!("session:{session}");
    let state = host.actor_state(&actor, "owner/session").unwrap().unwrap();
    snapshot::decode::<Session>(state.to_string().as_bytes()).unwrap()
}

/// Prompts of the process before go back first. Whatever is decided before the lane
/// has looked for them counts as one of them, also on a busy host.
const LANE_LOOKED: Duration = Duration::from_secs(2);

impl Actors {
    async fn start(directory: &Path, machine: &Machine) -> Self {
        let hub = HubController::start(directory, machine).await;
        let mut actors = Self {
            host: home(directory).await,
            hub,
            stop: watch::channel(false).0,
            killed: watch::channel(false).0,
            tasks: Vec::new(),
        };
        actors.run();
        tokio::time::sleep(LANE_LOOKED).await;
        actors
    }

    /// Whatever begins to leave from now on is for the next process.
    async fn stop_effects(&mut self) {
        self.stop.send_replace(true);
        for task in std::mem::take(&mut self.tasks) {
            task.await.unwrap();
        }
    }

    fn run(&mut self) {
        self.run_with(handler(&self.hub, &self.host));
    }

    fn run_with(&mut self, handler: impl EffectHandler) {
        let prompts = Mortal {
            handler,
            killed: self.killed.subscribe(),
        };
        let handlers = EffectHandlers::default().with("session", KIND, prompts);
        let stopped = self.stop.subscribe();
        let effects = self.host.clone().run_effects(handlers, stopped.clone());
        self.tasks = vec![
            tokio::spawn(effects),
            tokio::spawn(self.host.clone().run_driver(stopped)),
        ];
    }

    async fn add_session(&self, session: &str) {
        self.hub.add_session_of(PROVIDER, session).await;
        begin(&self.host, session).await;
    }

    async fn stage(&self, session: &str, expected: Option<Stage>) {
        for _ in 0..500 {
            let sent = state(&self.host, session).sent;
            if sent.map(|sent| sent.stage) == expected {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!(
            "{session} is not {expected:?}: {:?}\n{}",
            state(&self.host, session),
            self.hub.explain().await
        );
    }

    async fn end(self, how: End) {
        if matches!(how, End::Crash) {
            self.killed.send_replace(true);
            // The worst order: whoever waits for the connection hears first that it
            // ended.
            self.hub.state().runtime_router.disconnect_all();
            self.tasks.iter().for_each(JoinHandle::abort);
            // At once: while this waited, the Hub could begin another attempt, and
            // the crash would then hit a prompt that is on its way.
            self.hub.end(how).await;
            for task in self.tasks {
                let _ = task.await;
            }
            return;
        }
        self.stop.send_replace(true);
        self.hub.begin_stop();
        for task in self.tasks {
            let _ = task.await;
        }
        self.host.shutdown().await.unwrap();
        drop(self.host);
        self.hub.end(how).await;
    }
}

/// The Hub keeps no copy: not in its queue, nor as a draft.
fn assert_not_in_the_hub(actors: &Actors, session: &str, id: &str) {
    let (queued, drafts, _) = actors.hub.seen(session, id);
    assert_eq!((queued, drafts), (0, 0), "{session}");
}

#[tokio::test]
async fn a_prompt_of_the_actor_leaves_once_by_the_dispatchers_way() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = Actors::start(directory.path(), &machine).await;
    actors.add_session("s").await;
    give(&actors.host, "s", "client/a", &submit("a")).await;
    assert!(machine.wait_for(1).await, "{}", actors.hub.explain().await);
    actors.stage("s", Some(Stage::Delivered)).await;
    assert_not_in_the_hub(&actors, "s", "a");
    let places = actors.hub.hub().dispatch_places();
    assert_eq!(places.available_permits(), 32);
    let sent = machine.settled().await;
    assert_eq!(sent.len(), 1);
    assert_eq!((sent[0].id.as_str(), sent[0].text.as_str()), ("a", "a"));
    actors.end(End::Release).await;
}

/// Every place of the Packs waits for an answer that never comes. The prompt
/// leaves once and its receipt arrives, before a crash and after it.
#[tokio::test]
async fn packs_that_hang_neither_hold_nor_repeat_a_prompt() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut actors = Actors::start(directory.path(), &machine).await;
    let hang = |tx: &CoreTx<'_, SessionTables>| {
        for n in 0..40 {
            let sent = tx.send(&CoreMessage {
                owner_scope: "owner/session",
                component: "default",
                recipient: &format!("pack-{n}"),
                payload: b"\"pause\"",
            })?;
            assert_eq!(sent, crate::actor_ledger::CoreSent::Queued);
        }
        Ok(())
    };
    let ledger = actors.host.ledger();
    ledger.core(WriteClass::Control, hang).await.unwrap();
    for (nth, prompt) in ["a", "b"].into_iter().enumerate() {
        actors.add_session(prompt).await;
        let op = format!("client/{prompt}");
        give(&actors.host, prompt, &op, &submit(prompt)).await;
        assert!(
            machine.wait_for(nth + 1).await,
            "{}",
            actors.hub.explain().await
        );
        actors.stage(prompt, Some(Stage::Delivered)).await;
        actors.end(End::Crash).await;
        actors = Actors::start(directory.path(), &machine).await;
        // Neither the drain nor the client's repeat sends it again.
        give(&actors.host, prompt, "client/again", &drain()).await;
        give(&actors.host, prompt, "client/repeat", &submit(prompt)).await;
    }
    let sent = machine.settled().await;
    let sent: Vec<_> = sent.iter().map(|prompt| prompt.id.as_str()).collect();
    assert_eq!(sent, ["a", "b"]);
    actors.end(End::Crash).await;
}

/// Maintenance lets the queues of this Controller's actors go on.
fn maintain(actors: &Actors) {
    let queues = Queues::new(
        Arc::clone(&actors.host),
        "owner/session".into(),
        actors.hub.hub().clone(),
    );
    let source = &actors.hub.state().session_maintenance.actors;
    assert!(source.install(Arc::new(queues)));
}

fn draining(actors: &Actors, draining: bool) {
    let capacity = MachineCapacity {
        draining,
        max_sessions: 100,
    };
    (actors.hub.state().session_maintenance).observe_capacity(MACHINE, capacity);
}

/// Nobody gives a command after the first one.
#[tokio::test]
async fn the_queue_goes_on_only_when_the_controller_sees_a_way() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = Actors::start(directory.path(), &machine).await;
    actors.add_session("s").await;
    draining(&actors, true);
    maintain(&actors);
    give(&actors.host, "s", "client/a", &submit("a")).await;
    actors.stage("s", None).await;
    let epoch = state(&actors.host, "s").flight.epoch;
    // Some rounds of maintenance.
    tokio::time::sleep(Duration::from_secs(5)).await;
    let waits = state(&actors.host, "s");
    assert_eq!(
        (waits.queue.len(), waits.flight.epoch),
        (1, epoch),
        "offered again"
    );
    assert!(machine.settled().await.is_empty());

    draining(&actors, false);
    assert!(machine.wait_for(1).await, "{}", actors.hub.explain().await);
    actors.stage("s", Some(Stage::Delivered)).await;
    assert_not_in_the_hub(&actors, "s", "a");
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(machine.settled().await.len(), 1);
    actors.end(End::Release).await;
}

/// The notice waits for the session that took over, and may leave
/// when the owner continues here.
#[tokio::test]
async fn a_notice_of_a_session_that_was_taken_over_waits() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = Actors::start(directory.path(), &machine).await;
    actors.add_session("s").await;
    actors.add_session("next").await;
    let hub = actors.hub.hub();
    let receipt = serde_json::json!({
        "revision": 1, "applied_revision": 1, "delivery": {
            "operation": "op", "fingerprint": "fp",
            "session_id": "next", "state": "accepted",
        },
    });
    hub.set_setting(crate::session_context::key("next"), receipt);
    hub.set_continued_from("next", Some("s".into()));
    assert_eq!(hub.handoff_successor("s").as_deref(), Some("next"));
    // Only a session that runs lets its automatic prompts go on by itself.
    hub.set_status("s", crate::core::Status::Running, None);
    let runs = Rule::StatusChanged {
        to: Status::Running,
        reason: stop::Reason::Other,
        by_restart: false,
    };
    give(&actors.host, "s", "runs", &decide(runs, None)).await;
    let by = Origin::controller("managed_call");
    let notice = Rule::Submit {
        new: New {
            id: "n".into(),
            cmid: Some("call-notice:n".into()),
            kind: Kind::Notice,
            text: Given::Given,
        },
        origin: Some(by.clone()),
        by,
        front: false,
        managed: false,
    };
    // It was queued before the handoff.
    let queued = match decide(notice, Some("n")) {
        Command::Decide {
            rule,
            unread,
            context,
            text,
            request,
            again,
            ..
        } => Command::Decide {
            rule,
            open: false,
            unread,
            context,
            text,
            request,
            again,
        },
        other => other,
    };
    give(&actors.host, "s", "client/n", &queued).await;
    maintain(&actors);
    // Some rounds of maintenance.
    tokio::time::sleep(Duration::from_secs(5)).await;
    let held = state(&actors.host, "s");
    assert_eq!((held.queue.len(), held.flight.epoch), (1, 0), "offered");
    assert!(machine.settled().await.is_empty());

    hub.set_handoff_resumed("s", true);
    // Now it is offered. The handler refuses it for good, because no work has
    // told it.
    for _ in 0..500 {
        if state(&actors.host, "s").came_back.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let offered = state(&actors.host, "s");
    let Some(back) = offered.came_back.clone() else {
        panic!("not offered: {offered:?}\n{}", actors.hub.explain().await);
    };
    assert!(!back.passes && offered.flight.epoch == 1, "{offered:?}");
    assert!(machine.settled().await.is_empty());
    actors.end(End::Release).await;
}

/// Prompts that certainly never left go out after a start, one Machine start
/// for each round, and each of them once.
#[tokio::test]
async fn unsent_prompts_of_an_earlier_process_leave_one_after_another() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut actors = Actors::start(directory.path(), &machine).await;
    let sessions = ["s0", "s1", "s2"];
    actors.stop_effects().await;
    for session in sessions {
        actors.add_session(session).await;
        give(&actors.host, session, "client/a", &submit("a")).await;
    }
    actors.end(End::Crash).await;
    let actors = Actors::start(directory.path(), &machine).await;
    assert!(
        machine.settled().await.is_empty(),
        "sent by the start itself"
    );
    maintain(&actors);
    let begun = std::time::Instant::now();
    assert!(machine.wait_for(3).await, "{}", actors.hub.explain().await);
    assert!(
        begun.elapsed() > Duration::from_secs(3),
        "started as a burst"
    );
    for session in sessions {
        actors.stage(session, Some(Stage::Delivered)).await;
    }
    assert_eq!(machine.settled().await.len(), 3);
    actors.end(End::Release).await;
}

/// Refuse every prompt for a reason that no wait explains.
async fn freeze(hub: &HubController) {
    let freeze = P10FreezeRequest {
        scope: P10_SCOPE_GLOBAL.into(),
        capability: P10_CAP_DELIVER.into(),
        reason: "test".into(),
        in_flight_drained: true,
        min_reader_schema: 1,
        now_ms: 1,
    };
    hub.store().p10_freeze_admission(&freeze).await.unwrap();
}

/// The Hub leaves a prompt with a lasting refusal in the queue until a person
/// acts, instead of failing every two seconds. No restart changes that.
#[tokio::test]
async fn a_lasting_refusal_is_not_offered_again_by_itself() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut actors = Actors::start(directory.path(), &machine).await;
    freeze(&actors.hub).await;
    maintain(&actors);
    actors.add_session("s").await;
    give(&actors.host, "s", "client/a", &submit("a")).await;
    actors.stage("s", None).await;
    for how in [None, Some(End::Crash), Some(End::Release)] {
        if let Some(how) = how {
            actors.end(how).await;
            actors = Actors::start(directory.path(), &machine).await;
            maintain(&actors);
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
        let kept = state(&actors.host, "s");
        let offers = kept.flight.epoch;
        assert_eq!((kept.queue.len(), offers), (1, 1), "{how:?}: {kept:?}");
        assert!(!kept.came_back.unwrap().passes, "{how:?}");
    }
    // A person's send is offered once more, and refused as before.
    let send = Rule::SendNow {
        id: "a".into(),
        by: Origin::Owner,
        command: None,
    };
    give(&actors.host, "s", "send", &decide(send, None)).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    let kept = state(&actors.host, "s");
    assert_eq!((kept.queue.len(), kept.flight.epoch), (1, 2), "{kept:?}");
    assert!(machine.settled().await.is_empty());
    actors.end(End::Release).await;
}

/// What the ledger does with one drain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fails {
    /// Nothing is stored.
    Before,
    /// The turn is stored, but its answer is lost.
    After,
}

/// The queues of the actors, over a ledger that fails for the first drains.
struct Failing {
    queues: Queues<Backend, Executor>,
    fails: Mutex<VecDeque<Fails>>,
    round: AtomicUsize,
    asked: Mutex<Vec<(usize, String)>>,
}

impl ActorQueues for Failing {
    fn heads(&self) -> BoxFuture<'_, anyhow::Result<Heads>> {
        self.round.fetch_add(1, Ordering::SeqCst);
        self.queues.heads()
    }

    fn go_on(&self, drain: ActorDrain) -> BoxFuture<'_, anyhow::Result<bool>> {
        Box::pin(async move {
            let round = self.round.load(Ordering::SeqCst);
            self.asked.lock().push((round, drain.session.clone()));
            let fails = self.fails.lock().pop_front();
            let sent = fails != Some(Fails::Before) && self.queues.go_on(drain).await?;
            anyhow::ensure!(fails.is_none(), "the ledger failed: {fails:?}");
            Ok(sent)
        })
    }
}

/// Two sleeping sessions of one Machine, which starts one worker for each round.
#[tokio::test]
async fn a_drain_that_the_ledger_fails_neither_repeats_a_prompt_nor_gives_its_turn_away() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut actors = Actors::start(directory.path(), &machine).await;
    actors.stop_effects().await;
    for session in ["s0", "s1"] {
        actors.add_session(session).await;
        give(&actors.host, session, "client/a", &submit("a")).await;
    }
    actors.end(End::Crash).await;
    let actors = Actors::start(directory.path(), &machine).await;
    let queues = Arc::new(Failing {
        queues: Queues::new(
            Arc::clone(&actors.host),
            "owner/session".into(),
            actors.hub.hub().clone(),
        ),
        fails: Mutex::new([Fails::Before, Fails::Before, Fails::After].into()),
        round: AtomicUsize::new(0),
        asked: Mutex::default(),
    });
    let source = &actors.hub.state().session_maintenance.actors;
    assert!(source.install(queues.clone()));
    assert!(machine.wait_for(2).await, "{}", actors.hub.explain().await);
    for session in ["s0", "s1"] {
        actors.stage(session, Some(Stage::Delivered)).await;
    }
    // Some more rounds, in which nothing is left to send.
    tokio::time::sleep(Duration::from_secs(5)).await;
    let sent = machine.settled().await;
    let mut to: Vec<_> = sent.iter().map(|sent| sent.session.as_str()).collect();
    to.sort_unstable();
    assert_eq!(to, ["s0", "s1"]);
    let asked = queues.asked.lock().clone();
    let first = &asked[0].1;
    let firsts: Vec<_> = asked.iter().take(3).map(|(_, session)| session).collect();
    assert_eq!(firsts, [first, first, first], "{asked:?}");
    assert_eq!(asked.len(), 4, "{asked:?}");
    let mut rounds: Vec<_> = asked.iter().map(|(round, _)| *round).collect();
    rounds.dedup();
    assert_eq!(rounds.len(), 4, "two of one round: {asked:?}");
    actors.end(End::Release).await;
}

/// H45: a wakeup comes back, and then the session is interrupted.
#[tokio::test]
async fn an_interrupted_session_retries_as_in_the_hub() {
    use crate::core::{RESTART_DETAIL, wait_reason};
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = Actors::start(directory.path(), &machine).await;
    draining(&actors, true);
    // By a restart alone, by one after a stop, and for another reason.
    let cases = [
        ("cut", true, false),
        ("stopped", true, true),
        ("other", false, false),
    ];
    for (session, by_restart, stopped) in cases {
        actors.add_session(session).await;
        let mut wakeup = submit(session);
        if let Command::Decide {
            rule: Rule::Submit { origin, by, .. },
            ..
        } = &mut wakeup
        {
            *origin = Some(Origin::Automation);
            *by = Origin::controller("wakeup");
        }
        give(&actors.host, session, "wakeup", &wakeup).await;
        give(&actors.host, session, "drain", &drain()).await;
        actors.stage(session, None).await;
        let back = state(&actors.host, session);
        assert!(back.came_back.is_some() && back.queue[0].request.is_none());
        let detail = by_restart.then(|| RESTART_DETAIL.to_owned());
        let hub = actors.hub.hub();
        hub.set_status(session, crate::core::Status::Interrupted, detail);
        let interrupted = Rule::StatusChanged {
            to: Status::Interrupted,
            reason: stop::Reason::Other,
            by_restart,
        };
        give(
            &actors.host,
            session,
            "interrupted",
            &decide(interrupted, None),
        )
        .await;
        if stopped {
            give(
                &actors.host,
                session,
                "stop",
                &decide(
                    Rule::AskStop {
                        by: Origin::Automation,
                    },
                    None,
                ),
            )
            .await;
        }
    }
    draining(&actors, false);
    maintain(&actors);
    actors.stage("cut", Some(Stage::Delivered)).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    let sent = machine.settled().await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].session, "cut");
    for session in ["stopped", "other"] {
        let info = actors.hub.hub().session_info(session).unwrap();
        let shown = info.meta.resource_wait.as_deref();
        assert_eq!(shown, Some(wait_reason::STOPPED), "{session}");
        // A person sends it.
        let send = Rule::SendNow {
            id: session.into(),
            by: Origin::Owner,
            command: None,
        };
        give(&actors.host, session, "send", &decide(send, None)).await;
        actors.stage(session, Some(Stage::Delivered)).await;
    }
    assert_eq!(machine.settled().await.len(), 3);
    actors.end(End::Release).await;
}

/// Where the process was when it ended.
#[derive(Clone, Copy, Debug)]
enum At {
    /// The effect is stored and nobody claimed it.
    Stored,
    /// Claimed, and the command waits for its worker.
    Waiting,
    /// The Machine has it and did not answer.
    Written,
    /// The Machine accepted it.
    Accepted,
}

/// `taken`: the message ID of the prompt belongs to something else.
async fn ended_at(directory: &Path, machine: &Machine, at: At, how: End, taken: bool) -> Actors {
    let actors = Actors::start(directory, machine).await;
    actors.add_session("s").await;
    if taken {
        renamed::take(&actors.hub, "s", "a").await;
    }
    cut(actors, machine, at, how).await;
    Actors::start(directory, machine).await
}

/// End the process while a prompt of "s" is at this step.
async fn cut(mut actors: Actors, machine: &Machine, at: At, how: End) {
    if matches!(at, At::Stored) {
        actors.stop.send_replace(true);
        for task in std::mem::take(&mut actors.tasks) {
            task.await.unwrap();
        }
    }
    machine.lose_launches(matches!(at, At::Waiting));
    machine.set_silent(matches!(at, At::Written));
    give(&actors.host, "s", "client/a", &submit("a")).await;
    match at {
        At::Stored => {}
        At::Waiting => {
            let asked = async {
                while machine.asked_to_start().is_empty() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(60), asked)
                .await
                .unwrap();
        }
        At::Written => assert!(machine.wait_for(1).await),
        At::Accepted => {
            assert!(machine.wait_for(1).await);
            actors.stage("s", Some(Stage::Delivered)).await;
        }
    }
    actors.end(how).await;
    machine.lose_launches(false);
    machine.set_silent(false);
}

// A process ends at each step. The next one sends nothing by itself, and
// what may have left never leaves again.
prompt_cases! {
    a_prompt_cut_at_any_step_is_never_sent_twice, check_cut,
    stored_crash => (At::Stored, End::Crash, 0, None),
    stored_release => (At::Stored, End::Release, 0, None),
    // Nobody can tell after a crash; a stop takes the command back.
    waiting_crash => (At::Waiting, End::Crash, 0, Some(Stage::Unconfirmed)),
    waiting_release => (At::Waiting, End::Release, 0, None),
    written_crash => (At::Written, End::Crash, 1, Some(Stage::Unconfirmed)),
    written_release => (At::Written, End::Release, 1, Some(Stage::Unconfirmed)),
    accepted_crash => (At::Accepted, End::Crash, 1, Some(Stage::Delivered)),
    accepted_release => (At::Accepted, End::Release, 1, Some(Stage::Delivered)),
}

async fn check_cut(at: At, how: End, left: usize, stage: Option<Stage>) {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = ended_at(directory.path(), &machine, at, how, false).await;
    actors.stage("s", stage).await;
    let sent = super::clock::drive(machine.settled()).await.len();
    assert_eq!(sent, left, "{at:?} {how:?}: sent by a restart");
    assert_eq!(
        machine.after_actor_drive().await.len(),
        left,
        "{at:?} {how:?}: late restart send"
    );
    // The owner asks again. Only a prompt that never left does so now.
    give(&actors.host, "s", "client/again", &drain()).await;
    give(&actors.host, "s", "client/repeat", &submit("a")).await;
    let expected = 1.min(left + usize::from(stage.is_none()));
    let arrived = machine.wait_for(expected).await;
    assert!(arrived, "{at:?} {how:?}: {}", actors.hub.explain().await);
    let again = super::clock::drive(machine.settled()).await;
    assert_eq!(again.len(), expected, "{at:?} {how:?}");
    assert_eq!(
        machine.after_actor_drive().await.len(),
        expected,
        "{at:?} {how:?}: late repeat"
    );
    actors.end(End::Release).await;
}

/// One prompt of `session` that the actor decided to send, for the handler.
async fn decided(host: &Host, session: &str, id: &str) -> EffectRequest {
    give(host, session, &format!("client/{id}"), &submit(id)).await;
    leaving(host, session, Origin::Owner)
}

/// The prompt that leaves now, as `by` sends it.
fn leaving(host: &Host, session: &str, by: Origin) -> EffectRequest {
    let state = state(host, session);
    let sent = state.sent.expect("the prompt leaves");
    let payload = json!({
        "kind": KIND, "session": session, "generation": 1, "epoch": sent.epoch,
        "item": sent.item.id, "cmid": sent.item.cmid, "requested": sent.requested,
        "origin": sent.item.origin, "by": by,
    });
    EffectRequest {
        effect_id: format!("session/{session}/prompt/1/{}", sent.epoch),
        actor: format!("session:{session}"),
        owner_scope: "owner/session".into(),
        attempt_generation: 1,
        payload,
    }
}

/// The prompt came back for a reason that passes, and the actor decides to send it again.
async fn again(host: &Host, session: &str, by: Origin) -> EffectRequest {
    let epoch = state(host, session).sent.unwrap().epoch;
    let back = Rule::Returned {
        epoch,
        keeps_request: true,
        passes: true,
        reason: None,
    };
    give(host, session, &format!("back/{epoch}"), &decide(back, None)).await;
    give(host, session, &format!("again/{epoch}"), &drain()).await;
    leaving(host, session, by)
}

fn copy(request: &EffectRequest) -> EffectRequest {
    EffectRequest {
        effect_id: request.effect_id.clone(),
        actor: request.actor.clone(),
        owner_scope: request.owner_scope.clone(),
        attempt_generation: request.attempt_generation,
        payload: request.payload.clone(),
    }
}

async fn ask(prompts: &Prompts, request: EffectRequest) -> EffectReply {
    try_ask(prompts, request).await.unwrap()
}

async fn try_ask(prompts: &Prompts, request: EffectRequest) -> anyhow::Result<EffectReply> {
    let place = Arc::new(Semaphore::new(1)).try_acquire_owned();
    let place: OwnedSemaphorePermit = place.unwrap();
    let asked = prompts.dispatch_from(request, place);
    let asked = tokio::time::timeout(Duration::from_secs(60), asked).await;
    asked.expect("the handler answers")
}

/// Sessions of the Hub and of actors, all of one Claude account after an
/// outage, start in one common turn: never two side by side.
#[tokio::test]
async fn many_sessions_of_one_account_leave_as_through_the_hub() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let hub = HubController::start(directory.path(), &machine).await;
    let host = home(directory.path()).await;
    let mut requests = Vec::new();
    for n in 0..3 {
        let (ours, theirs) = (format!("actor-{n}"), format!("hub-{n}"));
        hub.add_session(&ours).await;
        hub.add_session(&theirs).await;
        begin(&host, &ours).await;
        requests.push((ours.clone(), decided(&host, &ours, &ours).await));
    }
    let gap = Duration::from_secs(4);
    hub.pace_starts(gap);
    let prompts = Arc::new(handler(&hub, &host));
    let mut asking = tokio::task::JoinSet::new();
    for (session, mut request) in requests {
        let (prompts, host) = (Arc::clone(&prompts), Arc::clone(&host));
        asking.spawn(async move {
            let mut refused = 0;
            while refused < 600 {
                let reply = ask(&prompts, request).await;
                if reply.outcome == EffectOutcome::Applied {
                    return refused;
                }
                assert_eq!(reply.outcome, EffectOutcome::NotApplied);
                assert_eq!(reply.result[KEEPS_REQUEST], json!(true));
                refused += 1;
                tokio::time::sleep(Duration::from_millis(100)).await;
                request = again(&host, &session, Origin::Owner).await;
            }
            panic!("never sent");
        });
    }
    for n in 0..3 {
        hub.submit(&format!("hub-{n}"), "x", "x").await;
    }
    let refused: usize = asking.join_all().await.into_iter().sum();
    assert!(refused > 0, "nobody waited for a turn");
    assert!(machine.wait_for(6).await, "{}", hub.explain().await);
    let asked = machine.asked_to_start();
    assert_eq!(asked.len(), 6);
    for pair in asked.windows(2) {
        let apart = pair[1].1 - pair[0].1;
        // Measured where they arrive, and a busy host delays one more than another.
        assert!(apart >= gap - Duration::from_secs(1), "{asked:?}");
    }
    assert_eq!(machine.settled().await.len(), 6);
}

/// The owner's hold on the account stops the handler, and the lane learns that
/// the account refused.
#[tokio::test]
async fn a_held_account_refuses_the_prompt_of_an_actor() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let hub = HubController::start(directory.path(), &machine).await;
    let host = home(directory.path()).await;
    hub.add_session("held").await;
    begin(&host, "held").await;
    let request = decided(&host, "held", "a").await;
    hold_account(hub.state(), "held").await;
    let reply = ask(&handler(&hub, &host), request).await;
    assert_eq!(reply.outcome, EffectOutcome::NotApplied);
    assert_eq!(reply.result[ACCOUNT_REFUSED], Value::Bool(true));
    assert_eq!(hub.seen("held", "a"), (0, 0, 0));
    assert!(machine.settled().await.is_empty());
}

/// The command waits in the Machine's connection when the account closes. It
/// is not written then, and not by the next process either.
#[tokio::test]
async fn a_command_that_waits_while_the_account_closes_is_never_written() {
    for how in [End::Crash, End::Release] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let hub = HubController::start(directory.path(), &machine).await;
        let host = home(directory.path()).await;
        hub.add_session("held").await;
        begin(&host, "held").await;
        machine.lose_launches(true);
        let request = decided(&host, "held", "a").await;
        let prompts = handler(&hub, &host);
        let asking = tokio::spawn(async move { ask(&prompts, request).await });
        let waits = async {
            while machine.asked_to_start().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let waits = tokio::time::timeout(Duration::from_secs(60), waits);
        waits.await.expect("the worker is asked for");
        hold_account(hub.state(), "held").await;
        machine.lose_launches(false);
        assert!(machine.settled().await.is_empty(), "written while held");
        if matches!(how, End::Release) {
            hub.begin_stop();
            // Nothing of it was written, so the actor gets it back.
            let reply = asking.await.unwrap();
            assert_eq!(reply.outcome, EffectOutcome::NotApplied);
        } else {
            asking.abort();
            let _ = asking.await;
        }
        hub.end(how).await;
        let next = HubController::start(directory.path(), &machine).await;
        assert!(
            machine.settled().await.is_empty(),
            "{how:?}: written while held"
        );
        next.release_account().await;
        assert!(
            machine.settled().await.is_empty(),
            "{how:?}: sent by the release"
        );
        next.end(End::Release).await;
    }
}

//! The loop that retries waiting prompts serves the Hub and the session actors.
//! For the Hub it must do what it did before there were actors.
use super::{actor_queues::*, *};
use crate::{
    core::{Asked, DispatchReq},
    matrix_session_rules::queue::Drain,
    prompt_origin::RequestCaller,
    server::peer_notices::tests::fixture,
};
use tokio::sync::mpsc;

/// The loop before session actors, unchanged, to compare with.
fn retry_before(state: &Arc<AppState>, sessions: &[crate::core::SessionMeta]) {
    restore_held_waits(&state.hub, sessions);
    let mut waiting_sessions = sessions
        .iter()
        .filter_map(|meta| {
            waiting(&state.hub, &meta.id).map(|(since, reason)| (since, meta, reason))
        })
        .collect::<Vec<_>>();
    waiting_sessions.sort_by_key(|(since, meta, _)| (*since, meta.id.as_str()));
    let mut resumed = std::collections::HashSet::new();
    for (_, meta, reason) in waiting_sessions {
        let returned = matches!(meta.status, Status::Crashed | Status::Interrupted)
            .then(|| state.hub.returned_dispatch_head(&meta.id))
            .flatten();
        let retry = returned.is_some()
            || (awaits_target(&state.hub, &meta.id) && !stop_holds(&state.hub, meta, None));
        state.hub.set_resource_wait(&meta.id, Some(reason));
        let Some(info) = state.hub.session_info(&meta.id) else {
            continue;
        };
        let explicit = state.hub.explicit_wait(&meta.id);
        if wait_ended(&state.hub, meta, info.queue_count, retry, explicit) {
            continue;
        }
        if stopped(&state.hub, meta, None, retry, explicit) {
            wait(&state.hub, &meta.id, wait_reason::STOPPED);
            continue;
        }
        if retries_wait(meta, retry, explicit) {
            if cut_off(state, meta) {
                provider_accounts::controls::cut_off(&state.accounts, meta);
            }
            if retry_blocked(state, meta, explicit)
                || start_waits(state, meta, false, &Asked::Other)
            {
                continue;
            }
            if holds_worker_slot(&state.runtime_router, meta) {
                if !runtime_connected(state, &meta.machine_id) {
                    continue;
                }
            } else {
                if let Some(reason) = resource_block(state, &meta.machine_id) {
                    wait(&state.hub, &meta.id, reason);
                    continue;
                }
                if session_reclaim::decisions(&meta.machine_id)
                    .try_lock_owned()
                    .is_err()
                    || !resumed.insert(meta.machine_id.clone())
                {
                    continue;
                }
            }
            if start_waits(state, meta, true, &Asked::Other) {
                continue;
            }
            if explicit {
                state.hub.retry_explicit_wait(&meta.id);
            } else {
                // A returned prompt goes only while its own row still leads.
                let row = returned.or_else(|| state.hub.returned_row_at_head(&meta.id));
                state.hub.retry_connected_head(&meta.id, row.as_deref());
            }
        }
    }
}

struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 >> 33).unwrap() % sides
    }

    fn one<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.roll(from.len())]
    }
}

const SESSIONS: [&str; 6] = ["s0", "s1", "s2", "s3", "s4", "s5"];
const MACHINES: [&str; 2] = ["compared-0", "compared-1"];
const STATUSES: [Status; 5] = [
    Status::Running,
    Status::Exited,
    Status::Crashed,
    Status::Interrupted,
    Status::Busy,
];
const REASONS: [&str; 4] = [
    "waiting for memory",
    "all worker slots are occupied",
    MACHINE_CONNECTION_WAIT,
    TARGET_WAIT_REASON,
];

/// A Controller whose dispatcher is the test.
struct World {
    fixture: crate::server::capability_exposure::test_support::Fixture,
    left: mpsc::Receiver<DispatchReq>,
}

/// What can be seen of a round: what left, and what each session waits for.
#[derive(Debug, PartialEq)]
struct Seen {
    left: Vec<(String, Option<String>, bool)>,
    waits: Vec<(Option<serde_json::Value>, Option<String>, usize)>,
}

fn join(state: &AppState, machine: &str, workers: &[&str]) {
    let workers = (workers.iter())
        .map(|id| crate::server::peer_notices::tests::worker(id, "running"))
        .collect();
    let runtime = RemoteRuntime::for_test(state.hub.clone(), workers);
    runtime.connect_for_test();
    state.runtime_router.install(machine.into(), runtime);
    let capacity = MachineCapacity::default();
    (state.session_maintenance).observe_capacity(machine, capacity);
}

fn session(state: &AppState, id: &str, machine: &str, provider: &str) {
    let mut meta = crate::store::fixtures::session(id);
    meta.provider = provider.into();
    meta.machine_id = machine.into();
    assert!(state.hub.project_persisted_session(meta));
}

impl World {
    async fn new() -> Self {
        let fixture = fixture().await;
        let (tx, left) = mpsc::channel(64);
        fixture.state.hub.set_dispatch_tx(tx);
        provider_accounts::controls::start(&fixture.state.accounts);
        for (n, id) in SESSIONS.into_iter().enumerate() {
            let provider = if n % 3 == 2 {
                "claude-code"
            } else {
                "matrix-pi-openai"
            };
            session(&fixture.state, id, MACHINES[n % 2], provider);
        }
        join(&fixture.state, MACHINES[0], &["s0"]);
        join(&fixture.state, MACHINES[1], &[]);
        Self { fixture, left }
    }

    fn state(&self) -> &Arc<AppState> {
        &self.fixture.state
    }

    /// What left goes back to wait, as the dispatcher returns it, or it is gone.
    fn returns(
        &mut self,
        reasons: &[Option<&str>],
        since: i64,
    ) -> Vec<(String, Option<String>, bool)> {
        let mut seen = Vec::new();
        while let Ok(sent) = self.left.try_recv() {
            seen.push((sent.session_id.clone(), sent.cmid.clone(), sent.explicit));
            let hub = &self.fixture.state.hub;
            let Some(reason) = reasons[seen.len() % reasons.len()] else {
                continue;
            };
            let id = sent.session_id.clone();
            background_jobs::retain_failed_dispatch(
                hub,
                id.clone(),
                sent.text,
                sent.content,
                sent.cmid,
                sent.origin,
                sent.initiator,
                &format!("{WAIT_PREFIX}{reason}"),
                sent.explicit,
            );
            drop(sent.ownership);
            // Both worlds wait since the same moment.
            hub.edit_resource_wait(&id, |wait| {
                let mut wait = wait?;
                wait["since_ms"] = since.into();
                Some(wait)
            });
        }
        seen
    }

    /// The same random change in every world that throws the same dice.
    fn change(&self, dice: &mut Dice, n: usize) {
        let hub = &self.state().hub;
        let id = dice.one(&SESSIONS);
        match dice.roll(12) {
            0..=2 => {
                let cmid = Some(format!("c{n}"));
                hub.submit(
                    id,
                    format!("text {n}"),
                    vec![],
                    cmid,
                    &RequestCaller::Person,
                );
            }
            3 => hub.set_paused(id, dice.roll(2) == 0),
            9 => {
                let cmid = Some(format!("c{n}"));
                let program = RequestCaller::Automation;
                hub.submit(id, format!("wake {n}"), vec![], cmid, &program);
            }
            // A restart cuts the turn off, or somebody stops it before that.
            10 | 11 => {
                hub.set_status(id, Status::Busy, None);
                if dice.roll(2) == 0 {
                    hub.note_stop_asked(id);
                }
                let restart = Some(crate::core::RESTART_DETAIL.to_owned());
                hub.set_status(id, Status::Interrupted, restart);
            }
            4 | 5 => hub.set_status(id, dice.one(&STATUSES), None),
            6 => {
                let (queue, _) = hub.queue_and_drafts(id, |_| true).unwrap();
                if let Some(row) = queue.last() {
                    hub.request_send_queued_as(id, &row.id, &RequestCaller::Person, None);
                }
            }
            7 => {
                let (queue, _) = hub.queue_and_drafts(id, |_| true).unwrap();
                let row = queue.first().filter(|_| dice.roll(2) == 0);
                hub.set_queue_editing(id, row.map(|row| row.id.clone()));
            }
            _ => {
                let capacity = MachineCapacity {
                    max_sessions: dice.one(&[0, 1, 8]),
                    draining: dice.roll(4) == 0,
                };
                (self.state().session_maintenance).observe_capacity(dice.one(&MACHINES), capacity);
            }
        }
    }

    fn seen(&self, left: Vec<(String, Option<String>, bool)>) -> Seen {
        let hub = &self.state().hub;
        let wait = |id: &str| {
            let mut wait = hub.setting(&format!("{SESSION_RESOURCE_WAIT_PREFIX}{id}"));
            // One that this round began has the time of its own world.
            if let Some(wait) = &mut wait
                && wait["since_ms"].as_i64().unwrap() > 1_000_000
            {
                wait["since_ms"] = "now".into();
            }
            let info = hub.session_info(id).unwrap();
            (wait, info.meta.resource_wait.clone(), info.queue_count)
        };
        let waits = SESSIONS.into_iter().map(wait).collect();
        Seen { left, waits }
    }
}

#[tokio::test]
async fn sessions_of_the_hub_go_on_as_before_there_were_actors() {
    let (mut went, mut waited, mut stopped) = (0, 0, 0);
    for seed in 1..=60_u64 {
        let (mut before, mut now) = (World::new().await, World::new().await);
        let seed = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let (mut a, mut b) = (Dice(seed), Dice(seed));
        let mut choices = Dice(seed ^ 0xff);
        for n in 0..60 {
            before.change(&mut a, n);
            now.change(&mut b, n);
            let reasons = [
                Some(choices.one(&REASONS)),
                Some(choices.one(&REASONS)),
                None,
            ];
            let since = i64::try_from(choices.roll(1_000)).unwrap();
            // What the change itself sent, before the round.
            let sent = (
                before.returns(&reasons, since),
                now.returns(&reasons, since),
            );
            assert_eq!(sent.0, sent.1, "seed {seed}, step {n}");

            retry_before(before.state(), &before.state().hub.session_list());
            let sessions = now.state().hub.session_list();
            let drains = retry_waiting_sessions(now.state(), &sessions, &Heads::new());
            assert_eq!(drains, []);
            let left = (
                before.returns(&reasons, since),
                now.returns(&reasons, since),
            );
            went += left.0.len();
            let (old, new) = (before.seen(left.0), now.seen(left.1));
            waited += old.waits.iter().filter(|wait| wait.0.is_some()).count();
            let for_a_person = Some(wait_reason::STOPPED);
            let shown = |wait: &&(_, Option<String>, _)| wait.1.as_deref() == for_a_person;
            stopped += old.waits.iter().filter(shown).count();
            assert_eq!(old, new, "seed {seed}, step {n}");
        }
    }
    // The comparison is worth something only if both things happen often.
    assert!(went > 200 && waited > 2_000, "{went} left, {waited} waited");
    assert!(stopped > 100, "{stopped} waited for a person");
}

fn head(row: &str) -> ActorHead {
    ActorHead {
        row: row.into(),
        notices: Vec::new(),
        cmid: Some(row.into()),
        requested: false,
        came_back: false,
        refused: false,
        slow: false,
        by_wake: false,
        after_wait: true,
        by_itself: true,
        awaits_target: false,
        reason: None,
        cut_off: false,
        stop_asked: false,
        failed_again: false,
        prompts_held_mark: None,
    }
}

/// A Hub session and a session of an actor, both asleep on one Machine.
async fn pair(machine: &str) -> (World, Heads) {
    let world = World::new().await;
    let state = world.state();
    for id in ["hub", "actor"] {
        session(state, id, machine, "matrix-pi-openai");
        state.hub.set_status(id, Status::Exited, None);
    }
    join(state, machine, &[]);
    let heads = Heads::from([("actor".to_owned(), Some(head("a")))]);
    (world, heads)
}

fn waits_since(hub: &Hub, id: &str, since: i64) {
    wait(hub, id, "waiting for memory");
    hub.edit_resource_wait(id, |wait| {
        let mut wait = wait?;
        wait["since_ms"] = since.into();
        Some(wait)
    });
}

#[tokio::test]
async fn hub_and_actor_sessions_share_one_start_per_tick() {
    for actor_first in [true, false] {
        let (mut world, heads) = pair("shared-start").await;
        let state = Arc::clone(world.state());
        let hub = &state.hub;
        hub.set_paused("hub", true);
        let person = RequestCaller::Person;
        hub.submit("hub", "h".into(), vec![], Some("h".into()), &person);
        hub.set_paused("hub", false);
        while world.left.try_recv().is_ok() {}
        waits_since(hub, "hub", 5);
        waits_since(hub, "actor", if actor_first { 1 } else { 9 });
        let drains = retry_waiting_sessions(&state, &hub.session_list(), &heads);
        let left = usize::from(world.left.try_recv().is_ok());
        let expected = if actor_first { (1, 0) } else { (0, 1) };
        assert_eq!((drains.len(), left), expected, "actor first: {actor_first}");
    }
}

#[tokio::test]
async fn an_actor_is_asked_only_when_its_way_is_free() {
    let (world, mut heads) = pair("free-way").await;
    let state = world.state();
    let round = |heads: &Heads| retry_waiting_sessions(state, &state.hub.session_list(), heads);
    let drain = |by| {
        vec![ActorDrain {
            session: "actor".into(),
            row: "a".into(),
            revive: by != Drain::Automatic,
            by,
        }]
    };
    // What a timer put into the queue has no wait and goes by the queue's rule.
    assert_eq!(round(&heads), drain(Drain::Automatic));
    let full = MachineCapacity {
        max_sessions: 0,
        draining: false,
    };
    (state.session_maintenance).observe_capacity("free-way", full);
    assert_eq!(round(&heads), []);
    assert!(
        waiting(&state.hub, "actor").is_some(),
        "the reason is shown"
    );
    (state.session_maintenance).observe_capacity("free-way", MachineCapacity::default());
    assert_eq!(round(&heads), drain(Drain::Retry));
    // Its own rules hold it.
    let held = |head: &mut ActorHead| head.after_wait = false;
    held(heads.get_mut("actor").unwrap().as_mut().unwrap());
    assert_eq!(round(&heads), []);
    // Nothing waits any more, so nothing is shown.
    heads.insert("actor".into(), None);
    assert_eq!(round(&heads), []);
    assert!(waiting(&state.hub, "actor").is_none());

    // The lane gave it back without a word to the Hub, which knows a wait for
    // every prompt that came back.
    let back = ActorHead {
        came_back: true,
        by_itself: false,
        ..head("a")
    };
    heads.insert("actor".into(), Some(back.clone()));
    assert_eq!(round(&heads), drain(Drain::Retry));
    // A lasting refusal leaves it alone, with a wait on record or without.
    let refused = ActorHead {
        came_back: false,
        refused: true,
        by_itself: true,
        ..back.clone()
    };
    heads.insert("actor".into(), Some(refused));
    assert_eq!(round(&heads), []);
    state.hub.clear_resource_wait("actor");
    assert_eq!(round(&heads), []);
    assert!(waiting(&state.hub, "actor").is_none());
    heads.insert("actor".into(), Some(back.clone()));
    // Pause holds it, but not what a person asked for.
    state.hub.set_paused("actor", true);
    assert_eq!(round(&heads), []);
    let requested = ActorHead {
        requested: true,
        ..back
    };
    heads.insert("actor".into(), Some(requested));
    assert_eq!(round(&heads), drain(Drain::RepeatedRequest));
}

/// The slow retry has the way of every other prompt: nothing that holds those lets it
/// pass, and what is held keeps its try.
#[tokio::test]
async fn the_gates_of_maintenance_hold_a_slow_retry() {
    let (world, _) = pair("slow-retry").await;
    let state = world.state();
    let hub = &state.hub;
    let slow = slow_retries::SlowRetries::default();
    let mut now = std::time::Instant::now();
    let mut round = |by_wake| {
        now += slow_retries::EVERY;
        let refused = ActorHead {
            refused: true,
            by_wake,
            // Its session sleeps, or does nothing now.
            by_itself: false,
            after_wait: false,
            ..head("call-notice:n")
        };
        let mut heads = Heads::from([("actor".to_owned(), Some(refused))]);
        slow.begin_round(&mut heads, now, |_| true);
        let drains = retry_waiting_sessions(state, &hub.session_list(), &heads);
        drains
            .iter()
            .for_each(|drain| slow.offered(drain, true, now));
        drains.len()
    };
    let slots = |max_sessions, draining| {
        let capacity = MachineCapacity {
            max_sessions,
            draining,
        };
        (state.session_maintenance).observe_capacity("slow-retry", capacity);
    };
    assert_eq!(round(true), 0, "the first wait");
    hub.set_paused("actor", true);
    assert_eq!(round(true), 0, "paused");
    hub.set_paused("actor", false);
    assert_eq!(round(false), 0, "its rules hold it");
    slots(0, false);
    assert_eq!(round(true), 0, "no slot");
    slots(8, true);
    assert_eq!(round(true), 0, "the Machine is draining");
    slots(8, false);
    for status in [Status::Crashed, Status::Interrupted, Status::Busy] {
        hub.set_status("actor", status, None);
        assert_eq!(round(true), 0, "{status:?}");
    }
    hub.set_status("actor", Status::Exited, None);
    let offers: usize = (0..50).map(|_| round(true)).sum();
    assert_eq!(offers, 10);
}

/// H45, with the facts that the actor reports.
#[tokio::test]
async fn an_interrupted_actor_goes_on_only_after_a_restart() {
    let (world, mut heads) = pair("interrupted").await;
    let state = world.state();
    let hub = &state.hub;
    hub.set_status("actor", Status::Interrupted, None);
    let mut target = false;
    let mut round = |target, cut_off, stop_asked| {
        let back = ActorHead {
            came_back: true,
            by_itself: false,
            awaits_target: target,
            cut_off,
            stop_asked,
            ..head("a")
        };
        heads.insert("actor".into(), Some(back));
        let drains = retry_waiting_sessions(state, &hub.session_list(), &heads);
        (drains.len(), waiting(hub, "actor").unwrap().1)
    };
    // Again and again, so the reason stays on show.
    for _ in 0..3 {
        assert_eq!(
            round(target, false, true),
            (0, wait_reason::STOPPED.to_owned())
        );
    }
    assert_eq!(
        round(target, false, false),
        (0, wait_reason::STOPPED.to_owned())
    );
    assert_eq!(round(target, true, false).0, 1);
    // The execution Machine is back: a stop outweighs that, nothing else does.
    target = true;
    assert_eq!(round(target, false, true).0, 0);
    assert_eq!(round(target, false, false).0, 1);
}

/// H16. Nothing leaves for it, and the reason stays on show until it is over.
#[tokio::test]
async fn an_actor_whose_session_failed_again_shows_why_its_prompt_waits() {
    let (world, mut heads) = pair("failed-again").await;
    let hub = &world.state().hub;
    hub.set_status("actor", Status::Crashed, None);
    let sessions = hub.session_list();
    let shown = || {
        let meta = hub.session_info("actor").unwrap().meta;
        (meta.resource_wait, meta.resource_wait_kind)
    };
    let mut round = |failed_again| {
        let waits = ActorHead {
            after_wait: !failed_again,
            by_itself: !failed_again,
            failed_again,
            ..head("a")
        };
        heads.insert("actor".into(), Some(waits));
        let drains = retry_waiting_sessions(world.state(), &sessions, &heads);
        show_what_stays(hub, &sessions, &heads);
        drains.len()
    };
    let reason = Some(wait_reason::FAILED_AGAIN.to_owned());
    let kind = Some(crate::model::ResourceWaitKind::Stopped);
    for _ in 0..3 {
        assert_eq!((round(true), shown()), (0, (reason.clone(), kind)));
        assert!(waiting(hub, "actor").is_none(), "no wait on record");
    }
    round(false);
    assert_eq!(shown(), (None, None));
}

/// H11: the actor itself knows that it waits for its execution Machine, and
/// says so when the Hub has no wait on record.
#[tokio::test]
async fn an_actor_shows_what_it_waits_for() {
    let (world, mut heads) = pair("shown").await;
    let state = world.state();
    let mut shown = |awaits_target, reason: Option<&str>| {
        state.hub.clear_resource_wait("actor");
        let back = ActorHead {
            came_back: true,
            by_itself: false,
            awaits_target,
            reason: reason.map(str::to_owned),
            ..head("a")
        };
        heads.insert("actor".into(), Some(back));
        let drains = retry_waiting_sessions(state, &state.hub.session_list(), &heads);
        assert_eq!(drains.len(), 1);
        waiting(&state.hub, "actor").unwrap().1
    };
    assert_eq!(shown(true, None), TARGET_WAIT_REASON);
    assert_eq!(shown(false, Some(wait_reason::MEMORY)), wait_reason::MEMORY);
    // One that nobody listed would be shown as a warning about the account.
    assert_eq!(shown(false, Some("unheard of")), EXPLICIT_RETRY_WAIT);
    assert_eq!(shown(false, None), EXPLICIT_RETRY_WAIT);
}

/// H23, H26 and H27: conditions that only maintenance looks at before a drain.
#[tokio::test]
async fn an_actor_waits_for_its_machine_its_workspace_and_its_provider() {
    let (world, mut heads) = pair("blocked-way").await;
    let state = world.state();
    let round =
        |heads: &Heads| retry_waiting_sessions(state, &state.hub.session_list(), heads).len();
    waits_since(&state.hub, "actor", 1);
    let requested = ActorHead {
        requested: true,
        ..head("a")
    };
    heads.insert("actor".into(), Some(requested));
    assert_eq!(round(&heads), 1);

    let preparing = &state.workspace_preparations;
    preparing.lock().insert("actor".into());
    assert_eq!(round(&heads), 0, "the workspace is being prepared");
    preparing.lock().remove("actor");

    let key = provider_fence_key_for_session(&state.hub, "actor").unwrap();
    let fences = &state.plugin_lifecycle_fences;
    (fences.write()).insert(key.clone(), PluginFenceState::Uninstalling);
    assert_eq!(round(&heads), 0, "the Provider is being removed");
    fences.write().remove(&key);
    assert_eq!(round(&heads), 1);

    session(state, "far", "never-connected", "matrix-pi-openai");
    state.hub.set_status("far", Status::Exited, None);
    let heads = Heads::from([("far".to_owned(), Some(head("f")))]);
    assert_eq!(round(&heads), 0);
    let (_, reason) = waiting(&state.hub, "far").unwrap();
    assert_eq!(reason, MACHINE_CONNECTION_WAIT);
}

/// Queues that cannot be read.
struct Broken(std::sync::atomic::AtomicBool);

impl ActorQueues for Broken {
    fn heads(&self) -> futures::future::BoxFuture<'_, anyhow::Result<Heads>> {
        Box::pin(async {
            anyhow::ensure!(!self.0.load(std::sync::atomic::Ordering::SeqCst), "broken");
            Ok(Heads::from([("actor".to_owned(), Some(head("a")))]))
        })
    }

    fn go_on(&self, _: ActorDrain) -> futures::future::BoxFuture<'_, anyhow::Result<bool>> {
        Box::pin(async { Ok(true) })
    }
}

/// The Hub's own queue of such a session is empty, which would end its wait.
#[tokio::test]
async fn sessions_of_actors_are_left_alone_while_their_queues_cannot_be_read() {
    let (world, _) = pair("unreadable").await;
    let sessions = world.state().hub.session_list();
    let source = Source::default();
    let broken = Arc::new(Broken(true.into()));
    assert!(source.install(broken.clone()));
    assert!(source.heads(&sessions).await.is_none(), "nobody knows yet");
    broken.0.store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(source.heads(&sessions).await.unwrap().heads.len(), 1);
    broken.0.store(true, std::sync::atomic::Ordering::SeqCst);
    let read = source.heads(&sessions).await.unwrap();
    assert!(read.heads.is_empty());
    let left_out = |id: &str| read.sessions.iter().all(|meta| meta.id != id);
    assert!(left_out("actor") && !left_out("hub"));
}

/// One queue that a test can change.
struct Fixed(parking_lot::Mutex<Option<ActorHead>>);

impl ActorQueues for Fixed {
    fn heads(&self) -> futures::future::BoxFuture<'_, anyhow::Result<Heads>> {
        let head = self.0.lock().clone();
        Box::pin(async { Ok(Heads::from([("actor".to_owned(), head)])) })
    }

    fn go_on(&self, _: ActorDrain) -> futures::future::BoxFuture<'_, anyhow::Result<bool>> {
        Box::pin(async { Ok(true) })
    }
}

/// A sleeping session gives up its worker slot for an actor's prompt as well,
/// and the Machine page counts it.
#[tokio::test]
async fn a_waiting_actor_counts_for_its_machine() {
    let (world, _) = pair("counted").await;
    let state = world.state();
    let queue = Arc::new(Fixed(parking_lot::Mutex::new(None)));
    assert!(state.session_maintenance.actors.install(queue.clone()));
    let waits = async |head: Option<ActorHead>| {
        *queue.0.lock() = head;
        let source = &state.session_maintenance.actors;
        source.heads(&state.hub.session_list()).await.unwrap();
        // Another part of the Controller noted why it waits.
        wait(&state.hub, "actor", wait_reason::WORKER_SLOTS);
        has_waiters(state, "counted")
    };
    assert!(!waits(None).await);
    assert!(waits(Some(head("a"))).await);
    state.hub.set_paused("actor", true);
    assert!(!waits(Some(head("a"))).await);
    let requested = ActorHead {
        requested: true,
        ..head("a")
    };
    assert!(waits(Some(requested)).await);
}

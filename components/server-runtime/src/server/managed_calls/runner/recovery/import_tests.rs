//! A start that finds open calls: today's recovery on the old tables, against the
//! import and the same recovery on the actors.
use std::{collections::BTreeSet, path::Path};

use anyhow::Result;
use rand::{Rng as _, SeedableRng as _, rngs::StdRng, seq::SliceRandom as _};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::*;
use crate::{
    actor_runtime::tests::{
        Host,
        notices::{
            calls::{Commands, calls_beside, delete_session},
            session, settle,
        },
    },
    core::{DispatchReq, Event, Status},
    ledger_format,
    managed_calls::{
        Request,
        lifecycle::State,
        notice::{call_notice, wants_notice},
    },
    server::{capability_exposure::test_support::Fixture, peer_notices::tests::fixture},
    store::{
        NoticeDeliveryState, completion_id_for_call,
        fixtures::{managed_call, managed_call_in},
        notices::start::NoticeHold,
        preferences::faults::failing_at,
    },
};

const PARENTS: [&str; 3] = ["open", "other", "closing"];
/// Longer than each deadline of the recovery.
const LONG: i64 = 3_600_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Child {
    /// No session was made for it.
    None,
    /// It works on the prompt.
    Busy,
    /// Its turn ended, and nobody has recorded the result.
    Done,
    /// Its worker was lost with the prompt.
    Crashed,
}

/// One call as the last Controller left it.
#[derive(Clone)]
struct Left {
    request: Request,
    /// Each version, the first one queued.
    versions: Vec<Record>,
    owner_turn: Option<i64>,
    child: Child,
}

impl Left {
    fn last(&self) -> &Record {
        self.versions.last().unwrap()
    }
}

fn left(rng: &mut StdRng, n: usize, now: i64) -> Left {
    let parent = PARENTS[rng.gen_range(0..3)];
    let (call, child, request) = (format!("c{n}"), format!("k{n}"), format!("r{n}"));
    // Some wait since a moment, others for longer than any deadline.
    let at = now - if rng.gen_bool(0.5) { 1000 } else { LONG };
    let ids = [parent, call.as_str(), child.as_str(), request.as_str()];
    let (record, request) = managed_call(ids, "look", rng.gen_bool(0.7), at);
    let mut versions = vec![record];
    let mut go = |to: State| {
        let mut next = managed_call_in(versions.last().unwrap(), to, at);
        if to == State::Running && next.child_cursor.is_none() && n % 5 != 0 {
            next.child_cursor = Some(0);
        }
        if to == State::Running {
            // A launch records what the child works on.
            next.input_revision = Some(format!("sha256:{}", "a".repeat(64)));
        }
        versions.push(next);
    };
    let paths: [&[State]; 8] = [
        &[],
        &[State::Starting],
        &[State::Starting, State::Running],
        &[State::Starting, State::Running],
        &[State::Starting, State::Running, State::WaitingInput],
        &[State::Starting, State::Stopping],
        &[State::Starting, State::Running, State::Stopping],
        &[State::Starting, State::Running, State::Completed],
    ];
    paths[n % 8].iter().for_each(|to| go(*to));
    let last = versions.last().unwrap();
    if !last.state.terminal() && rng.gen_bool(0.25) {
        let mut next = last.clone();
        next.revision += 1;
        next.cancel_requested_at_ms = Some(at);
        versions.push(next);
    }
    let ran = versions.iter().any(|one| one.state == State::Running);
    let children = [Child::None, Child::Busy, Child::Done, Child::Crashed];
    Left {
        request,
        child: *children[usize::from(!ran) * 4..]
            .choose(rng)
            .unwrap_or(&Child::None),
        owner_turn: rng.gen_bool(0.5).then_some(3),
        versions,
    }
}

/// A Controller that has just started on what the last one left.
struct Start {
    fixture: Fixture,
    dispatched: mpsc::Receiver<DispatchReq>,
}

impl Start {
    async fn new(all: &[Left]) -> Result<Self> {
        let fixture = fixture().await;
        let hub = &fixture.state.hub;
        let store = fixture.state.store.as_ref().unwrap();
        for parent in PARENTS {
            fixture.add(parent, "codex", false).await;
            hub.set_status(parent, Status::Running, None);
        }
        for left in all {
            store
                .admit_managed_call_in_turn(&left.versions[0], &left.request, left.owner_turn)
                .await?;
            for step in left.versions.windows(2) {
                assert!(store.advance_managed_call(&step[0], &step[1]).await?);
            }
            let child = left.last().child_session_id.as_str();
            if left.child == Child::None {
                continue;
            }
            fixture.add(child, "codex", false).await;
            let says = |what: &str, text: &str| Event::Update {
                update: json!({"sessionUpdate": what, "content": {"type": "text", "text": text}}),
            };
            hub.set_status(child, Status::Busy, None);
            hub.push(child, says("user_message_chunk", "look"));
            hub.push(child, says("agent_message_chunk", "found nothing"));
            match left.child {
                Child::Done => hub.push(
                    child,
                    Event::TurnEnd {
                        stop_reason: "end_turn".into(),
                        usage: None,
                    },
                ),
                Child::Crashed => hub.set_status(child, Status::Crashed, None),
                Child::None | Child::Busy => {}
            }
        }
        // What was told before is settled. Only then can the notices move.
        store
            .execute_for_test("UPDATE managed_call_notices SET state='consumed'")
            .await?;
        hub.set_closing("closing", true);
        let (tell, dispatched) = mpsc::channel(1024);
        hub.set_dispatch_tx(tell);
        Ok(Self {
            fixture,
            dispatched,
        })
    }

    fn store(&self) -> &Store {
        self.fixture.state.store.as_ref().unwrap()
    }

    /// The parent and the ID of every notice that the Hub got.
    fn hub_told(&mut self) -> BTreeSet<(String, String)> {
        let mut told = BTreeSet::new();
        while let Ok(one) = self.dispatched.try_recv() {
            assert!(told.insert((one.session_id, one.cmid.unwrap_or_default())));
        }
        for one in self.fixture.state.hub.queued_call_notices() {
            assert!(told.insert(one), "twice");
        }
        told
    }
}

/// Everything but the time at which this test did it.
fn timeless(record: &Record) -> Value {
    let mut record = json!(record);
    let fields = record.as_object_mut().unwrap();
    fields.retain(|name, _| !name.ends_with("_at_ms"));
    record
}

fn floor(dir: &Path) -> std::path::PathBuf {
    dir.join("floor.json")
}

/// The calls can move next.
async fn prepare(start: &Start, host: &Arc<Host>, dir: &Path) -> Result<NoticeHold> {
    let (store, ledger, floor) = (start.store(), host.ledger(), floor(dir));
    let text = json!({"schema": 1, "readerSchema": ledger_format::WORK});
    std::fs::write(&floor, text.to_string())?;
    store
        .connect_calls(ledger, Arc::new(Commands::new(Arc::clone(host))))
        .await?;
    store.hold_notices()
}

async fn import(start: &Start, hold: &NoticeHold, host: &Host, dir: &Path) -> Result<()> {
    let store = start.store();
    store
        .move_notices_for_test(hold, dir, host.ledger(), &floor(dir))
        .await
}

/// Import and recover, and say what must be the same as without the import.
async fn compare(seed: u64, crash: Option<&'static str>) -> Result<BTreeSet<String>> {
    let mut rng = StdRng::seed_from_u64(seed);
    let now = chrono::Utc::now().timestamp_millis();
    let count = rng.gen_range(8..24);
    let all: Vec<_> = (0..count).map(|n| left(&mut rng, n, now)).collect();
    let (mut old, mut new) = (Start::new(&all).await?, Start::new(&all).await?);
    let dir = tempfile::tempdir()?;
    let host = Arc::new(calls_beside(dir.path(), Some(new.store())).await?);
    delete_session(&host, "closing").await?;

    new.store()
        .prepare_call_outbox_for_test(dir.path(), host.ledger())
        .await?;
    let hold = prepare(&new, &host, dir.path()).await?;
    let before = new.store().active_managed_calls().await?;
    let moved = match crash {
        Some(point) => failing_at(point, import(&new, &hold, &host, dir.path())).await,
        None => import(&new, &hold, &host, dir.path()).await,
    };
    drop(hold);
    let stays = crash == Some("before the ledger commit");
    assert_eq!(moved.is_err(), stays, "{seed} {crash:?}: {moved:?}");
    assert_eq!(new.store().calls_tell_themselves().await?, !stays);
    assert_eq!(new.store().notices_tell_themselves().await?, !stays);
    assert!(new.store().active_managed_calls().await? == before);
    for table in ["deliveries", "effects"] {
        let sql = format!("SELECT count(*) FROM {table}");
        assert_eq!(host.scalar(&sql), 0, "the import sends nothing");
    }
    assert!(new.hub_told().is_empty());

    let mut reached = BTreeSet::new();
    recover_until_it_waits(&old.fixture.state).await;
    recover_until_it_waits(&new.fixture.state).await;
    settle(&host).await?;

    let hub_told = old.hub_told();
    if stays {
        assert_eq!(new.hub_told(), hub_told, "{seed}");
    } else {
        assert!(new.hub_told().is_empty(), "the actors told it already");
    }
    for left in &all {
        let was = left.last();
        let (id, parent) = (&was.call_id, &was.placement.parent_session_id);
        let case = format!("{seed} {crash:?} {id} {:?} {:?}", was.state, left.child);
        let end = old.store().managed_call(parent, id).await?.unwrap();
        let same = new.store().managed_call(parent, id).await?.unwrap();
        assert_eq!(timeless(&end), timeless(&same), "{case}");
        let error = end.error.as_ref().map_or("", |error| error.code.as_str());
        reached.insert(format!("{} {} {error}", was.state.code(), end.state.code()));

        let ended = end.state.terminal() && !was.state.terminal();
        let notice = completion_id_for_call(id);
        let delivery = old.store().call_notice_delivery(parent, id).await?;
        let told = hub_told.contains(&(parent.clone(), notice.clone()));
        let open = parent != "closing";
        assert_eq!(told, ended && wants_notice(&end) && open, "{case}");
        if ended && wants_notice(&end) && !open {
            assert_eq!(delivery.unwrap().state, NoticeDeliveryState::Unknown);
        }
        if stays {
            continue;
        }
        let by_actor = session(&host, &format!("session:{parent}")).told;
        let by_actor: Vec<_> = by_actor
            .iter()
            .filter(|(told, _)| *told == notice)
            .collect();
        assert_eq!(by_actor.len(), usize::from(told), "{case}");
        assert!(by_actor.iter().all(|(_, text)| *text == call_notice(&end)));
        for of in [parent, &was.child_session_id] {
            if of == "closing" {
                continue;
            }
            let session = session(&host, &format!("session:{of}"));
            assert_eq!(
                session.ended.contains(id),
                ended,
                "{case}: the lease of {of}"
            );
        }
    }
    let keys = |all: Vec<crate::store::task_notifications::Intent>| -> BTreeSet<_> {
        let all = all.into_iter();
        // The marker is the time of the end. Both sides end a call at their own time.
        all.map(|one| {
            let ended_before = one.marker.parse::<i64>().is_ok_and(|at| at < now);
            let marker = if ended_before {
                one.marker
            } else {
                "now".into()
            };
            (one.dedupe_key, one.owner_user_id, marker)
        })
        .collect()
    };
    let expected = keys(old.store().due_intents(i64::MAX, 1000).await?);
    let found = keys(new.store().due_intents(i64::MAX, 1000).await?);
    assert_eq!(
        host.scalar("SELECT count(*) FROM core_calls_occurrences"),
        0
    );
    assert_eq!(found, expected, "{seed} {crash:?}: the pushes");
    assert_eq!(host.scalar("SELECT count(*) FROM effects"), 0);
    Ok(reached)
}

/// The futures of a runner are too large for the stack of a test in a debug build.
#[test]
fn imported_calls_recover_as_they_do_today() -> Result<()> {
    let run = || tokio::runtime::Runtime::new()?.block_on(recover_all());
    let thread = std::thread::Builder::new().stack_size(16 << 20);
    thread.spawn(run)?.join().expect("the test ends")
}

async fn recover_all() -> Result<()> {
    let mut reached = BTreeSet::new();
    for seed in 0..12 {
        reached.extend(compare(seed, None).await?);
    }
    for seed in 12..15 {
        for crash in ["before the ledger commit", "after the ledger commit"] {
            reached.extend(compare(seed, Some(crash)).await?);
        }
    }
    for from in ["queued", "starting", "running", "waiting_input", "stopping"] {
        let from = format!("{from} ");
        assert!(reached.iter().any(|one| one.starts_with(&from)), "{from}");
    }
    for what in [
        "running failed launch_lost",
        "running failed child_removed",
        "running failed child_crashed",
        "running completed ",
        // Nobody knows more, so it stays as it is.
        "running running ",
        "stopping cancelled ",
        "queued cancelled ",
    ] {
        assert!(reached.contains(what), "{what}: {reached:?}");
    }
    Ok(())
}

/// Once this process may run calls, a row does not say everything about them.
#[tokio::test]
async fn calls_move_only_before_the_first_runner() -> Result<()> {
    let start = Start::new(&[]).await?;
    let dir = tempfile::tempdir()?;
    let host = Arc::new(calls_beside(dir.path(), Some(start.store())).await?);
    start
        .store()
        .prepare_call_outbox_for_test(dir.path(), host.ledger())
        .await?;
    let hold = prepare(&start, &host, dir.path()).await?;
    crate::server::managed_calls::Coordinator::start(&start.fixture.state);
    let late = import(&start, &hold, &host, dir.path()).await.unwrap_err();
    assert!(format!("{late:#}").contains("only while the Controller starts"));
    assert!(!start.store().calls_tell_themselves().await?);
    Ok(())
}

//! `call:<id>` beside the notices and made-up sessions, compared with what the
//! main Store does with the same requests.
use std::{
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use anyhow::Context as _;

use super::*;
use crate::managed_calls::{
    lifecycle::{Record, State as Phase},
    notice::{call_notice, wants_notice},
};
use crate::server::call_actor::{
    self, Admit, CallActor, Command as Call, approvals::ApprovalActor,
};
use crate::store::fixtures::{managed_call, managed_call_in};
use crate::store::managed_calls::{
    CallCommands,
    approvals::steps,
    ledger::{self as call_rows, CallTables, reads},
};
use crate::store::{Store, completion_id_for_call};

mod approvals;

const PARENTS: [&str; 2] = ["a", "b"];

pub(crate) async fn calls_home(path: &Path) -> Result<Host> {
    let host = home(path)
        .await?
        .with_rust_actor(CallActor)
        .with_rust_actor(ApprovalActor);
    host.ledger().install_core::<CallTables>()?;
    Ok(host)
}

async fn say(host: &Host, op: &str, id: &str, call: &Call) -> Result<call_actor::Reply> {
    let actor = format!("call:{id}");
    let turn = Turn {
        component: Some("calls"),
        input: json!(call),
        ..request(host.ledger().epoch(), &actor, op, 0)
    };
    let reply = host.turn_reply(&turn, None).await?.reply;
    Ok(serde_json::from_value(reply.context("no reply")?)?)
}

fn row(host: &Host, id: &str) -> Option<call_rows::Entry> {
    host.ledger().read(|db| reads::one(db, id)).unwrap()
}

fn advance(from: &Record, steps: &[Record]) -> Call {
    Call::Advance {
        revision: from.revision,
        digest: call_rows::digest(from).unwrap(),
        steps: steps.to_vec(),
    }
}

/// The parent is gone, and its session says so.
pub(crate) async fn delete_session(host: &Host, id: &str) -> Result<()> {
    let actor = format!("session:{id}");
    let turn = Turn {
        component: Some("fake-session"),
        input: json!(Does::Refuse(Some(Refusal::Deleted))),
        ..request(host.ledger().epoch(), &actor, "deleted", 0)
    };
    host.turn_reply(&turn, None).await?;
    Ok(())
}

/// The way from the Store to the actors.
pub(crate) struct Commands {
    host: Arc<Host>,
    turns: AtomicUsize,
}

impl Commands {
    pub(crate) fn new(host: Arc<Host>) -> Self {
        let turns = AtomicUsize::new(0);
        Self { host, turns }
    }

    async fn say(&self, id: &str, call: Call) -> Result<call_actor::Reply> {
        let turn = self.turns.fetch_add(1, Ordering::Relaxed);
        say(&self.host, &format!("store/{turn}"), id, &call).await
    }
}

type Said<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

impl CallCommands for Commands {
    fn advance<'a>(&'a self, from: &'a Record, steps: &'a [Record]) -> Said<'a, bool> {
        Box::pin(async move {
            match self.say(&from.call_id, advance(from, steps)).await? {
                call_actor::Reply::Call { .. } => Ok(true),
                call_actor::Reply::Stale => Ok(false),
                other => anyhow::bail!("{other:?}"),
            }
        })
    }

    fn reserve<'a>(&'a self, call: &'a str, identity: &'a str) -> Said<'a, String> {
        Box::pin(async move {
            let identity = identity.to_owned();
            match self.say(call, Call::Reserve { identity }).await? {
                call_actor::Reply::Source { call } => Ok(call),
                other => anyhow::bail!("{other:?}"),
            }
        })
    }

    fn dismiss<'a>(&'a self, call: &'a str, dismissed: bool) -> Said<'a, bool> {
        Box::pin(async move {
            let said = self.say(call, Call::Dismiss { dismissed }).await?;
            Ok(matches!(said, call_actor::Reply::Call { .. }))
        })
    }

    fn read<'a>(&'a self, call: &'a str) -> Said<'a, ()> {
        Box::pin(async move { self.say(call, Call::Read).await.map(drop) })
    }

    fn cleared<'a>(&'a self, call: &'a str, before_ms: i64, generation: u64) -> Said<'a, ()> {
        let command = Call::Cleared {
            before_ms,
            clear_generation: generation,
        };
        Box::pin(async move { self.say(call, command).await.map(drop) })
    }

    fn approvals<'a>(&'a self, parent: &'a str, command: steps::Command) -> Said<'a, steps::Reply> {
        let op = format!("approvals/{}", uuid::Uuid::new_v4());
        Box::pin(async move { approvals::say(&self.host, &op, parent, command).await })
    }
}

async fn main_store(dir: &Path) -> Result<Store> {
    let url = format!("sqlite://{}?mode=rwc", dir.join("main.sqlite").display());
    let store = Store::connect(&url, dir.join("artifacts")).await?;
    store.migrate().await?;
    let owner = "INSERT INTO users(id, username, password_algo, password_hash) \
        VALUES ('owner', 'owner', 'fixture', 'fixture')";
    store.execute_for_test(owner).await?;
    for id in PARENTS {
        let mut session = crate::store::fixtures::session(id);
        // Nobody gets a push about the calls of the other one.
        session.owner_user_id = (id == "a").then(|| "owner".into());
        store.insert_session(&session).await?;
    }
    Ok(store)
}

/// Both sides, and every version of every call so far.
struct Pair {
    store: Store,
    host: Host,
    versions: Vec<Vec<Record>>,
    turns: usize,
}

impl Pair {
    async fn say(&mut self, id: &str, call: &Call) -> Result<call_actor::Reply> {
        self.turns += 1;
        say(&self.host, &format!("op/{}", self.turns), id, call).await
    }

    async fn admit(&mut self, rng: &mut StdRng, now: i64) -> Result<&'static str> {
        let parent = PARENTS[rng.gen_range(0..2)];
        let child = format!("{parent}-{}", rng.gen_range(0..4));
        let request = format!("r{}", rng.gen_range(0..25));
        let call = format!("c{now}");
        let text = if rng.gen_bool(0.9) { "look" } else { "read" };
        let ids = [parent, call.as_str(), child.as_str(), request.as_str()];
        let (record, request) = managed_call(ids, text, rng.gen_bool(0.6), now);
        let turn = rng.gen_bool(0.7).then_some(now / 10);
        let main = self
            .store
            .admit_managed_call_in_turn(&record, &request, turn)
            .await;
        let new = Call::Admit(Box::new(Admit {
            record: record.clone(),
            request,
            owner_turn: turn,
            owner: (parent == "a").then(|| "owner".into()),
            clear_generation: 0,
            approval: None,
        }));
        let actor = self.say(&call, &new).await?;
        Ok(match (main, actor) {
            (Ok(main), call_actor::Reply::Call { call: kept, .. }) => {
                assert_eq!(main.call_id, kept);
                if kept == call {
                    self.versions.push(vec![record]);
                    "admitted"
                } else {
                    "repeated"
                }
            }
            (Err(_), call_actor::Reply::Refused { .. }) => "refused",
            (main, actor) => panic!("{} and {actor:?}", main.is_ok()),
        })
    }

    async fn advance(&mut self, rng: &mut StdRng, at: usize, now: i64) -> Result<&'static str> {
        let versions = &self.versions[at];
        let stale = versions.len() > 1 && rng.gen_bool(0.15);
        let from = versions[versions.len() - 1 - usize::from(stale)].clone();
        let mut steps = Vec::new();
        let mut last = from.clone();
        for _ in 0..rng.gen_range(1..3) {
            let next = if rng.gen_bool(0.15) {
                let mut next = last.clone();
                next.revision += 1;
                next.updated_at_ms = now;
                next.cancel_requested_at_ms = Some(now);
                next
            } else {
                let to = [
                    Phase::Starting,
                    Phase::Running,
                    Phase::Running,
                    Phase::Stopping,
                    Phase::Completed,
                    Phase::Failed,
                    Phase::Cancelled,
                ][rng.gen_range(0..7)];
                managed_call_in(&last, to, now)
            };
            let fits = last.accepts(&next) || last.accepts_cancel_request(&next);
            // Now and then a step that must be refused.
            if fits || rng.gen_bool(0.1) {
                last = next.clone();
                steps.push(next);
            }
        }
        if steps.is_empty() {
            return Ok("nothing");
        }
        let id = from.call_id.clone();
        let mut said = "";
        for again in [false, true] {
            let main = self.store.advance_managed_call_through(&from, &steps).await;
            let actor = self.say(&id, &advance(&from, &steps)).await;
            said = match (main, actor) {
                (Ok(true), Ok(call_actor::Reply::Call { revision, .. })) => {
                    assert!(!again, "taken twice");
                    assert_eq!(revision, last.revision);
                    self.versions[at].push(last.clone());
                    "advanced"
                }
                (Ok(false), Ok(call_actor::Reply::Stale)) => said,
                // The main Store looks at the steps first.
                (Err(_), Err(_) | Ok(call_actor::Reply::Stale)) => "impossible",
                (main, actor) => panic!("{id}: {main:?} and {actor:?}"),
            };
        }
        Ok(said)
    }

    async fn anything(&mut self, rng: &mut StdRng, at: usize, now: i64) -> Result<&'static str> {
        let record = self.versions[at].last().unwrap().clone();
        let (id, parent) = (&record.call_id, &record.placement.parent_session_id);
        let notice = completion_id_for_call(id);
        Ok(match rng.gen_range(0..5) {
            0 => {
                let identity = format!("i{}", rng.gen_range(0..2));
                let main = self.store.reserve_review_input(&record, &identity).await?;
                let actor = self.say(id, &Call::Reserve { identity }).await?;
                let source = call_actor::Reply::Source {
                    call: main.call_id.clone(),
                };
                assert_eq!(actor, source);
                if main.call_id == *id {
                    "reserved"
                } else {
                    "reused"
                }
            }
            1 => {
                if record.state.terminal() && wants_notice(&record) {
                    self.store
                        .mark_call_notice_consumed_for_result_read(parent, id, &notice, now)
                        .await?;
                }
                self.say(id, &Call::Read).await?;
                "read"
            }
            2 => {
                let dismissed = rng.gen_bool(0.7);
                let main = self.store.dismiss_managed_call(parent, id, dismissed);
                let main = main.await?;
                let actor = self.say(id, &Call::Dismiss { dismissed }).await?;
                assert_eq!(main, matches!(actor, call_actor::Reply::Call { .. }));
                "dismissed"
            }
            3 => {
                settle(&self.host).await?;
                self.store
                    .clear_conversation(parent, now, None, None, None)
                    .await?;
                let cleared = Call::Cleared {
                    before_ms: now,
                    clear_generation: 0,
                };
                for call in self.versions.clone() {
                    if call[0].placement.parent_session_id == *parent {
                        self.say(&call[0].call_id, &cleared).await?;
                    }
                }
                "cleared"
            }
            _ => {
                settle(&self.host).await?;
                self.store
                    .mark_call_notice_unknown(parent, &notice, "dispatch_unconfirmed", None, now)
                    .await?;
                let (actor, turn) = (format!("session:{parent}"), format!("lose/{now}"));
                let turn = Turn {
                    component: Some("fake-session"),
                    input: json!(Does::Lose(notice)),
                    ..request(self.host.ledger().epoch(), &actor, &turn, 0)
                };
                self.host.turn_reply(&turn, None).await?;
                "lost"
            }
        })
    }

    async fn compare(&self, case: &str) -> Result<()> {
        settle(&self.host).await?;
        assert!(self.host.parked_deliveries(10)?.is_empty(), "{case}");
        for versions in &self.versions {
            let id = &versions[0].call_id;
            let parent = &versions[0].placement.parent_session_id;
            let child = &versions[0].child_session_id;
            let case = format!("{case} {id}");
            let entry = row(&self.host, id).context("no call")?;
            let main = self.store.managed_call(parent, id).await?;
            assert!(main.as_ref() == Some(&entry.record), "{case}");
            assert!(versions.last() == Some(&entry.record), "{case}");
            let main = self.store.managed_call_input(parent, id).await?;
            assert!(main.as_ref() == Some(&entry.request), "{case}");
            let main = self.store.managed_call_dismissed(parent, id).await?;
            assert_eq!(entry.dismissed, main, "{case}");
            let main = self.store.managed_call_owner_turn(parent, id).await?;
            assert_eq!(entry.owner_turn, main, "{case}");

            let over = entry.record.state.terminal();
            for session_of in [parent, child] {
                let session = session(&self.host, &format!("session:{session_of}"));
                assert_eq!(session.ended.contains(id), over, "{case}: {session_of}");
            }
            let notice = completion_id_for_call(id);
            let main = self.store.call_notice_delivery(parent, id).await?;
            let read = |db: &Connection| rows::one(db, parent, &notice);
            let actor = self.host.ledger().read(read)?;
            assert_eq!(
                actor.map(|entry| (entry.notice.state, entry.notice.reason)),
                main.map(|main| (main.state, main.reason)),
                "{case}"
            );
            let session = session(&self.host, &format!("session:{parent}"));
            let told = session.told.iter().filter(|(told, _)| *told == notice);
            let told: Vec<_> = told.map(|(_, text)| text.clone()).collect();
            let text = (over && wants_notice(&entry.record)).then(|| call_notice(&entry.record));
            // One that was read first may never have been told.
            assert!(told.len() <= 1 && (told.is_empty() || told.last() == text.as_ref()));
            assert!(!told.is_empty() || text.is_none() || entry.read, "{case}");
        }
        for parent in PARENTS {
            let page = self.host.ledger().read(|db| reads::page(db, parent, None));
            let page: Vec<_> = page?.into_iter().map(|entry| entry.record).collect();
            assert!(page == self.store.managed_calls(parent, None).await?);
        }
        let of = |all: Vec<crate::store::task_notifications::Intent>| -> BTreeSet<_> {
            let all = all.into_iter();
            all.map(|one| {
                let ids = [one.dedupe_key, one.owner_user_id, one.session_id];
                (ids, one.category.code(), one.destination, one.marker)
            })
            .collect()
        };
        let main = of(self.store.due_intents(i64::MAX, 1000).await?);
        let due = |db: &Connection| reads::due(db, i64::MAX, 1000);
        assert_eq!(of(self.host.ledger().read(due)?), main, "{case}");
        assert_eq!(self.host.scalar("SELECT count(*) FROM effects"), 0);
        Ok(())
    }
}

/// Any order of requests, each change repeated, with stale and impossible ones,
/// and restarts.
#[tokio::test]
async fn a_call_does_what_it_does_today() -> Result<()> {
    let mut reached = BTreeSet::new();
    for seed in 0..20 {
        let mut rng = StdRng::seed_from_u64(seed);
        let (main, ledger) = (tempdir()?, tempdir()?);
        let mut pair = Pair {
            store: main_store(main.path()).await?,
            host: calls_home(ledger.path()).await?,
            versions: Vec::new(),
            turns: 0,
        };
        for now in 1..=70 {
            let at = (!pair.versions.is_empty()).then(|| rng.gen_range(0..pair.versions.len()));
            reached.insert(match (rng.gen_range(0..12), at) {
                (0..=2, _) | (_, None) => pair.admit(&mut rng, now).await?,
                (3..=7, Some(at)) => pair.advance(&mut rng, at, now).await?,
                (8, _) => {
                    pair.host.shutdown().await?;
                    let other = calls_home(tempdir()?.path()).await?;
                    drop(std::mem::replace(&mut pair.host, other));
                    pair.host = calls_home(ledger.path()).await?;
                    "restarted"
                }
                (_, Some(at)) => pair.anything(&mut rng, at, now).await?,
            });
            if now % 10 == 0 {
                pair.compare(&format!("seed {seed} step {now}")).await?;
            }
        }
        for version in pair.versions.iter().filter_map(|all| all.last()) {
            reached.insert(version.state.code());
        }
        pair.host.shutdown().await?;
    }
    for what in [
        "admitted",
        "repeated",
        "refused",
        "advanced",
        "impossible",
        "reserved",
        "reused",
        "read",
        "dismissed",
        "cleared",
        "lost",
        "restarted",
        "completed",
        "failed",
        "cancelled",
    ] {
        assert!(reached.contains(what), "{what}: {reached:?}");
    }
    Ok(())
}

async fn admitted(host: &Host, ids: [&str; 4], now: i64) -> Result<Record> {
    let (record, request) = managed_call(ids, "look", true, now);
    let new = Admit {
        record: record.clone(),
        request,
        owner_turn: None,
        owner: None,
        clear_generation: 0,
        approval: None,
    };
    let new = Call::Admit(Box::new(new));
    say(host, &format!("new/{}", ids[1]), ids[1], &new).await?;
    Ok(record)
}

/// The parent still hears of a call that runs while its conversation is
/// cleared. A result of the largest size arrives whole.
#[tokio::test]
async fn a_call_outlives_a_clear() -> Result<()> {
    let dir = tempdir()?;
    let host = calls_home(dir.path()).await?;
    let queued = admitted(&host, ["s", "c1", "k1", "r1"], 1).await?;
    let running = managed_call_in(
        &managed_call_in(&queued, Phase::Starting, 2),
        Phase::Running,
        3,
    );
    let starting = managed_call_in(&queued, Phase::Starting, 2);
    say(
        &host,
        "run",
        "c1",
        &advance(&queued, &[starting, running.clone()]),
    )
    .await?;
    session_does(&host, "clear", Does::Clear).await?;
    let cleared = Call::Cleared {
        before_ms: 5,
        clear_generation: 1,
    };
    say(&host, "cleared", "c1", &cleared).await?;
    assert!(!row(&host, "c1").unwrap().dismissed);
    let mut over = managed_call_in(&running, Phase::Completed, 6);
    over.result = Some(json!({"text": "x".repeat(1024 * 1024 - 64)}));
    assert!(over.validate());
    say(&host, "over", "c1", &advance(&running, &[over.clone()])).await?;
    assert!(row(&host, "c1").unwrap().record == over);
    // Its notice is still on its way, and must not be overlooked.
    let cleared = Call::Cleared {
        before_ms: 7,
        clear_generation: 1,
    };
    say(&host, "again", "c1", &cleared).await?;
    assert!(!row(&host, "c1").unwrap().dismissed);
    settle(&host).await?;
    let held = &sessions(&host).notices[&completion_id_for_call("c1")];
    assert_eq!(held.state, NoticeState::Waiting, "not dropped");
    host.shutdown().await?;
    Ok(())
}

/// A call speaks only about its own end, nobody tells it anything, and only an
/// ended one is forgotten.
#[tokio::test]
async fn a_call_speaks_for_itself() -> Result<()> {
    let untell = |id: &str, subject: &str| Command::Untell {
        notice: completion_id_for_call(id),
        subject: subject.into(),
        because: Because::Read,
    };
    let may = call_actor::may_say;
    assert!(may("call:c1", &untell("c1", "c1")));
    assert!(!may("call:c1", &untell("c2", "c2")));
    assert!(!may("call:c1", &untell("c1", "c2")));
    assert!(!may("task:c1", &untell("c1", "c1")));
    assert!(!may("call:c1", &Command::Forget));
    let ending = |kind, id: &str| Command::Tell {
        notice: completion_id_for_call("c1"),
        subject: "c1".into(),
        text: "x".into(),
        source: NoticeSource::ManagedCall,
        clear_generation: 0,
        ends: Some(Work {
            kind,
            id: id.into(),
        }),
    };
    assert!(may("call:c1", &ending(WorkKind::Call, "c1")));
    assert!(!may("call:c1", &ending(WorkKind::Call, "other")));
    assert!(!may("call:c1", &ending(WorkKind::Workflow, "c1")));

    let dir = tempdir()?;
    let host = calls_home(dir.path()).await?;
    let queued = admitted(&host, ["s", "c1", "k1", "r1"], 1).await?;
    assert!(say(&host, "early", "c1", &Call::Forget).await.is_err());
    let failed = managed_call_in(&queued, Phase::Failed, 2);
    say(&host, "over", "c1", &advance(&queued, &[failed])).await?;
    say(&host, "forget", "c1", &Call::Forget).await?;
    assert!(row(&host, "c1").is_none());
    let unknown = say(&host, "read", "c1", &Call::Read).await?;
    assert_eq!(unknown, call_actor::Reply::Unknown);
    settle(&host).await?;
    assert_eq!(sessions(&host).told.len(), 1, "its end is still told");
    host.shutdown().await?;
    Ok(())
}

async fn ending(host: &Host, store: &Store, system: bool) -> Result<(Record, Call)> {
    if system {
        store.execute_for_test("UPDATE sessions SET system=TRUE WHERE id='a'").await?;
    }
    let (record, request) = managed_call(["a","end","child","request"],"look",true,1);
    let owner = store.managed_call_parent_owner("a").await?;
    let new = Call::Admit(Box::new(Admit { record: record.clone(), request, owner_turn: None, owner, clear_generation: 0, approval: None }));
    say(host,"new","end",&new).await?;
    let failed = managed_call_in(&record, Phase::Failed, 2);
    Ok((record.clone(),advance(&record,&[failed])))
}

#[tokio::test]
async fn single_queue_system_parent_has_no_push() -> Result<()> {
    let dir = tempdir()?;
    let store = main_store(dir.path()).await?;
    let host = calls_home(dir.path()).await?;
    let (_, end) = ending(&host,&store,true).await?;
    say(&host,"finish","end",&end).await?;
    assert!(row(&host,"end").unwrap().record.state.terminal());
    assert_eq!(host.scalar("SELECT count(*) FROM core_calls_occurrences"),0);
    Ok(())
}

#[tokio::test]
async fn single_queue_hold_until_choice() -> Result<()> {
    let dir = tempdir()?;
    let store = main_store(dir.path()).await?;
    let host = calls_home(dir.path()).await?;
    let (old,end) = ending(&host,&store,false).await?;
    say(&host,"finish","end",&end).await?;
    assert_eq!(row(&host,"end").unwrap().record.revision,old.revision);
    Ok(())
}

#[tokio::test]
async fn single_queue_one_commit() -> Result<()> {
    let dir = tempdir()?;
    let store = main_store(dir.path()).await?;
    let host = calls_home(dir.path()).await?;
    let (_,end) = ending(&host,&store,false).await?;
    say(&host,"finish","end",&end).await?;
    assert_eq!(host.scalar("SELECT count(*) FROM core_calls_occurrences"),0);
    Ok(())
}

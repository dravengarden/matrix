//! The notices and watches of a session beside a made-up session, over a real ledger. The
//! made-up one keeps the contract of `matrix_session_rules::work`.
use std::collections::{BTreeMap, BTreeSet};
use std::pin::Pin;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use rand::{Rng as _, SeedableRng as _, rngs::StdRng};
use serde::Deserialize;

use super::*;
use crate::actor_ledger::Connection;
use crate::matrix_session_rules::work::{
    Answer, Command as ToSession, NoticeSource, NoticeState, Refusal, Work, WorkKind,
};
use crate::server::notice_actor::replaced::Answer as HandoffAnswer;
use crate::server::notice_actor::watches::{self, Command as Watches};
use crate::server::notice_actor::{Because, Command, Message, NoticeActor, Notices, Reply, Report};
use crate::store::NoticeDeliveryState as State;
use crate::store::notices::handoffs::Handoff;
use crate::store::notices::ledger::{self as rows, Entry, NoticeTables};
use crate::store::notices::rules::Step;
use crate::store::notices::start::{Followed, NoticeCommands, Page, Verdict};
use crate::store::notices::watches::{MOST, WatchTables};

const ACTOR: &str = "notices:s";
const SESSION: &str = "session:s";

pub(crate) mod calls;
mod follow;
mod moved;
mod new_work;
mod refused;
mod replaced;
pub(crate) mod session;
mod tasks;
mod workflows;

struct FakeSession;

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Sessions {
    refuse: Option<Refusal>,
    clear_generation: u64,
    taken: BTreeSet<String>,
    notices: BTreeMap<String, Held>,
    /// Every prompt that left, or may have left.
    sent: Vec<String>,
    /// Every notice that it queued, with its text.
    pub(crate) told: Vec<(String, String)>,
    /// The leases that it was asked for.
    held: BTreeSet<String>,
    pub(crate) ended: BTreeSet<String>,
    /// Another session took over, so it starts no turn for a notice.
    replaced: bool,
    /// What its notices said about that.
    answers: Vec<HandoffAnswer>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Held {
    state: NoticeState,
    /// It was taken back while it was being sent.
    untold: bool,
    revision: u64,
}

impl Held {
    fn new(state: NoticeState) -> Self {
        Self {
            state,
            untold: false,
            revision: 1,
        }
    }

    fn set(&mut self, state: NoticeState) {
        self.state = state;
        self.revision += 1;
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Does {
    Refuse(Option<Refusal>),
    /// Take one of the open notices a step further.
    Advance {
        how: How,
        nth: usize,
    },
    Clear,
    /// The worker that was to get this notice is lost.
    Lose(String),
    Replace {
        by: Option<String>,
        revision: u64,
    },
    Drain(u64),
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum How {
    On,
    /// Its worker is lost while it is being sent.
    Lost,
    /// It certainly did not leave.
    Back,
}

impl Sessions {
    fn decide(&mut self, command: &ToSession) -> Option<Answer> {
        Some(match command {
            ToSession::Tell {
                notice,
                clear_generation,
                ends,
                text,
                ..
            } => {
                if let Some(reason) = self.refuse {
                    return Some(Answer::Refused { reason });
                }
                if let Some(held) = self.notices.get(notice) {
                    assert_eq!(held.state, NoticeState::Withdrawn, "taken twice");
                    return Some(Answer::Withdrawn);
                }
                self.ended.extend(ends.as_ref().map(|work| work.id.clone()));
                let cleared = clear_generation.is_some_and(|told| told < self.clear_generation);
                let (state, answer) = if cleared {
                    (NoticeState::Dropped, Answer::Cleared)
                } else {
                    (NoticeState::Waiting, Answer::Queued)
                };
                self.notices.insert(notice.clone(), Held::new(state));
                self.told.push((notice.clone(), text.clone()));
                answer
            }
            ToSession::Untell { notice } => {
                if let Some(reason) = self.refuse {
                    return Some(Answer::Refused { reason });
                }
                let held = self.notices.entry(notice.clone());
                let held = held.or_insert(Held::new(NoticeState::Withdrawn));
                match held.state {
                    NoticeState::Withdrawn => Answer::Withdrawn,
                    NoticeState::Waiting => {
                        held.set(NoticeState::Withdrawn);
                        Answer::Withdrawn
                    }
                    state => {
                        if state == NoticeState::Sending {
                            held.untold = true;
                            held.revision += 1;
                        }
                        Answer::Late
                    }
                }
            }
            ToSession::End { work } => {
                self.ended.insert(work.id.clone());
                return None;
            }
            ToSession::Lease { work, .. } => {
                self.held.insert(work.id.clone());
                return None;
            }
            ToSession::Keep { .. } | ToSession::Cleanup { .. } => return None,
            other => panic!("not for a notice: {other:?}"),
        })
    }

    fn advance(&mut self, how: How, nth: usize) -> Option<Report> {
        use NoticeState::{Sending, Sent, Unconfirmed, Waiting, Withdrawn};
        let stays = self.replaced;
        let mut open: Vec<_> = self
            .notices
            .iter_mut()
            .filter(|(_, held)| matches!(held.state, Waiting | Sending | Sent { turn_over: false }))
            .filter(|(_, held)| !stays || held.state != Waiting)
            .collect();
        // Counted from the last one.
        let back = nth.checked_rem(open.len())?;
        let nth = open.len() - 1 - back;
        let (notice, held) = open.swap_remove(nth);
        let next = match (held.state, how) {
            (Waiting, _) => Sending,
            (Sending, How::Lost) => Unconfirmed,
            (Sending, How::Back) if held.untold => Withdrawn,
            (Sending, How::Back) => Waiting,
            (Sending, How::On) => Sent { turn_over: false },
            _ => Sent { turn_over: true },
        };
        if matches!(next, Unconfirmed | Sent { turn_over: false }) {
            self.sent.push(notice.clone());
        }
        held.set(next);
        Some(Report::State {
            notice: notice.clone(),
            state: next,
            revision: held.revision,
        })
    }

    fn lose(&mut self, notice: String) -> Option<Report> {
        let held = self.notices.get_mut(&notice)?;
        if !matches!(held.state, NoticeState::Waiting | NoticeState::Sending) {
            return None;
        }
        held.set(NoticeState::Unconfirmed);
        self.sent.push(notice.clone());
        Some(Report::State {
            state: held.state,
            revision: held.revision,
            notice,
        })
    }

    fn clear(&mut self) -> Vec<Report> {
        self.clear_generation += 1;
        let waiting = self.notices.iter_mut();
        waiting
            .filter(|(_, held)| held.state == NoticeState::Waiting)
            .map(|(notice, held)| {
                held.set(NoticeState::Dropped);
                Report::State {
                    notice: notice.clone(),
                    state: held.state,
                    revision: held.revision,
                }
            })
            .collect()
    }

    fn revision(&self, notice: &str) -> u64 {
        self.notices.get(notice).map_or(0, |held| held.revision)
    }
}

impl RustActor for FakeSession {
    const COMPONENT: &'static str = "fake-session";
    const PREFIX: &'static str = "session:";
    type State = Sessions;
    type Command = Does;
    type Facts = ();
    type Reply = ();

    fn facts(&self, _: &Connection, _: ActorCall<'_>, _: &ActorInput<Does>) -> Result<()> {
        Ok(())
    }

    fn apply(
        &self,
        call: ActorCall<'_>,
        state: Option<Sessions>,
        input: ActorInput<Does>,
        (): (),
    ) -> Result<Decision<Sessions, ()>> {
        let mut all = state.unwrap_or_default();
        let id = call.actor.trim_start_matches("session:").to_owned();
        let notices = format!("notices:{id}");
        let mut says = Vec::new();
        let reports = match input {
            ActorInput::Command(Does::Replace { by, revision }) => {
                all.replaced = by.is_some();
                says.push(json!(Command::Replaced { by, revision }));
                Vec::new()
            }
            ActorInput::Command(Does::Drain(revision)) => {
                says.push(json!(Command::Drain { revision }));
                Vec::new()
            }
            ActorInput::Delivered(Delivered::Message { payload, .. })
                if payload.get("handoff").is_some() =>
            {
                all.answers.push(serde_json::from_value(payload)?);
                Vec::new()
            }
            ActorInput::Command(Does::Refuse(reason)) => {
                all.refuse = reason;
                Vec::new()
            }
            ActorInput::Command(Does::Advance { how, nth }) => {
                all.advance(how, nth).into_iter().collect()
            }
            ActorInput::Command(Does::Clear) => all.clear(),
            ActorInput::Command(Does::Lose(notice)) => all.lose(notice).into_iter().collect(),
            ActorInput::Delivered(Delivered::Message { from, payload }) => {
                let known = ["notices:", "task:", "call:", "workflow:"];
                assert!(known.iter().any(|prefix| from.starts_with(prefix)));
                let Message { operation, command } = serde_json::from_value(payload)?;
                assert_eq!(operation, command.operation_id(&id));
                let answer = if all.taken.contains(&operation) {
                    None
                } else {
                    all.decide(&command)
                };
                if !matches!(answer, Some(Answer::Refused { .. })) {
                    all.taken.insert(operation);
                }
                let report = answer.map(|answer| match command {
                    ToSession::Tell { notice, .. } => Report::Told {
                        revision: all.revision(&notice),
                        notice,
                        answer,
                    },
                    ToSession::Untell { notice } => Report::Untold {
                        revision: all.revision(&notice),
                        notice,
                        answer,
                    },
                    _ => unreachable!(),
                });
                report.into_iter().collect()
            }
            ActorInput::Delivered(other) => panic!("{other:?}"),
        };
        let mut decision = Decision::change(all, ());
        for say in reports.iter().map(|report| json!(report)).chain(says) {
            decision.messages.push((notices.clone(), say));
        }
        Ok(decision)
    }
}

async fn home(path: &Path) -> Result<Host> {
    let host = open(path).await?;
    let host = host
        .with_rust_actor(NoticeActor)
        .with_rust_actor(FakeSession);
    host.ledger().install_core::<NoticeTables>()?;
    host.ledger().install_core::<WatchTables>()?;
    Ok(host)
}

async fn give(host: &Host, op: &str, command: &Command) -> Result<Reply> {
    give_to(host, ACTOR, op, command).await
}

async fn give_to(host: &Host, actor: &str, op: &str, command: &Command) -> Result<Reply> {
    let turn = Turn {
        component: Some("notices"),
        input: json!(command),
        ..request(host.ledger().epoch(), actor, op, 0)
    };
    let reply = host.turn_reply(&turn, None).await?.reply;
    Ok(reply.map_or(Ok(Reply::Done), serde_json::from_value)?)
}

async fn session_does(host: &Host, op: &str, does: Does) -> Result<()> {
    session_does_as(host, SESSION, op, does).await
}

async fn session_does_as(host: &Host, session: &str, op: &str, does: Does) -> Result<()> {
    let turn = Turn {
        component: Some("fake-session"),
        input: json!(does),
        ..request(host.ledger().epoch(), session, op, 0)
    };
    host.turn_reply(&turn, None).await?;
    Ok(())
}

type Said<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

/// The way from the Store to the actors.
pub(crate) struct Decides(pub(crate) Arc<Host>, pub(crate) AtomicUsize);

impl NoticeCommands for Decides {
    fn decide<'a>(&'a self, open: &'a rows::Open, verdict: Verdict) -> Said<'a, bool> {
        let command = Command::Decide {
            notice: open.entry.id.clone(),
            seen: open.entry.notice.clone(),
            verdict,
        };
        Box::pin(async move { Ok(self.give(&open.session, &command).await? == Reply::Done) })
    }

    fn clear<'a>(&'a self, session: &'a str, generation: u64) -> Said<'a, ()> {
        let command = Command::Clear {
            clear_generation: generation,
        };
        Box::pin(async move { self.give(session, &command).await.map(drop) })
    }

    fn follow<'a>(&'a self, session: &'a str, page: Page) -> Said<'a, Followed> {
        let command = Command::from(page);
        Box::pin(async move { self.give(session, &command).await?.followed() })
    }

    fn watch<'a>(&'a self, session: &'a str, command: Watches) -> Said<'a, ()> {
        let command = Command::Watch(command);
        Box::pin(async move {
            assert_eq!(self.give(session, &command).await?, Reply::Done);
            Ok(())
        })
    }

    fn handoff<'a>(&'a self, session: &'a str, handoff: Handoff) -> Said<'a, bool> {
        let command = Command::from(handoff);
        Box::pin(async move { Ok(self.give(session, &command).await? == Reply::Done) })
    }
}

impl Decides {
    pub(crate) async fn give(&self, session: &str, command: &Command) -> Result<Reply> {
        let turn = self.1.fetch_add(1, Ordering::Relaxed);
        let actor = format!("notices:{session}");
        give_to(&self.0, &actor, &format!("decide/{turn}"), command).await
    }
}

/// Nothing is left to deliver, and no wake is waited for. A command that is refused
/// again comes no third time: its session may refuse it for ever.
pub(crate) async fn settle(host: &Host) -> Result<()> {
    let last = host.scalar("SELECT coalesce(max(id),0) FROM deliveries");
    loop {
        due_until(host, last)?;
        if host.deliver_due().await? == 0 {
            return Ok(());
        }
    }
}

/// Failed deliveries and refused commands come again now. Wakes that wait for
/// a time stay.
fn due_now(host: &Host) -> Result<()> {
    due_until(host, i64::MAX)
}

/// Of the refused commands only those that were queued up to `last`.
fn due_until(host: &Host, last: i64) -> Result<()> {
    host.ledger().write(WriteClass::Control, move |home| {
        home.db().execute(
            "UPDATE deliveries SET due_at_ms=0 WHERE kind='message'
                OR (id<=? AND CAST(payload AS TEXT) LIKE '%\"again\"%')",
            [last],
        )?;
        Ok(())
    })
}

/// The transcript settles only IDs of notices.
pub(crate) fn id(n: usize) -> String {
    format!("call-notice:{n}")
}

pub(crate) fn tell(n: usize, clear_generation: u64) -> Command {
    Command::Tell {
        notice: id(n),
        subject: format!("c{n}"),
        text: "done".into(),
        source: NoticeSource::ManagedCall,
        clear_generation,
        ends: Some(Work {
            kind: WorkKind::Call,
            id: format!("c{n}"),
        }),
    }
}

fn untell(n: usize) -> Command {
    Command::Untell {
        notice: id(n),
        subject: format!("c{n}"),
        because: Because::Read,
    }
}

fn entry(host: &Host, n: usize) -> Option<Entry> {
    let id = id(n);
    host.ledger().read(|db| rows::one(db, "s", &id)).unwrap()
}

fn sessions(host: &Host) -> Sessions {
    session(host, SESSION)
}

pub(crate) fn session(host: &Host, actor: &str) -> Sessions {
    let state = host.actor_state(actor, AUTH.owner_scope).unwrap();
    state
        .map(|state| serde_json::from_value(state).unwrap())
        .unwrap_or_default()
}

/// The entry says what the session says.
fn agree(entry: &Entry, state: NoticeState, case: &str) {
    let (now, reason) = (entry.notice.state, entry.notice.reason.as_deref());
    let read = entry.withdraw.is_some();
    match state {
        NoticeState::Waiting | NoticeState::Sending | NoticeState::Sent { .. } => {
            assert_eq!(now, State::Enqueued, "{case}");
            let over = state == NoticeState::Sent { turn_over: true };
            assert_eq!(entry.turn_over, over, "{case}");
        }
        // Nobody needs to look at it once the result was read.
        NoticeState::Unconfirmed if !read => {
            assert_eq!(
                (now, reason),
                (State::Unknown, Some("dispatch_unconfirmed")),
                "{case}"
            );
        }
        NoticeState::Dropped => assert_eq!(
            (now, reason),
            (State::Consumed, Some("session_cleared")),
            "{case}"
        ),
        NoticeState::Withdrawn | NoticeState::Unconfirmed => {
            assert_eq!(
                (now, reason),
                (State::Consumed, Some("result_read")),
                "{case}"
            );
        }
        NoticeState::Unknown => panic!("{case}"),
    }
}

/// Commands in any order and repeated, mail that overtakes other mail, a session that refuses, clears and loses
/// its worker, and a Home that stops between any two commits: each notice is
/// sent once at most, and in the end the row says what the session says.
#[tokio::test]
async fn no_order_sends_a_notice_twice() -> Result<()> {
    let mut reached = BTreeSet::new();
    for seed in 0..40 {
        let mut rng = StdRng::seed_from_u64(seed);
        let dir = tempdir()?;
        let mut host = home(dir.path()).await?;
        let mut told = BTreeSet::new();
        for step in 0..60 {
            let n = rng.gen_range(0..4);
            // The same operation again, or the same command under a new one.
            let op = if rng.gen_bool(0.5) { 0 } else { step };
            match rng.gen_range(0..12) {
                0..=2 => {
                    give(&host, &format!("tell/{n}/{op}"), &tell(n, 0)).await?;
                    told.insert(n);
                }
                3 => {
                    give(&host, &format!("untell/{n}/{op}"), &untell(n)).await?;
                }
                4..=5 => {
                    let how = [How::On, How::On, How::Lost, How::Back][rng.gen_range(0..4)];
                    session_does(&host, &format!("s/{step}"), Does::Advance { how, nth: n })
                        .await?;
                }
                6 => {
                    let refused = [None, Some(Refusal::Reserved), Some(Refusal::Closing)];
                    let refused = refused[rng.gen_range(0..3)];
                    session_does(&host, &format!("s/{step}"), Does::Refuse(refused)).await?;
                }
                7 if rng.gen_bool(0.2) => {
                    session_does(&host, &format!("s/{step}"), Does::Clear).await?;
                }
                8 => {
                    host.shutdown().await?;
                    drop(host);
                    host = home(dir.path()).await?;
                }
                // A delivery that failed is overtaken by later ones.
                9 => host.ledger().write(WriteClass::Control, |home| {
                    let mix = "UPDATE deliveries SET due_at_ms=(id*7)%5 WHERE kind='message'";
                    home.db().execute(mix, [])?;
                    Ok(())
                })?,
                _ => {
                    host.deliver_due().await?;
                }
            }
        }
        session_does(&host, "end", Does::Refuse(None)).await?;
        settle(&host).await?;
        // One more notice stops at each point of its way in turn.
        give(&host, "tell/last", &tell(4, 0)).await?;
        told.insert(4);
        settle(&host).await?;
        for n in 0..seed % 4 {
            let on = Does::Advance {
                how: How::On,
                nth: 0,
            };
            session_does(&host, &format!("last/{n}"), on).await?;
            settle(&host).await?;
        }
        assert!(host.parked_deliveries(10)?.is_empty(), "seed {seed}");
        let all = sessions(&host);
        let once: BTreeSet<_> = all.sent.iter().collect();
        assert_eq!(once.len(), all.sent.len(), "seed {seed}: {:?}", all.sent);
        for n in 0..5 {
            let case = format!("seed {seed} n{n}");
            let Some(entry) = entry(&host, n) else {
                assert!(!all.notices.contains_key(&id(n)), "{case}");
                continue;
            };
            let state = all.notices.get(&id(n)).map(|held| held.state);
            // Taken back before anybody told it: the session never hears of it.
            agree(&entry, state.unwrap_or(NoticeState::Withdrawn), &case);
            let ended = all.ended.contains(&format!("c{n}"));
            assert_eq!(ended, told.contains(&n), "{case}: its lease");
            reached.insert(format!("{state:?}"));
        }
        host.shutdown().await?;
    }
    assert_eq!(reached.len(), 8, "{reached:?}");
    Ok(())
}

/// A row of the transcript is not skipped, may come again, and only a complete
/// read ends a notice whose echo is missing.
#[tokio::test]
async fn the_transcript_is_read_without_a_gap() -> Result<()> {
    let dir = tempdir()?;
    let host = home(dir.path()).await?;
    let follow = |from, next, steps: Vec<Step>, over: &[&str]| Command::Follow {
        from,
        next,
        steps,
        known: Vec::new(),
        over: over.iter().map(ToString::to_string).collect(),
    };
    for n in 0..2 {
        give(&host, &format!("t{n}"), &tell(n, 0)).await?;
    }
    settle(&host).await?;
    for n in 0..6 {
        session_does(
            &host,
            &format!("s{n}"),
            Does::Advance {
                how: How::On,
                nth: 0,
            },
        )
        .await?;
    }
    settle(&host).await?;
    let echo = Step::Prompt {
        seq: 3,
        cmid: Some(id(0)),
        proven: true,
    };
    let end = Step::TurnEnd {
        seq: 4,
        completed: true,
    };
    let gap = give(&host, "f0", &follow(3, 5, vec![], &[])).await?;
    assert_eq!(gap, Reply::Behind { next: 0 });
    give(&host, "f1", &follow(0, 4, vec![echo.clone()], &[])).await?;
    // Read again from an earlier row: its echo stays the first one.
    give(&host, "f2", &follow(0, 5, vec![echo, end], &[])).await?;
    let first = entry(&host, 0).unwrap().notice;
    assert_eq!((first.state, first.echo_seq), (State::Consumed, Some(3)));
    host.shutdown().await?;
    drop(host);
    let host = home(dir.path()).await?;
    let state: Notices =
        serde_json::from_value(host.actor_state(ACTOR, AUTH.owner_scope)?.unwrap())?;
    assert_eq!(state.next, 5);
    // An old read cannot end it.
    give(&host, "f3", &follow(0, 4, vec![], &[&id(1)])).await?;
    assert_eq!(entry(&host, 1).unwrap().notice.state, State::Enqueued);
    give(&host, "f4", &follow(5, 5, vec![], &[&id(1)])).await?;
    let last = entry(&host, 1).unwrap().notice;
    assert_eq!(last.state, State::Unknown);
    assert_eq!(last.reason.as_deref(), Some(crate::store::ECHO_UNREADABLE));
    give(&host, "gone", &Command::Forget).await?;
    assert_eq!(host.scalar("SELECT count(*) FROM core_notices_rows"), 0);
    host.shutdown().await?;
    Ok(())
}

/// The watches of the session `planner`, for a comparison with those of today.
pub(crate) struct Planner {
    host: Host,
    _dir: tempfile::TempDir,
    turns: usize,
    seen: usize,
}

impl Planner {
    pub(crate) async fn new() -> Self {
        let dir = tempdir().unwrap();
        Self {
            host: home(dir.path()).await.unwrap(),
            _dir: dir,
            turns: 0,
            seen: 0,
        }
    }

    /// The notices that the command leads to, with their texts.
    pub(crate) async fn give(&mut self, command: Watches) -> Vec<(String, String)> {
        self.turns += 1;
        let op = format!("w{}", self.turns);
        let command = Command::Watch(command);
        let reply = give_to(&self.host, "notices:planner", &op, &command).await;
        assert_eq!(reply.unwrap(), Reply::Done);
        settle(&self.host).await.unwrap();
        let told = session(&self.host, "session:planner").told;
        let new = told[self.seen..].to_vec();
        self.seen = told.len();
        new
    }
}

fn begin(target: &str, prompt: &str) -> Watches {
    Watches::Begin {
        target: target.into(),
        prompt: prompt.into(),
        work: watches::work("s", target, prompt).id,
        owner: Some("owner".into()),
        kind: "submit".into(),
        sender_born_ms: Some(1),
        target_born_ms: Some(2),
        clear_generation: 0,
    }
}

fn count(host: &Host) -> i64 {
    host.scalar("SELECT count(*) FROM core_watches_rows")
}

/// Everything that was stored so far is this much older, and every wake that
/// is due by then comes.
async fn age(host: &Host, by_ms: i64) -> Result<()> {
    host.ledger().write(WriteClass::Control, move |home| {
        home.db().execute(
            "UPDATE core_watches_rows SET started_at_ms=started_at_ms-?1,
                 settled_at_ms=settled_at_ms-?1",
            [by_ms],
        )?;
        home.db()
            .execute("UPDATE deliveries SET due_at_ms=due_at_ms-?1", [by_ms])?;
        Ok(())
    })?;
    settle(host).await
}

const MINUTE: i64 = 60_000;

/// What must have become of a watch.
#[derive(Clone, Debug, PartialEq)]
enum Fate {
    Open,
    Settled(String),
    Dropped,
}

struct Asked {
    target: String,
    prompt: String,
    /// The session that has it now.
    sender: &'static str,
    fate: Fate,
}

/// Any order of commands, repeats and stops, with several sessions: each result
/// is told once, to the session that has the watch, and every lease ends.
#[tokio::test]
async fn a_result_is_told_once() -> Result<()> {
    let mut fates = BTreeSet::new();
    for seed in 0..40 {
        let mut rng = StdRng::seed_from_u64(seed);
        let dir = tempdir()?;
        let mut host = home(dir.path()).await?;
        let mut asked: Vec<Asked> = Vec::new();
        for step in 0..50 {
            let pick = (!asked.is_empty()).then(|| rng.gen_range(0..asked.len()));
            let (to, command) = match (rng.gen_range(0..14), pick) {
                (0..=3, _) | (_, None) => {
                    let (target, prompt) = (format!("t{}", step % 3), format!("p{step}"));
                    let command = begin(&target, &prompt);
                    asked.push(Asked {
                        target,
                        prompt,
                        sender: "a",
                        fate: Fate::Open,
                    });
                    ("a", command)
                }
                (kind @ 4..=11, Some(at)) => {
                    let one = &mut asked[at];
                    let (target, prompt) = (one.target.clone(), one.prompt.clone());
                    let sender = one.sender;
                    let open = one.fate == Fate::Open;
                    let command = match kind {
                        4..=6 => {
                            let text = format!("<{step}>");
                            if open {
                                one.fate = Fate::Settled(text.clone());
                            }
                            Watches::Settle {
                                target,
                                prompt,
                                text,
                                may_wait: rng.gen_bool(0.7),
                            }
                        }
                        7 => {
                            if open {
                                one.fate = Fate::Dropped;
                            }
                            Watches::Drop { target, prompt }
                        }
                        8 => Watches::Offer { target, prompt },
                        9 => Watches::Remind {
                            target,
                            prompt,
                            text: rng.gen_bool(0.7).then(|| "idle".into()),
                        },
                        10 => Watches::Active { target, prompt },
                        _ => {
                            if open {
                                one.sender = if sender == "a" { "b" } else { "a" };
                            }
                            let to = if sender == "a" { "b" } else { "a" };
                            Watches::Move {
                                target,
                                prompt,
                                to: to.into(),
                                born_ms: 7,
                            }
                        }
                    };
                    (sender, command)
                }
                (12, _) => ("a", Watches::Flush),
                _ => {
                    host.shutdown().await?;
                    drop(host);
                    host = home(dir.path()).await?;
                    continue;
                }
            };
            let moves = matches!(command, Watches::Move { .. });
            let command = Command::Watch(command);
            for repeat in 0..=usize::from(!moves && rng.gen_bool(0.3)) {
                let op = format!("{step}/{repeat}");
                give_to(&host, &format!("notices:{to}"), &op, &command).await?;
            }
            // The next command goes to the session that has the watch then.
            if moves || rng.gen_bool(0.5) {
                settle(&host).await?;
            }
        }
        for (n, one) in asked.iter_mut().enumerate() {
            if one.fate == Fate::Open {
                one.fate = Fate::Dropped;
                let drop = Command::Watch(Watches::Drop {
                    target: one.target.clone(),
                    prompt: one.prompt.clone(),
                });
                let actor = format!("notices:{}", one.sender);
                give_to(&host, &actor, &format!("end/{n}"), &drop).await?;
            }
        }
        settle(&host).await?;
        // The last open one took all others along.
        assert_eq!(count(&host), 0, "seed {seed}");
        assert!(host.parked_deliveries(10)?.is_empty(), "seed {seed}");
        let (a, b) = (session(&host, "session:a"), session(&host, "session:b"));
        for one in &asked {
            let texts = |all: &Sessions, part: &str| -> usize {
                all.told
                    .iter()
                    .map(|(_, text)| text.matches(part).count())
                    .sum()
            };
            let (own, other) = if one.sender == "a" {
                (&a, &b)
            } else {
                (&b, &a)
            };
            if let Fate::Settled(text) = &one.fate {
                let told = (texts(own, text), texts(other, text));
                assert_eq!(told, (1, 0), "seed {seed}: {text} of {}", one.prompt);
            }
            let work = watches::work("s", &one.target, &one.prompt).id;
            let target = session(&host, &format!("session:{}", one.target));
            assert!(target.ended.contains(&work), "seed {seed}: {}", one.prompt);
            assert!(own.ended.contains(&work), "seed {seed}: {}", one.prompt);
            fates.insert(matches!(one.fate, Fate::Dropped));
        }
        let ids = a.told.iter().chain(&b.told).map(|(notice, _)| notice);
        let once: BTreeSet<_> = ids.clone().collect();
        assert_eq!(once.len(), ids.count(), "seed {seed}");
        host.shutdown().await?;
    }
    assert_eq!(fates.len(), 2);
    Ok(())
}

/// The first result waits 15 minutes for the others, and a watch ends without
/// a word after a day.
#[tokio::test]
async fn time_ends_what_waits() -> Result<()> {
    let dir = tempdir()?;
    let host = home(dir.path()).await?;
    let settled = |n: usize| Watches::Settle {
        target: "t".into(),
        prompt: format!("p{n}"),
        text: format!("[Matrix] <{n}>"),
        may_wait: true,
    };
    for n in 0..4 {
        let begin = Command::Watch(begin("t", &format!("p{n}")));
        give(&host, &format!("b{n}"), &begin).await?;
    }
    for n in 0..2 {
        give(&host, &format!("s{n}"), &Command::Watch(settled(n))).await?;
        age(&host, 8 * MINUTE).await?;
        assert_eq!(sessions(&host).told.len(), n);
    }
    let told = sessions(&host).told;
    assert!(told[0].0.starts_with("session-notice:wave:"));
    assert!(told[0].1.contains("<0>") && told[0].1.contains("<1>"));
    assert_eq!(count(&host), 2);

    // A later one has 15 minutes of its own, also over a restart.
    give(&host, "s2", &Command::Watch(settled(2))).await?;
    host.shutdown().await?;
    drop(host);
    let host = home(dir.path()).await?;
    age(&host, 14 * MINUTE).await?;
    assert_eq!(sessions(&host).told.len(), 1);
    age(&host, 2 * MINUTE).await?;
    let told = sessions(&host).told;
    assert_eq!(
        told[1],
        ("session-notice:t:p2".into(), "[Matrix] <2>".into())
    );

    age(&host, 23 * 60 * MINUTE).await?;
    assert_eq!(count(&host), 1);
    age(&host, 60 * MINUTE).await?;
    assert_eq!(count(&host), 0);
    assert_eq!(sessions(&host).told.len(), 2, "without a word");
    host.shutdown().await?;
    Ok(())
}

/// One reminder of an idle target, taken back when it goes on, and given again
/// only to a session that took over.
#[tokio::test]
async fn an_idle_target_is_told_once() -> Result<()> {
    let dir = tempdir()?;
    let host = home(dir.path()).await?;
    let key = || ("t".to_owned(), "p".to_owned());
    let remind = |text: &str| {
        let (target, prompt) = key();
        Command::Watch(Watches::Remind {
            target,
            prompt,
            text: Some(text.into()),
        })
    };
    let (target, prompt) = key();
    let active = Command::Watch(Watches::Active { target, prompt });
    give(&host, "b", &Command::Watch(begin("t", "p"))).await?;
    for n in 0..2 {
        give(&host, &format!("r{n}"), &remind("idle")).await?;
    }
    settle(&host).await?;
    assert_eq!(sessions(&host).told.len(), 1);
    let (target, prompt) = key();
    let moved = Watches::Move {
        target,
        prompt,
        to: "b".into(),
        born_ms: 7,
    };
    give(&host, "m", &Command::Watch(moved)).await?;
    settle(&host).await?;
    let first = sessions(&host).notices;
    assert_eq!(first["session-notice:t:p:r1"].state, NoticeState::Withdrawn);
    let b = "notices:b";
    for n in 0..2 {
        give_to(&host, b, &format!("again{n}"), &remind("still idle")).await?;
    }
    settle(&host).await?;
    let new = session(&host, "session:b");
    assert_eq!(
        new.told,
        [("session-notice:t:p:r2".into(), "still idle".into())]
    );
    assert_eq!(new.held.len(), 1);
    // It is still idle for this session, which was told.
    give_to(&host, b, "active", &active).await?;
    give_to(&host, b, "r3", &remind("idle")).await?;
    settle(&host).await?;
    let new = session(&host, "session:b");
    assert_eq!(new.told.len(), 1);
    assert_eq!(
        new.notices["session-notice:t:p:r2"].state,
        NoticeState::Withdrawn
    );
    host.shutdown().await?;
    Ok(())
}

/// A session that is gone cannot take a watch over: it comes back.
#[tokio::test]
async fn a_watch_is_not_lost_on_its_way() -> Result<()> {
    let dir = tempdir()?;
    let host = home(dir.path()).await?;
    host.replay_journal(RecoveryEvidence {
        deleted: &["notices:gone"],
        revoked: &[],
    })?;
    give(&host, "b", &Command::Watch(begin("t", "p"))).await?;
    let moved = Watches::Move {
        target: "t".into(),
        prompt: "p".into(),
        to: "gone".into(),
        born_ms: 7,
    };
    give(&host, "m", &Command::Watch(moved)).await?;
    assert_eq!(count(&host), 0);
    settle(&host).await?;
    assert_eq!(count(&host), 1);
    let work = watches::work("s", "t", "p").id;
    assert!(!sessions(&host).ended.contains(&work), "it has its lease");
    give(&host, "gone", &Command::Forget).await?;
    settle(&host).await?;
    assert_eq!(count(&host), 0);
    assert!(session(&host, "session:t").ended.contains(&work));
    host.shutdown().await?;
    Ok(())
}

/// A session is purged as soon as its notices say that nothing is on its way. The
/// ledger then drops every message that it sent and nobody took yet.
#[tokio::test]
async fn a_purge_after_a_move_loses_no_watch() -> Result<()> {
    for by_session in [false, true] {
        let dir = tempdir()?;
        let host = home(dir.path()).await?;
        for n in 0..2 {
            let begin = Command::Watch(begin("t", &format!("p{n}")));
            give(&host, &format!("b{n}"), &begin).await?;
            let moved = Command::Watch(Watches::Move {
                target: "t".into(),
                prompt: format!("p{n}"),
                to: "b".into(),
                born_ms: 7,
            });
            give(&host, &format!("m{n}"), &moved).await?;
        }
        if by_session {
            session_does(&host, "drain", Does::Drain(1)).await?;
        }
        let mut waited = 0;
        loop {
            let may_go = if by_session {
                let drained = HandoffAnswer::Drained { revision: 1 };
                sessions(&host).answers.contains(&drained)
            } else {
                let drain = Command::Drain { revision: 1 };
                give(&host, &format!("d{waited}"), &drain).await? == Reply::Done
            };
            if may_go {
                break;
            }
            if count(&host) == 0 {
                assert!(sessions(&host).ended.is_empty(), "it holds its leases");
            }
            waited += 1;
            assert!(waited < 100, "it never ends");
            due_now(&host)?;
            host.deliver_due().await?;
        }
        host.replay_journal(RecoveryEvidence {
            deleted: &[ACTOR, SESSION],
            revoked: &[],
        })?;
        settle(&host).await?;
        assert_eq!(
            host.scalar("SELECT count(*) FROM core_watches_rows WHERE sender='b'"),
            2,
            "by the session: {by_session}"
        );
        assert_eq!(session(&host, "session:b").held.len(), 2);
        assert!(session(&host, "session:t").ended.is_empty());
        host.shutdown().await?;
    }
    Ok(())
}

#[tokio::test]
async fn there_is_a_limit_for_all_sessions() -> Result<()> {
    let dir = tempdir()?;
    let host = home(dir.path()).await?;
    let begin = |n: usize| Command::Watch(begin("t", &format!("p{n}")));
    for n in 0..MOST {
        let actor = format!("notices:s{}", n % 3);
        let reply = give_to(&host, &actor, &format!("b{n}"), &begin(n)).await?;
        assert_eq!(reply, Reply::Done);
    }
    let full = give_to(&host, "notices:s0", "more", &begin(MOST)).await?;
    assert_eq!(full, Reply::Full);
    // One that is there already is no new one.
    let again = give_to(&host, "notices:s0", "again", &begin(0)).await?;
    assert_eq!(again, Reply::Done);
    assert_eq!(count(&host), i64::try_from(MOST)?);
    host.shutdown().await?;
    Ok(())
}

/// A watch on its way is in no table. A new one can take its place in a full
/// Home, and the first still arrives or comes back. Above the limit everything
/// goes on, except new watches.
#[tokio::test]
async fn a_full_home_takes_watches_that_move() -> Result<()> {
    const MOVES: usize = 6;
    for to in ["taker", "gone"] {
        let dir = tempdir()?;
        let host = home(dir.path()).await?;
        host.replay_journal(RecoveryEvidence {
            deleted: &["notices:gone"],
            revoked: &[],
        })?;
        let begin = |n: usize| Command::Watch(begin("t", &format!("p{n}")));
        for n in 0..MOST {
            let reply = give(&host, &format!("b{n}"), &begin(n)).await?;
            assert_eq!(reply, Reply::Done);
        }
        for n in 0..MOVES {
            let moved = Command::Watch(Watches::Move {
                target: "t".into(),
                prompt: format!("p{n}"),
                to: to.into(),
                born_ms: 7,
            });
            give(&host, &format!("m{n}"), &moved).await?;
            let other = begin(MOST + n);
            let reply = give_to(&host, "notices:other", &format!("o{n}"), &other).await?;
            assert_eq!(reply, Reply::Done, "there is room again");
        }
        assert_eq!(count(&host), i64::try_from(MOST)?);
        settle(&host).await?;
        assert!(host.parked_deliveries(10)?.is_empty(), "{to}");
        let above = i64::try_from(MOST + MOVES)?;
        assert_eq!(count(&host), above, "{to}: all arrived");
        let holder = if to == "gone" { "s" } else { to };
        let of_holder = |sender: &str| {
            host.scalar(&format!(
                "SELECT count(*) FROM core_watches_rows
                 WHERE sender='{sender}' AND prompt IN ('p0','p1','p2','p3','p4','p5')"
            ))
        };
        assert_eq!(of_holder(holder), i64::try_from(MOVES)?);

        let actor = format!("notices:{holder}");
        let key = |n: usize| ("t".to_owned(), format!("p{n}"));
        let ((offer, p0), (settled, p1), (dropped, p2)) = (key(0), key(1), key(2));
        for (n, command) in [
            Watches::Offer {
                target: offer,
                prompt: p0,
            },
            Watches::Settle {
                target: settled,
                prompt: p1,
                text: "<done>".into(),
                may_wait: true,
            },
            Watches::Drop {
                target: dropped,
                prompt: p2,
            },
        ]
        .into_iter()
        .enumerate()
        {
            assert!(count(&host) > i64::try_from(MOST)?);
            let command = Command::Watch(command);
            give_to(&host, &actor, &format!("c{n}"), &command).await?;
        }
        assert_eq!(count(&host), above - 1);
        let full = give_to(&host, &actor, "more", &begin(2 * MOST)).await?;
        assert_eq!(full, Reply::Full);
        host.shutdown().await?;
    }
    Ok(())
}

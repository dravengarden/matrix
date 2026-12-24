//! Moved sessions in the store queue.
//!
//! The ledger keeps the rows of a moved session, so its writes take a lane of
//! their own beside the queue: rows, worker marks and all other writes of the
//! session, in the order in which they arrived. A write waits here until the
//! rows before it are durable and applied to the main Store, and then goes to
//! the queue.
//!
//! The queue never waits for the lane. A ledger that is slow, full or failing
//! holds back moved sessions only. Writes that concern no single session pass
//! at once: whoever trashes, deletes or copies a moved session asks for a
//! barrier of that session first.
//!
//! A session is held when its rows do not fit the ledger, when a worker mark
//! is missing, or when too much waits. What is not durable is dropped then and
//! not acknowledged, and nothing resumes the session by itself.
//!
//! A Clear commits in the main Store, which notes it. Then the ledger clears, and
//! whoever waits for the Clear hears of it only after that. What the session said
//! in between belongs to the cleared conversation: the Hub forgets it, and it gets
//! no row here.

mod hand_over;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use tokio::sync::mpsc::UnboundedSender;
use tokio::task::{Id, JoinError, JoinSet};
use tokio::time::Instant;

use super::super::super::moved_rows::{self, Seen};
use super::super::super::now_ms;
use super::super::clear_settlement::CLEAR_OUTCOME_UNKNOWN;
use super::super::in_flight_writes::{fail_write_ack, store_write_ack_id};
use super::super::lifecycle_incidents::incidents_of;
use super::passive;
use crate::actor_ledger::Ledger;
use crate::artifacts::EventPins;
use crate::core::{MovedMark, StoreAckSink, StoreWrite};
use crate::model::Envelope;
use crate::store::Store;
use crate::store::native_conversation_purges::envelope_subagent_child_uuid;
use crate::transcript::images;
use crate::transcript::record::{Commit, StoredSession};
use crate::transcript::sqlite;
use crate::transcript::writer::{Change, Decided, TranscriptWriter, WriterPolicy};

const NOT_STORED: &str = "the transcript ledger did not take earlier rows of this session";
const HELD: &str = "the transcript of this session is held";
/// Steps that one job prepares.
const STEPS: usize = 64;
/// Sessions kept open while nothing happens in them.
const OPEN_IDLE: usize = 64;

pub type Answer<T> = Pin<Box<dyn Future<Output = anyhow::Result<T>> + Send>>;

/// Where the rows go.
pub trait Record: Send + Sync {
    fn load(&self, session_id: String) -> Answer<Option<StoredSession>>;
    /// How many incidents of its rows were given up.
    fn commit(&self, commit: Arc<Commit>) -> Answer<usize>;
}

impl Record for Ledger {
    fn load(&self, session_id: String) -> Answer<Option<StoredSession>> {
        let ledger = self.clone();
        Box::pin(async move {
            let load = move || ledger.read(|db| sqlite::load(db, ledger.cas(), &session_id));
            tokio::task::spawn_blocking(load).await?
        })
    }

    fn commit(&self, commit: Arc<Commit>) -> Answer<usize> {
        let ledger = self.clone();
        Box::pin(async move { sqlite::store(&ledger, commit).await })
    }
}

/// What the rest of the Controller has to know.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Report {
    /// The rows of the worker's events up to here are durable.
    Stored {
        session_id: String,
        worker_epoch: String,
        runtime_seq: u64,
    },
    /// Rows were dropped. The session has to be read from the ledger again.
    Held { session_id: String, reason: String },
    /// A Clear from before the start is finished.
    Cleared { session_id: String },
}

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// What one session, and all together, may keep in memory. The Hub pauses
    /// a session well before that, so more is a fault.
    pub session_bytes: usize,
    pub session_items: usize,
    pub all_bytes: usize,
    /// How long a write waits for the rows before it, and rows for their mark.
    pub wait: Duration,
    /// First and longest delay before something that failed is repeated.
    pub retry: (Duration, Duration),
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            session_bytes: 16 * 1024 * 1024,
            session_items: 8_192,
            all_bytes: 64 * 1024 * 1024,
            wait: Duration::from_secs(10),
            retry: (Duration::from_millis(100), Duration::from_secs(5)),
        }
    }
}

pub struct LaneConfig {
    pub record: Arc<dyn Record>,
    pub reports: UnboundedSender<Report>,
    pub limits: Limits,
}

struct Rows {
    step: Decided,
    /// The end mark of the worker event has not come.
    open: bool,
}

enum Item {
    Rows(Rows),
    Write(Box<StoreWrite>),
    /// A barrier over all sessions passes this one here.
    Fence(u64),
    /// The main Store may have committed a Clear, and says so.
    Cleared(Waiter),
    /// The ledger has cleared what is before this. The note of it can go.
    Forget(u64, Waiter),
    /// The Hub has ended the Clear, and has cleared its copy too or not.
    Ended {
        applied: bool,
    },
}

/// Who waits for a Clear. Nobody after a restart, and then the Hub has not seen
/// the cleared rows either.
type Waiter = Option<u64>;

struct Waiting {
    item: Item,
    bytes: usize,
    since: Instant,
}

/// Something that failed, and when to try again.
#[derive(Default)]
struct Retry {
    failures: u32,
    at: Option<Instant>,
}

impl Retry {
    fn ready(&self) -> bool {
        self.at.is_none_or(|at| at <= Instant::now())
    }

    fn failed(&mut self, (first, longest): (Duration, Duration)) {
        let delay = first.saturating_mul(1 << self.failures.min(16));
        self.failures = self.failures.saturating_add(1);
        self.at = Some(Instant::now() + delay.min(longest));
    }
}

#[derive(Default)]
struct Session {
    waiting: VecDeque<Waiting>,
    bytes: usize,
    /// How many of the first steps a job prepares.
    accepting: usize,
    accept: Retry,
    /// Durable rows whose effects are not in the main Store.
    unapplied: bool,
    applying: bool,
    apply: Retry,
    quotas: BTreeMap<(String, u64), Vec<u8>>,
    /// The note of a Clear is being read or removed.
    noting: bool,
    note: Retry,
    /// Since when the Hub has to say that it ended the Clear.
    ending: Option<Instant>,
}

enum Done {
    /// Where the noted Clear begins the new conversation, if there is one.
    Noted(anyhow::Result<Option<u64>>),
    Forgotten(anyhow::Result<()>),
    Accepted(anyhow::Result<Box<Accepted>>),
    Committed(anyhow::Result<()>),
    Applied(anyhow::Result<()>),
}

/// Steps with their images, and what the ledger has when it was asked.
struct Accepted {
    stored: Option<Option<StoredSession>>,
    steps: Vec<(Decided, Vec<EventPins>)>,
}

/// What a job works for.
enum Job {
    Accept(String),
    Commit,
    Apply(String),
    Note(String),
}

impl Job {
    /// The session it works for. A commit can be for several.
    fn session(&self) -> Option<&str> {
        match self {
            Self::Accept(id) | Self::Apply(id) | Self::Note(id) => Some(id),
            Self::Commit => None,
        }
    }
}

pub(super) struct MovedLane {
    store: Store,
    record: Arc<dyn Record>,
    reports: UnboundedSender<Report>,
    limits: Limits,
    acks: Option<StoreAckSink>,
    moved: HashSet<String>,
    /// Held, and why while a job or commit of the session still has to end.
    held: HashMap<String, Option<String>>,
    /// Held ones that the owner deletes all the same.
    abandoned: HashSet<String>,
    /// The sessions with anything to do.
    sessions: HashMap<String, Session>,
    writer: TranscriptWriter,
    open: HashSet<String>,
    committing: bool,
    passive: passive::Pending,
    /// Barriers over all sessions, with how many sessions they still wait for.
    fences: HashMap<u64, (StoreWrite, usize)>,
    next_fence: u64,
    /// The sessions whose transcript is being handed over, with the writes that
    /// came meanwhile.
    aside: HashMap<String, Vec<StoreWrite>>,
    jobs: JoinSet<Done>,
    running: HashMap<Id, Job>,
}

impl MovedLane {
    pub fn new(
        store: Store,
        moved: impl IntoIterator<Item = String>,
        config: LaneConfig,
        acks: Option<StoreAckSink>,
    ) -> Self {
        Self {
            store,
            record: config.record,
            reports: config.reports,
            limits: config.limits,
            acks,
            moved: moved.into_iter().collect(),
            held: HashMap::new(),
            abandoned: HashSet::new(),
            sessions: HashMap::new(),
            writer: TranscriptWriter::new(WriterPolicy::default()),
            open: HashSet::new(),
            committing: false,
            passive: passive::Pending::default(),
            fences: HashMap::new(),
            next_fence: 0,
            aside: HashMap::new(),
            jobs: JoinSet::new(),
            running: HashMap::new(),
        }
    }

    /// With the sessions that have moved. A Clear that the main Store has noted
    /// is finished before anything else of its session.
    pub async fn start(
        store: &Store,
        config: LaneConfig,
        acks: Option<StoreAckSink>,
    ) -> anyhow::Result<Self> {
        let moved = store.moved_sessions().await?;
        let clears = store.pending_clears().await?;
        let mut lane = Self::new(store.clone(), moved, config, acks);
        for id in clears {
            if lane.keeps(&id) {
                lane.push(&id, Item::Cleared(None), 0);
            }
        }
        Ok(lane)
    }

    /// The sessions whose usage the lane keeps, not the queue.
    pub fn usage_in(&self, writes: &[StoreWrite]) -> HashSet<String> {
        let metered = writes.iter().filter_map(|write| match write {
            StoreWrite::UpdateSessionUsage { session_id, .. } => Some(session_id),
            _ => None,
        });
        metered.filter(|id| self.keeps(id)).cloned().collect()
    }

    /// The sessions whose Clear the lane acknowledges, not the queue.
    pub fn clears_in(&self, writes: &[StoreWrite]) -> HashSet<String> {
        let clears = writes.iter().filter_map(|write| match write {
            StoreWrite::ClearEvents { session_id, .. } => Some(session_id),
            _ => None,
        });
        clears.filter(|id| self.keeps(id)).cloned().collect()
    }

    pub fn keeps(&self, session_id: &str) -> bool {
        self.moved.contains(session_id)
    }

    /// Whether anything waits, runs or is not durable.
    pub fn is_active(&self) -> bool {
        !self.sessions.is_empty() || !self.jobs.is_empty()
    }

    /// Take one write in arrival order. It comes back when it belongs to the
    /// queue now.
    pub fn take(&mut self, write: StoreWrite) -> Option<StoreWrite> {
        if let StoreWrite::Barrier {
            session_id: None,
            beside_ledger: false,
            ack_id: Some(_),
        } = write
        {
            return self.fence(write);
        }
        // A deletion orders all sessions of the queue, and it follows the rows
        // of its own.
        let lane = match &write {
            StoreWrite::DeleteSession(id) => Some(id.as_str()),
            write => write.persistence_ordering_lane(),
        };
        let Some(id) = lane
            .filter(|id| self.moved.contains(*id))
            .map(str::to_owned)
        else {
            return Some(write);
        };
        if let StoreWrite::Moved {
            mark: MovedMark::Abandon,
            ..
        } = write
        {
            self.abandon(&id);
            return None;
        }
        if self.held.contains_key(&id) {
            return self.take_held(&id, write);
        }
        let bytes = crate::core::estimated_store_write_bytes(&write);
        match write {
            StoreWrite::AppendEvent(envelope) => self.append(&id, envelope, bytes),
            StoreWrite::Moved { mark, .. } if !matches!(mark, MovedMark::SetAside(_)) => {
                self.mark(&id, mark);
            }
            StoreWrite::FreezeLineagePrefix { before_seq, .. } => {
                self.change(&id, Change::Freeze { before_seq });
                self.push(&id, Item::Write(Box::new(write)), bytes);
            }
            StoreWrite::ClearEvents { ack_id, .. } => {
                self.push(&id, Item::Write(Box::new(write)), bytes);
                self.push(&id, Item::Cleared(ack_id), 0);
            }
            // Nothing precedes it.
            write if !self.sessions.contains_key(&id) && self.writer.unsaved(&id).is_none() => {
                self.released(&write);
                return Some(write);
            }
            write => self.push(&id, Item::Write(Box::new(write)), bytes),
        }
        self.keep_limits(&id);
        None
    }

    /// Of a held session only its state in the main Store is kept. Whoever
    /// waits for a write gets a refusal, so nothing is sent on its account.
    fn take_held(&mut self, id: &str, write: StoreWrite) -> Option<StoreWrite> {
        match &write {
            StoreWrite::Moved {
                mark: MovedMark::Resume,
                ..
            } => {
                if self.held.get(id).is_some_and(Option::is_none) {
                    self.held.remove(id);
                    // The last commit before the hold may have no effects yet.
                    self.sessions.entry(id.to_owned()).or_default().unapplied = true;
                    self.push(id, Item::Cleared(None), 0);
                }
                None
            }
            StoreWrite::AppendEvent(_) | StoreWrite::Moved { .. } => {
                tracing::debug!(session = id, "a row of a held session is dropped");
                None
            }
            StoreWrite::DeleteSession(_) if self.abandoned.contains(id) => Some(write),
            // It would come back with rows whose effects nobody has seen.
            StoreWrite::DeleteSession(_) => {
                tracing::error!(session = id, "a held session is not deleted");
                None
            }
            _ if needs_rows(&write) => {
                fail_write_ack(&write, self.acks.as_ref(), HELD);
                None
            }
            _ => Some(write),
        }
    }

    fn push(&mut self, id: &str, item: Item, bytes: usize) {
        let session = self.sessions.entry(id.to_owned()).or_default();
        session.bytes = session.bytes.saturating_add(bytes);
        session.waiting.push_back(Waiting {
            item,
            bytes,
            since: Instant::now(),
        });
    }

    fn change(&mut self, id: &str, change: Change) {
        let step = Decided {
            change: Some(change),
            ..Decided::default()
        };
        self.push(id, Item::Rows(Rows { step, open: false }), 64);
    }

    fn append(&mut self, id: &str, envelope: Envelope, bytes: usize) {
        // A worker event can write to the main Store between two of its rows.
        // The later row still belongs to the event.
        if let Some(session) = self.sessions.get_mut(id) {
            for one in &mut session.waiting {
                if let Item::Rows(rows) = &mut one.item
                    && rows.open
                {
                    rows.step.events.push(envelope);
                    one.bytes = one.bytes.saturating_add(bytes);
                    session.bytes = session.bytes.saturating_add(bytes);
                    return;
                }
            }
        }
        let step = Decided {
            events: vec![envelope],
            ..Decided::default()
        };
        self.push(id, Item::Rows(Rows { step, open: false }), bytes);
    }

    /// The step whose end mark has not come. Other writes of the session can
    /// have arrived after it.
    fn open_step(&mut self, id: &str) -> Option<&mut Rows> {
        let waiting = &mut self.sessions.get_mut(id)?.waiting;
        waiting.iter_mut().find_map(|one| match &mut one.item {
            Item::Rows(rows) if rows.open => Some(rows),
            _ => None,
        })
    }

    fn mark(&mut self, id: &str, mark: MovedMark) {
        match mark {
            MovedMark::Begin if self.open_step(id).is_some() => {
                self.hold(id, "a worker event began inside another one");
            }
            MovedMark::Begin => {
                let step = Decided::default();
                self.push(id, Item::Rows(Rows { step, open: true }), 64);
            }
            MovedMark::End { output } => {
                if let Some(rows) = self.open_step(id) {
                    rows.step.output = output;
                    rows.open = false;
                } else {
                    self.hold(id, "a worker event ended without its beginning");
                }
            }
            MovedMark::Abort => self.hold(id, "the projection of a worker event stopped"),
            MovedMark::Resume
            | MovedMark::Abandon
            | MovedMark::SetAside(_)
            | MovedMark::Keep(_) => {}
            MovedMark::Cleared { applied } => self.push(id, Item::Ended { applied }, 0),
        }
    }

    /// A barrier over all sessions waits for the rows that are here now. It
    /// does not hold back the queue meanwhile.
    fn fence(&mut self, write: StoreWrite) -> Option<StoreWrite> {
        let busy: Vec<_> = self.sessions.keys().cloned().collect();
        if busy.is_empty() {
            return Some(write);
        }
        self.next_fence += 1;
        self.fences.insert(self.next_fence, (write, busy.len()));
        for id in busy {
            self.push(&id, Item::Fence(self.next_fence), 0);
        }
        None
    }

    fn fail_fence(&mut self, fence: u64, reason: &str) {
        if let Some((write, _)) = self.fences.remove(&fence) {
            fail_write_ack(&write, self.acks.as_ref(), reason);
        }
    }

    fn cost(&self, id: &str) -> usize {
        let waiting = self.sessions.get(id).map_or(0, |session| session.bytes);
        waiting.saturating_add(self.writer.unsaved(id).unwrap_or(0))
    }

    /// Memory is bounded per session and in all. One item of any size fits an
    /// empty lane.
    fn keep_limits(&mut self, id: &str) {
        let Some(session) = self.sessions.get(id) else {
            return;
        };
        let alone = session.waiting.len() <= 1 && self.writer.unsaved(id).is_none();
        if session.waiting.len() > self.limits.session_items
            || (!alone && self.cost(id) > self.limits.session_bytes)
        {
            self.hold(id, "too many of its rows wait for the ledger");
        }
        let costs = self.sessions.keys().map(|id| (self.cost(id), id));
        let (all, largest) = costs.fold((0_usize, None), |(all, largest), one| {
            (all.saturating_add(one.0), largest.max(Some(one)))
        });
        if all > self.limits.all_bytes
            && self.sessions.len() > 1
            && let Some(id) = largest.map(|(_, id)| id.clone())
        {
            self.hold(&id, "too many rows wait for the ledger");
        }
    }

    /// Drop what is not durable, and take no more rows until the session was
    /// read from the ledger again.
    fn hold(&mut self, id: &str, reason: &str) {
        if self.held.contains_key(id) {
            return;
        }
        tracing::error!(session = id, reason, "a moved session is held");
        self.held.insert(id.to_owned(), Some(reason.to_owned()));
        let session = self.sessions.remove(id).unwrap_or_default();
        for waiting in session.waiting {
            match waiting.item {
                Item::Write(write) => fail_write_ack(&write, self.acks.as_ref(), HELD),
                Item::Fence(fence) => self.fail_fence(fence, HELD),
                // The main Store may have cleared it already.
                Item::Cleared(Some(waiter)) | Item::Forget(_, Some(waiter)) => {
                    if let Some(acks) = &self.acks {
                        acks.complete(waiter, Err(CLEAR_OUTCOME_UNKNOWN.to_owned()));
                    }
                }
                Item::Rows(_) | Item::Ended { .. } | Item::Cleared(_) | Item::Forget(..) => {}
            }
        }
        self.passive.usage(id, None);
        self.finish_hold(id);
    }

    /// Tell about a hold once nothing of the session is under way. The ledger
    /// may still take a commit, and the answer of an old job must not meet the
    /// session that is read again.
    fn finish_hold(&mut self, id: &str) {
        if self.held.get(id).is_none_or(Option::is_none)
            || self.running.values().any(|job| job.session() == Some(id))
            || !self.writer.discard(id)
        {
            return;
        }
        self.open.remove(id);
        if let Some(reason) = self.held.get_mut(id).and_then(Option::take) {
            self.tell(Report::Held {
                session_id: id.to_owned(),
                reason,
            });
        }
    }

    fn tell(&self, report: Report) {
        if self.reports.send(report).is_err() {
            tracing::warn!("nobody listens to the transcript lane");
        }
    }

    /// Start what can start. Apply the writes that come back to the queue, and
    /// then call this again until there are none.
    ///
    /// No row of a session in `retrying` may be stored meanwhile: the queue
    /// still has a write that came before it, and one that gives a notice back
    /// must not miss that the notice arrives while it is written.
    pub fn pump(&mut self, retrying: &HashSet<&str>) -> Vec<StoreWrite> {
        while let Some(done) = self.jobs.try_join_next_with_id() {
            self.done(done);
        }
        let mut ready = Vec::new();
        let ids: Vec<_> = self.sessions.keys().cloned().collect();
        for id in ids {
            self.pump_session(&id, &mut ready, retrying.contains(id.as_str()));
        }
        if !self.committing
            && let Some(mut commit) = self.writer.prepare(now_ms())
        {
            self.committing = true;
            let (store, record) = (self.store.clone(), Arc::clone(&self.record));
            self.spawn(Job::Commit, async move {
                // Also while the main Store has them: a move may come first.
                commit.incidents = incidents_of(&commit);
                store.name_machines(&mut commit.incidents).await;
                let lost = record.commit(Arc::new(commit)).await;
                Done::Committed(lost.map(|lost| store.count_lost_incidents(lost)))
            });
        }
        ready
    }

    fn spawn(&mut self, job: Job, work: impl Future<Output = Done> + Send + 'static) {
        self.running.insert(self.jobs.spawn(work).id(), job);
    }

    /// Every row before the first waiting item is durable and applied.
    fn is_settled(&self, id: &str) -> bool {
        let applied = |session: &Session| !session.unapplied && !session.applying;
        self.writer.unsaved(id).is_none() && self.sessions.get(id).is_none_or(applied)
    }

    fn pump_session(&mut self, id: &str, ready: &mut Vec<StoreWrite>, retrying: bool) {
        self.expire(id);
        self.start_apply(id);
        let mut released = false;
        while let Some(session) = self.sessions.get(id) {
            match session.waiting.front().map(|first| &first.item) {
                None => {
                    if self.is_settled(id) && session.ending.is_none() {
                        self.sessions.remove(id);
                        self.close_idle(id);
                    }
                    return;
                }
                Some(Item::Rows(_)) => {
                    if session.ending.is_some() && !self.end_clear(id) {
                        return;
                    }
                    // The writes that were released come first.
                    if !released && !retrying {
                        self.start_accept(id);
                    }
                    return;
                }
                Some(Item::Ended { .. }) => {
                    // Without a Clear in the ledger there is nothing to end.
                    if session.ending.is_none() {
                        self.pop(id);
                    } else if !self.end_clear(id) {
                        return;
                    }
                }
                Some(Item::Cleared(_)) => {
                    if !released && !retrying {
                        self.start_note(id);
                    }
                    return;
                }
                Some(Item::Forget(..)) => {
                    if self.is_settled(id) {
                        self.start_note(id);
                    } else {
                        self.writer.flush_session(id);
                    }
                    return;
                }
                Some(Item::Write(_) | Item::Fence(_)) => {
                    if !self.is_settled(id) {
                        self.writer.flush_session(id);
                        return;
                    }
                    released = true;
                    match self.pop(id) {
                        Some(Item::Write(write)) => {
                            self.released(&write);
                            ready.push(*write);
                        }
                        Some(Item::Fence(fence)) => ready.extend(self.pass_fence(fence)),
                        _ => return,
                    }
                }
            }
        }
    }

    fn pop(&mut self, id: &str) -> Option<Item> {
        let session = self.sessions.get_mut(id)?;
        let first = session.waiting.pop_front()?;
        session.bytes = session.bytes.saturating_sub(first.bytes);
        Some(first.item)
    }

    /// Whether the first item is the one that an answer is for. Any other is
    /// kept, and the session is held.
    fn fronts(&mut self, id: &str, is: fn(&Item) -> bool) -> bool {
        let first = self.sessions.get(id).and_then(|one| one.waiting.front());
        let fits = first.is_some_and(|first| is(&first.item));
        if !fits {
            self.hold(id, "an answer about a Clear came out of turn");
        }
        fits
    }

    /// Read the note of a Clear, or remove it.
    fn start_note(&mut self, id: &str) {
        let Some(session) = self.sessions.get_mut(id) else {
            return;
        };
        if session.noting || !session.note.ready() {
            return;
        }
        let forget = match session.waiting.front().map(|first| &first.item) {
            Some(Item::Forget(from, _)) => Some(*from),
            _ => None,
        };
        session.noting = true;
        let (store, session_id) = (self.store.clone(), id.to_owned());
        self.spawn(Job::Note(id.to_owned()), async move {
            match forget {
                Some(from) => Done::Forgotten(store.finish_clear(&session_id, from).await),
                None => Done::Noted(store.pending_clear(&session_id).await),
            }
        });
    }

    fn noted(&mut self, id: &str, noted: anyhow::Result<Option<u64>>) {
        let Some(session) = self.sessions.get_mut(id) else {
            return;
        };
        session.noting = false;
        let from = match noted {
            Ok(from) => from,
            Err(error) => {
                tracing::warn!(session = id, error = %format!("{error:#}"), "a pending Clear cannot be read; trying again");
                session.note.failed(self.limits.retry);
                return;
            }
        };
        session.note = Retry::default();
        if !self.fronts(id, |item| matches!(item, Item::Cleared(_))) {
            return;
        }
        let Some(Item::Cleared(waiter)) = self.pop(id) else {
            return;
        };
        let (Some(from), Some(session)) = (from, self.sessions.get_mut(id)) else {
            // It was not committed, and the queue has said so.
            return;
        };
        let step = Decided {
            change: Some(Change::Clear { from }),
            ..Decided::default()
        };
        let since = Instant::now();
        for item in [
            Item::Forget(from, waiter),
            Item::Rows(Rows { step, open: false }),
        ] {
            session.waiting.push_front(Waiting {
                item,
                bytes: 0,
                since,
            });
        }
    }

    fn forgotten(&mut self, id: &str, result: anyhow::Result<()>) {
        let Some(session) = self.sessions.get_mut(id) else {
            return;
        };
        session.noting = false;
        if let Err(error) = result {
            tracing::warn!(session = id, error = %format!("{error:#}"), "a finished Clear is still noted; trying again");
            session.note.failed(self.limits.retry);
            return;
        }
        session.note = Retry::default();
        if !self.fronts(id, |item| matches!(item, Item::Forget(..))) {
            return;
        }
        let Some(Item::Forget(_, waiter)) = self.pop(id) else {
            return;
        };
        let Some(waiter) = waiter else {
            self.tell(Report::Cleared {
                session_id: id.to_owned(),
            });
            return;
        };
        if let Some(session) = self.sessions.get_mut(id) {
            session.ending = Some(Instant::now());
        }
        if let Some(acks) = &self.acks {
            acks.complete(waiter, Ok(true));
        }
    }

    /// Once the Hub has ended its Clear: what came before that belongs to the
    /// cleared conversation. Whether the rows can go on.
    fn end_clear(&mut self, id: &str) -> bool {
        let Some(session) = self.sessions.get_mut(id) else {
            return false;
        };
        let ended = session
            .waiting
            .iter()
            .enumerate()
            .find_map(|(at, one)| match one.item {
                Item::Ended { applied } => Some((at, applied)),
                _ => None,
            });
        let Some((at, applied)) = ended else {
            return false;
        };
        if !applied {
            self.hold(id, "the Hub kept a conversation that is cleared");
            return false;
        }
        for one in session.waiting.iter_mut().take(at) {
            if let Item::Rows(rows) = &mut one.item {
                if rows.open {
                    return false;
                }
                let events = rows.step.events.iter().map(|event| event.seq);
                rows.step.without_row.extend(events);
            }
        }
        session.waiting.remove(at);
        session.ending = None;
        true
    }

    fn pass_fence(&mut self, fence: u64) -> Option<StoreWrite> {
        let (_, left) = self.fences.get_mut(&fence)?;
        *left -= 1;
        if *left > 0 {
            return None;
        }
        self.fences.remove(&fence).map(|(write, _)| write)
    }

    fn released(&mut self, write: &StoreWrite) {
        match write {
            StoreWrite::UpdateSessionUsage { session_id, usage } => {
                let raw = usage.as_ref().map(|usage| &usage.raw);
                self.passive.usage(session_id, raw);
            }
            StoreWrite::ClearEvents { session_id, .. } => self.passive.usage(session_id, None),
            _ => {}
        }
    }

    fn close_idle(&mut self, id: &str) {
        if self.open.len() > OPEN_IDLE && self.writer.close(id) {
            self.open.remove(id);
        }
    }

    /// Whoever waits gets an answer in bounded time, and a missing end mark
    /// does not stop the session silently.
    fn expire(&mut self, id: &str) {
        let Some(session) = self.sessions.get(id) else {
            return;
        };
        let late = |one: &&Waiting| one.since.elapsed() >= self.limits.wait;
        let mut late = session.waiting.iter().filter(late);
        if late.any(|one| matches!(&one.item, Item::Rows(rows) if rows.open)) {
            self.hold(id, "the end of a worker event did not come");
        } else if session
            .ending
            .is_some_and(|since| since.elapsed() >= self.limits.wait)
        {
            self.hold(id, "the Hub did not end a Clear");
        } else {
            self.refuse_waiting(id, Some(self.limits.wait));
        }
    }

    /// Fail the writes that somebody waits for, at least the old ones. A
    /// refused write is never applied later.
    fn refuse_waiting(&mut self, id: &str, older: Option<Duration>) {
        let Some(session) = self.sessions.get_mut(id) else {
            return;
        };
        let (mut kept, mut fences) = (VecDeque::new(), Vec::new());
        for one in session.waiting.drain(..) {
            let old = older.is_none_or(|wait| one.since.elapsed() >= wait);
            match &one.item {
                Item::Write(write) if old && needs_rows(write) => {
                    fail_write_ack(write, self.acks.as_ref(), NOT_STORED);
                    session.bytes = session.bytes.saturating_sub(one.bytes);
                }
                Item::Fence(fence) if old => fences.push(*fence),
                _ => kept.push_back(one),
            }
        }
        session.waiting = kept;
        for fence in fences {
            self.fail_fence(fence, NOT_STORED);
        }
    }

    fn start_accept(&mut self, id: &str) {
        let Some(session) = self.sessions.get_mut(id) else {
            return;
        };
        if session.accepting > 0 || !session.accept.ready() {
            return;
        }
        let closed = |one: &Waiting| match &one.item {
            Item::Rows(rows) if !rows.open => Some(rows.step.clone()),
            _ => None,
        };
        let steps: Vec<_> = session
            .waiting
            .iter()
            .map_while(closed)
            .take(STEPS)
            .collect();
        if steps.is_empty() {
            return;
        }
        session.accepting = steps.len();
        let load = (!self.writer.is_open(id)).then(|| self.record.load(id.to_owned()));
        let (store, session_id) = (self.store.clone(), id.to_owned());
        self.spawn(Job::Accept(id.to_owned()), async move {
            let accepted = accept(&store, &session_id, load, steps).await;
            Done::Accepted(accepted.map(Box::new))
        });
    }

    fn start_apply(&mut self, id: &str) {
        let Some(session) = self.sessions.get_mut(id) else {
            return;
        };
        if !session.unapplied || session.applying || !session.apply.ready() {
            return;
        }
        (session.unapplied, session.applying) = (false, true);
        let (store, session_id) = (self.store.clone(), id.to_owned());
        self.spawn(Job::Apply(id.to_owned()), async move {
            Done::Applied(moved_rows::apply(&store, &session_id, Seen::Live).await)
        });
    }

    /// Wait until [`Self::pump`] has something to do. Can be cancelled.
    pub async fn changed(&mut self) {
        let now = Instant::now();
        let mut wake = now + self.limits.wait;
        for session in self.sessions.values() {
            let expires = |one: &&Waiting| match &one.item {
                Item::Rows(rows) => rows.open,
                Item::Write(write) => needs_rows(write),
                Item::Fence(_) => true,
                Item::Cleared(_) | Item::Forget(..) | Item::Ended { .. } => false,
            };
            let oldest = session.waiting.iter().find(expires);
            let oldest = oldest.map(|one| one.since + self.limits.wait);
            let accept = session.accept.at.filter(|_| session.accepting == 0);
            let apply = session.apply.at.filter(|_| session.unapplied);
            let note = session.note.at.filter(|_| !session.noting);
            let ending = session.ending.map(|since| since + self.limits.wait);
            wake = [oldest, accept, apply, note, ending]
                .into_iter()
                .flatten()
                .fold(wake, Instant::min);
        }
        if let Some(due) = self.writer.next_due_ms() {
            let left = u64::try_from(due.saturating_sub(now_ms())).unwrap_or(0);
            wake = wake.min(now + Duration::from_millis(left));
        }
        tokio::select! {
            Some(done) = self.jobs.join_next_with_id() => self.done(done),
            () = tokio::time::sleep_until(wake) => {}
        }
    }

    fn done(&mut self, done: Result<(Id, Done), JoinError>) {
        let (task, done) = match done {
            Ok((task, done)) => (task, Ok(done)),
            Err(error) => (error.id(), Err(anyhow::Error::new(error))),
        };
        // A job that panicked failed, and its outcome is unknown. Every job may
        // run again with the same input.
        let job = self.running.remove(&task);
        let session = job.as_ref().and_then(Job::session).map(str::to_owned);
        match (job, done) {
            (Some(Job::Commit), Ok(Done::Committed(result))) => self.committed(result),
            (Some(Job::Commit), Err(error)) => self.committed(Err(error)),
            (Some(Job::Accept(id)), Ok(Done::Accepted(result))) => self.accepted(&id, result),
            (Some(Job::Accept(id)), Err(error)) => self.accepted(&id, Err(error)),
            (Some(Job::Apply(id)), Ok(Done::Applied(result))) => self.applied(&id, result),
            (Some(Job::Apply(id)), Err(error)) => self.applied(&id, Err(error)),
            (Some(Job::Note(id)), Ok(Done::Noted(result))) => self.noted(&id, result),
            (Some(Job::Note(id)), Ok(Done::Forgotten(result))) => self.forgotten(&id, result),
            // Both can be repeated.
            (Some(Job::Note(id)), Err(error)) => self.noted(&id, Err(error)),
            (job, _) => debug_assert!(job.is_none(), "a job answers for itself"),
        }
        if let Some(id) = session {
            self.finish_hold(&id);
        }
    }

    fn accepted(&mut self, id: &str, result: anyhow::Result<Box<Accepted>>) {
        // It was held meanwhile.
        let Some(session) = self.sessions.get_mut(id) else {
            return;
        };
        let steps = std::mem::take(&mut session.accepting);
        let accepted = match result {
            Ok(accepted) => accepted,
            Err(error) => {
                tracing::warn!(session = id, error = %format!("{error:#}"), "rows for the ledger cannot be prepared; trying again");
                session.accept.failed(self.limits.retry);
                self.refuse_waiting(id, None);
                return;
            }
        };
        session.accept = Retry::default();
        for _ in 0..steps {
            self.pop(id);
        }
        if let Err(error) = self.decide(id, *accepted) {
            self.hold(id, &format!("{error:#}"));
        }
    }

    fn decide(&mut self, id: &str, accepted: Accepted) -> anyhow::Result<()> {
        if let Some(stored) = accepted.stored {
            let stored = stored.context("the ledger does not keep this transcript")?;
            self.writer.open(id, stored)?;
            self.open.insert(id.to_owned());
        }
        for (step, images) in accepted.steps {
            for pins in images {
                self.writer.keep_images(id, pins)?;
            }
            let events = step.events.clone();
            // The Hub numbers a row once, so only a recent one can come twice.
            // One that cannot be compared is refused.
            if !self.writer.decided(id, step, now_ms(), |_| None)? {
                continue;
            }
            for event in events {
                if let Some(quota) = self.passive.observe(&event)
                    && let Some(session) = self.sessions.get_mut(id)
                {
                    session.quotas.insert((event.session_id, event.seq), quota);
                }
            }
        }
        Ok(())
    }

    fn committed(&mut self, result: anyhow::Result<()>) {
        self.committing = false;
        if let Err(error) = result {
            tracing::warn!(error = %format!("{error:#}"), "the ledger did not take a commit; trying again");
            self.writer.failed(now_ms());
            let failing: Vec<_> = self.writer.failing().map(|(id, _)| id.to_owned()).collect();
            for id in failing {
                self.refuse_waiting(&id, None);
            }
        } else {
            for settled in self.writer.settled() {
                let id = settled.session_id;
                if !self.held.contains_key(&id) {
                    self.sessions.entry(id).or_default().unapplied = true;
                }
            }
            for ack in self.writer.acks_due() {
                self.tell(Report::Stored {
                    session_id: ack.session_id.clone(),
                    worker_epoch: ack.position.worker_epoch.clone(),
                    runtime_seq: ack.position.durable,
                });
                self.writer.ack_sent(&ack);
            }
        }
        let held: Vec<_> = self.held.keys().cloned().collect();
        for id in held {
            self.finish_hold(&id);
        }
    }

    fn applied(&mut self, id: &str, result: anyhow::Result<()>) {
        let Some(session) = self.sessions.get_mut(id) else {
            return;
        };
        session.applying = false;
        if let Err(error) = result {
            tracing::warn!(session = id, error = %format!("{error:#}"), "the effects of ledger rows are not in the main Store; trying again");
            session.unapplied = true;
            session.apply.failed(self.limits.retry);
            self.refuse_waiting(id, None);
            return;
        }
        session.apply = Retry::default();
        if self.writer.unsaved(id).is_none() && !session.quotas.is_empty() {
            let quotas = std::mem::take(&mut session.quotas);
            let store = self.store.clone();
            // Evidence only. A lost one is not repeated, as in the queue.
            tokio::spawn(async move { passive::committed(&store, quotas).await });
        }
    }

    /// Before a shutdown: what has no end mark never gets one, and the rest is
    /// due now.
    pub fn close(&mut self) {
        let ids: Vec<_> = self.sessions.keys().cloned().collect();
        for id in ids {
            if self.open_step(&id).is_some() {
                self.hold(&id, "the Controller stops inside a worker event");
            }
        }
        self.writer.flush();
    }
}

impl super::PendingUnit {
    /// The session of a write that is not grouped with others.
    pub(super) fn other_lane(&self) -> Option<&str> {
        match self {
            Self::Other { write, .. } => write.persistence_ordering_lane(),
            _ => None,
        }
    }
}

/// Whether a write must not happen when rows before it are missing.
fn needs_rows(write: &StoreWrite) -> bool {
    store_write_ack_id(write).is_some()
        || matches!(
            write,
            StoreWrite::ClearEvents { .. }
                | StoreWrite::Moved { .. }
                | StoreWrite::FreezeLineagePrefix { .. }
                | StoreWrite::Barrier { .. }
        )
}

async fn accept(
    store: &Store,
    session_id: &str,
    load: Option<Answer<Option<StoredSession>>>,
    mut steps: Vec<Decided>,
) -> anyhow::Result<Accepted> {
    let stored = match load {
        Some(load) => Some(load.await?),
        None => None,
    };
    for step in &mut steps {
        for event in &step.events {
            if let Some(child) = envelope_subagent_child_uuid(event)
                && !store
                    .purging_children(session_id, &[child])
                    .await?
                    .is_empty()
            {
                step.without_row.insert(event.seq);
            }
        }
    }
    let artifacts = store.artifacts();
    let prepare = move || {
        let mut prepared = Vec::with_capacity(steps.len());
        for mut step in steps {
            let mut kept = Vec::new();
            for envelope in &mut step.events {
                if !step.without_row.contains(&envelope.seq) {
                    let (event, pins) = images::prepare(&artifacts, envelope.event.clone())?;
                    envelope.event = event;
                    kept.push(pins);
                }
            }
            prepared.push((step, kept));
        }
        anyhow::Ok(prepared)
    };
    let steps = tokio::task::spawn_blocking(prepare).await??;
    Ok(Accepted { stored, steps })
}

#[cfg(test)]
#[path = "moved_lane_tests.rs"]
mod tests;

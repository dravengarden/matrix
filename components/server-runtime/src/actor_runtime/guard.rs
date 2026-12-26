//! Hands over what the guard has stopped (`chg-tfmpjh-actor-storm-guard`).
//!
//! It runs on a thread of its own and uses nothing that a storm can fill: no actor, no
//! effect and no notification place. It reads an alarm, logs it, offers it to a
//! [`Receiver`] until that accepts it, and then marks it as told. A crash in between
//! offers it again with the same ID. Without a receiver it is only logged and stays
//! owed. The end of what was held is an alarm too, after its beginning was accepted.
//! A second task watches the ledger's writer without asking the ledger.
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::actor_ledger::{
    HomeWriter, Ledger, OwedAlarm, ToldAlarm, WriteClass, owed_alarms, recovered_holds,
};
use crate::store::{RuntimeIncidentWrite, Store};

mod alarm;
mod doubts;
mod list;
#[cfg(test)]
pub(super) mod tests;

pub use alarm::{Alarm, Answer, Look, Never, NotNow, Priority, Receiver};

const POLL: Duration = Duration::from_secs(5);
/// No read and no incident is waited for longer.
const LIMIT: Duration = Duration::from_secs(2);
/// A receiver that says nothing for this time has not answered.
const CALL: Duration = Duration::from_secs(15);
const LAST_RETRY: Duration = Duration::from_secs(5 * 60);
const HOUR: Duration = Duration::from_secs(60 * 60);
/// Offers an hour. What is more urgent goes first, and P1 always.
const CALLS: usize = 60;
/// Without a commit for this time the writer is stuck.
const STUCK: Duration = Duration::from_secs(30);
/// An alarm that is owed for longer is logged again, once an hour.
const LATE: Duration = Duration::from_secs(10 * 60);
const OWED: usize = 1000;
/// How long an alarm stays after it was told.
const KEPT_MS: i64 = 7 * 86_400_000;
/// How many IDs the task remembers, far more than it reads at once.
const REMEMBERED: usize = 20 * OWED;

/// What a receiver is told instead of the name of the machine.
const HOME: &str = "home-1";

/// Everything here that hands over alarms.
pub struct Alarms {
    thread: Option<AlarmThread>,
    doubts: Option<JoinHandle<()>>,
}

/// Start handing over alarms. The receiver is a program of the host that reads a file in
/// `directory` and answers there. Without one, nobody outside Matrix is told. Without a
/// ledger there is no work to stop, and only the domains without a store are told.
pub fn start(store: Option<Store>, ledger: Option<Ledger>, directory: Option<PathBuf>) -> Alarms {
    // All share it: it is the only writer of its file.
    let receiver = directory.map(|at| Arc::new(list::List::new(&at)) as Arc<dyn Receiver>);
    let doubts = store.clone().zip(receiver.clone());
    let doubts = doubts.map(|(store, receiver)| doubts::start(store, receiver, HOME));
    let thread = ledger.and_then(|ledger| {
        AlarmThread::start(ledger, store, receiver, HOME)
            .inspect_err(|error| {
                let error = format!("{error:#}");
                tracing::error!(error, "nobody is told of work that the guard stops");
            })
            .ok()
    });
    Alarms { thread, doubts }
}

impl Alarms {
    /// Before the ledger closes.
    pub async fn stop(self) {
        if let Some(doubts) = self.doubts {
            doubts.abort();
        }
        if let Some(thread) = self.thread {
            thread.stop().await;
        }
    }
}

/// The running thread.
pub struct AlarmThread {
    stop: watch::Sender<bool>,
    thread: std::thread::JoinHandle<()>,
}

impl AlarmThread {
    /// `home` is a name for this Home that may leave it. Call inside the runtime of the
    /// server.
    ///
    /// # Errors
    /// When the system cannot start a thread.
    pub fn start(
        ledger: Ledger,
        store: Option<Store>,
        receiver: Option<Arc<dyn Receiver>>,
        home: &str,
    ) -> Result<Self> {
        if receiver.is_none() {
            tracing::warn!("no receiver for alarms: held work is only logged and listed");
        }
        let (stop, mut stopped) = watch::channel(false);
        let incidents = Incidents {
            store,
            server: Handle::current(),
        };
        let mut teller = Teller::new(ledger.clone(), receiver.clone(), home, incidents.clone());
        let mut watchdog = Watchdog::new(ledger, receiver, home, incidents);
        let mut run = move || -> Result<()> {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            runtime.block_on(async {
                tokio::select! {
                    _ = stopped.wait_for(|stop| *stop) => {}
                    () = async {
                        loop {
                            teller.pass(Instant::now()).await;
                            tokio::time::sleep(POLL).await;
                        }
                    } => {}
                    () = async {
                        loop {
                            tokio::time::sleep(POLL).await;
                            watchdog.pass(Instant::now()).await;
                        }
                    } => {}
                }
            });
            // A read that hangs must not hold the server up.
            runtime.shutdown_background();
            Ok(())
        };
        let thread = std::thread::Builder::new()
            .name("actor-alarm".into())
            .spawn(move || {
                if let Err(error) = run() {
                    let error = format!("{error:#}");
                    tracing::error!(error, "nobody is told of work that the guard stops");
                }
            })
            .context("starting the thread of the alarm")?;
        Ok(Self { stop, thread })
    }

    pub async fn stop(self) {
        self.stop.send_replace(true);
        let ended = tokio::task::spawn_blocking(move || self.thread.join().is_ok());
        if !matches!(tokio::time::timeout(LIMIT, ended).await, Ok(Ok(true))) {
            tracing::warn!("the thread of the alarm did not end in order");
        }
    }
}

/// One piece of work at a time, waited for only up to [`LIMIT`]. What takes longer is
/// asked for again by the next pass.
struct OneAtATime<T>(Option<JoinHandle<T>>);

impl<T> OneAtATime<T> {
    async fn run(&mut self, start: impl FnOnce() -> JoinHandle<T>) -> Option<T> {
        let mut task = self.0.take().unwrap_or_else(start);
        if let Ok(done) = tokio::time::timeout(LIMIT, &mut task).await {
            return done.ok();
        }
        self.0 = Some(task);
        None
    }
}

/// The next offer after one that was not answered.
struct Again {
    at: Instant,
    delay: Duration,
}

impl Again {
    fn after(before: Option<&Self>, now: Instant) -> Self {
        let delay = before.map_or(POLL, |again| (again.delay * 2).min(LAST_RETRY));
        Self {
            at: now + delay,
            delay,
        }
    }
}

async fn offer(receiver: &dyn Receiver, alarm: &Alarm) -> Answer {
    tokio::time::timeout(CALL, receiver.deliver(alarm))
        .await
        .unwrap_or(Answer::Retry(NotNow::Timeout))
}

struct Teller {
    ledger: Ledger,
    receiver: Option<Arc<dyn Receiver>>,
    home: String,
    incidents: Incidents,
    read: OneAtATime<Result<(Vec<OwedAlarm>, bool)>>,
    /// Some holds are over, and nobody has used their lanes since.
    recovered: bool,
    /// Those that were logged.
    seen: BTreeSet<i64>,
    /// Accepted. This process never offers them again.
    told: BTreeSet<ToldAlarm>,
    /// Those of them that the ledger does not know yet.
    unmarked: BTreeSet<ToldAlarm>,
    marking: Option<(BTreeSet<ToldAlarm>, JoinHandle<Result<()>>)>,
    pruned: Option<Instant>,
    /// When each owed one was last offered.
    offered: BTreeMap<ToldAlarm, Instant>,
    /// Rejected ones wait an hour, so that they do not hold the others up.
    rejected: BTreeMap<ToldAlarm, Instant>,
    /// The receiver did not answer, or had no time.
    again: Option<Again>,
    calls: VecDeque<Instant>,
    warned: Option<Instant>,
}

impl Teller {
    fn new(
        ledger: Ledger,
        receiver: Option<Arc<dyn Receiver>>,
        home: &str,
        incidents: Incidents,
    ) -> Self {
        Self {
            ledger,
            receiver,
            home: home.into(),
            incidents,
            read: OneAtATime(None),
            recovered: false,
            seen: BTreeSet::new(),
            told: BTreeSet::new(),
            unmarked: BTreeSet::new(),
            marking: None,
            pruned: None,
            offered: BTreeMap::new(),
            rejected: BTreeMap::new(),
            again: None,
            calls: VecDeque::new(),
            warned: None,
        }
    }

    async fn pass(&mut self, now: Instant) {
        if let Some(owed) = self.owed().await {
            self.note(&owed, now);
            self.tell(&owed, now).await;
            if let Some(receiver) = &self.receiver {
                receiver.looked(Look::Ledger);
            }
        }
        self.mark(now).await;
    }

    /// None if the ledger does not answer.
    async fn owed(&mut self) -> Option<Vec<OwedAlarm>> {
        let ledger = self.ledger.clone();
        let limit = OWED + self.unmarked.len();
        let read = move || {
            ledger.read(|db| {
                let recovered = recovered_holds(db, super::now_ms())?;
                Ok((owed_alarms(db, limit)?, !recovered.is_empty()))
            })
        };
        match self.read.run(|| tokio::task::spawn_blocking(read)).await? {
            Ok((mut owed, recovered)) => {
                self.recovered = recovered;
                // The ledger may not know yet what was told.
                owed.retain(|alarm| !self.told.contains(&alarm.told()));
                Some(owed)
            }
            Err(error) => {
                let error = format!("{error:#}");
                tracing::warn!(error, "the alarm could not read the ledger");
                None
            }
        }
    }

    /// Log each alarm once, and store it as an incident if that goes quickly.
    fn note(&mut self, owed: &[OwedAlarm], now: Instant) {
        let mut new = Vec::new();
        for alarm in owed.iter().filter(|alarm| alarm.ended_at_ms.is_none()) {
            if remember(&mut self.seen, alarm.id) {
                log(alarm, self.receiver.is_some());
                new.push(incident(alarm));
            }
        }
        self.incidents.note(new);
        let oldest = owed
            .iter()
            .map(|alarm| alarm.ended_at_ms.unwrap_or(alarm.held_at_ms))
            .min();
        let age_ms = oldest.map_or(0, |at_ms| super::now_ms().saturating_sub(at_ms));
        let warned = self
            .warned
            .is_some_and(|at| now.saturating_duration_since(at) < HOUR);
        if age_ms > millis(LATE) && !warned {
            self.warned = Some(now);
            tracing::error!(owed = owed.len(), age_ms, "alarms are still not accepted");
        }
    }

    async fn tell(&mut self, owed: &[OwedAlarm], now: Instant) {
        let Some(receiver) = self.receiver.clone() else {
            return;
        };
        if self.again.as_ref().is_some_and(|again| again.at > now) {
            return;
        }
        let old = |at: &Instant| now.saturating_duration_since(*at) >= HOUR;
        self.rejected.retain(|_, at| !old(at));
        while self.calls.front().is_some_and(old) {
            self.calls.pop_front();
        }
        let ids: BTreeSet<_> = owed.iter().map(OwedAlarm::told).collect();
        self.offered.retain(|id, _| ids.contains(id));
        let mut due: Vec<_> = owed
            .iter()
            .filter(|row| !self.rejected.contains_key(&row.told()))
            .map(|row| (row.told(), Alarm::of(row, &self.home)))
            .collect();
        // Ends come last. One that gets no answer goes behind the others of its priority.
        due.sort_by_key(|(id, alarm)| (id.1, alarm.priority, self.offered.get(id).copied(), id.0));
        let began = Instant::now();
        for (id, alarm) in due {
            // A slow receiver must not keep a new alarm from being read.
            if began.elapsed() > POLL {
                break;
            }
            if self.calls.len() >= CALLS && alarm.priority != Priority::P1 {
                break;
            }
            self.calls.push_back(now);
            self.offered.insert(id, now);
            match offer(receiver.as_ref(), &alarm).await {
                Answer::Accepted => {
                    self.again = None;
                    remember(&mut self.told, id);
                    self.unmarked.insert(id);
                    // At once, because the next offer may take long.
                    self.mark(now).await;
                }
                // Nothing left the process, so it counts for no limit.
                Answer::Ready => {
                    self.calls.pop_back();
                }
                Answer::Retry(code) => {
                    tracing::warn!(?code, "an alarm was not accepted and is offered again");
                    self.again = Some(Again::after(self.again.as_ref(), now));
                    return;
                }
                Answer::Rejected(code) => {
                    tracing::error!(?code, "an alarm was rejected and stays owed");
                    self.rejected.insert(id, now);
                }
            }
        }
    }

    /// Tell the ledger. Only this is tried again if it fails, never the offer. It
    /// waits for nothing.
    async fn mark(&mut self, now: Instant) {
        if let Some((ids, task)) = self.marking.take_if(|(_, task)| task.is_finished()) {
            match task.await {
                Ok(Ok(())) => self.unmarked.retain(|id| !ids.contains(id)),
                Ok(Err(error)) => {
                    let error = format!("{error:#}");
                    tracing::warn!(error, "an alarm was told and could not be marked");
                }
                Err(error) => tracing::warn!(%error, "marking an alarm panicked"),
            }
        }
        let prune = self
            .pruned
            .is_none_or(|at| now.saturating_duration_since(at) >= HOUR);
        if self.marking.is_some() || (self.unmarked.is_empty() && !prune && !self.recovered) {
            return;
        }
        if prune {
            self.pruned = Some(now);
        }
        let (ledger, ids) = (self.ledger.clone(), self.unmarked.clone());
        let marked: Vec<_> = ids.iter().copied().collect();
        let recovered = std::mem::take(&mut self.recovered);
        let task = tokio::spawn(async move {
            let now_ms = super::now_ms();
            if !marked.is_empty() {
                let mark = move |home: &mut HomeWriter| home.alarms_told(&marked, now_ms);
                ledger.write_async(WriteClass::Control, mark).await?;
            }
            if recovered {
                // The next look finds them again if this fails.
                let end = move |home: &mut HomeWriter| home.end_recovered_holds(now_ms);
                ledger.write_async(WriteClass::Control, end).await?;
            }
            if prune {
                let class = WriteClass::Background { bytes: 16 * 1024 };
                let prune = move |home: &mut HomeWriter| home.prune_alarms(now_ms - KEPT_MS);
                // The next hour tries it again.
                if let Err(error) = ledger.write_async(class, prune).await {
                    tracing::debug!(%error, "old alarms stay for now");
                }
            }
            Ok(())
        });
        self.marking = Some((ids, task));
    }
}

/// Watches the writer in memory only. It never asks the ledger, nor the task that
/// does. What it has to say outlives the process with a [`Receiver`] that keeps it.
struct Watchdog {
    ledger: Ledger,
    receiver: Option<Arc<dyn Receiver>>,
    home: String,
    incidents: Incidents,
    stuck: Duration,
    /// The present stall was logged.
    logged: bool,
    /// Offered until it is accepted, also when the writer goes on meanwhile.
    owed: Option<Alarm>,
    /// It was accepted, and its end was not told yet.
    open: Option<Alarm>,
    /// When the writer last stood still.
    stood_still: Option<Instant>,
    again: Option<Again>,
}

impl Watchdog {
    fn new(
        ledger: Ledger,
        receiver: Option<Arc<dyn Receiver>>,
        home: &str,
        incidents: Incidents,
    ) -> Self {
        let owed = receiver.as_ref().and_then(|receiver| receiver.left());
        Self {
            ledger,
            receiver,
            home: home.into(),
            incidents,
            stuck: STUCK,
            logged: false,
            owed,
            open: None,
            stood_still: None,
            again: None,
        }
    }

    async fn pass(&mut self, now: Instant) {
        let stalled = self.ledger.stalled_for();
        if stalled < self.stuck {
            self.logged = false;
            self.goes_on(now);
        } else {
            self.stands_still(super::now_ms().saturating_sub(millis(stalled)), now);
        }
        self.tell(now).await;
        // Also while the ledger cannot be read.
        if let Some(receiver) = &self.receiver {
            receiver.looked(Look::Writer {
                works: stalled < self.stuck
                    && self.owed.is_none()
                    && self.open.is_none()
                    && self.ledger.has_written(),
            });
        }
    }

    async fn tell(&mut self, now: Instant) {
        let waits = self.again.as_ref().is_some_and(|again| again.at > now);
        let (Some(alarm), Some(receiver)) = (&self.owed, &self.receiver) else {
            return;
        };
        if waits {
            return;
        }
        match offer(receiver.as_ref(), alarm).await {
            Answer::Accepted => {
                self.again = None;
                let told = self.owed.take();
                // An end is the last word.
                self.open = told.filter(|alarm| !alarm.is_end());
            }
            Answer::Ready => {}
            answer => {
                tracing::warn!(?answer, "the alarm of the writer is offered again");
                self.again = Some(Again::after(self.again.as_ref(), now));
            }
        }
    }

    /// It ends only after an hour without another stop, so a writer that stops again and
    /// again is one alarm. That of an earlier process ends only after a commit of this one,
    /// which alone shows that the writer works; [`Look::Writer`] says the same.
    fn goes_on(&mut self, now: Instant) {
        let quiet = self
            .stood_still
            .is_none_or(|at| now.saturating_duration_since(at) >= HOUR);
        let works = quiet && self.ledger.has_written();
        if let Some(open) = self.open.as_ref().filter(|_| works && self.owed.is_none()) {
            self.owed = Some(open.clone().ended(super::now_ms()));
        }
    }

    fn stands_still(&mut self, since_ms: i64, now: Instant) {
        if !self.logged {
            self.logged = true;
            let alarm = OwedAlarm {
                id: 0,
                reason: "writer_stuck".into(),
                operation: "ledger".into(),
                session_id: None,
                count: 1,
                pending: 0,
                held_at_ms: since_ms,
                enforced: true,
                waits: true,
                ended_at_ms: None,
            };
            log(&alarm, self.receiver.is_some());
            self.incidents.note(vec![incident(&alarm)]);
        }
        self.stood_still = Some(now);
        if self.owed.is_none() && self.open.is_none() {
            self.owed = Some(Alarm::writer_stuck(&self.home, since_ms));
        }
    }
}

fn millis(time: Duration) -> i64 {
    i64::try_from(time.as_millis()).unwrap_or(i64::MAX)
}

/// True the first time.
fn remember<T: Ord>(ids: &mut BTreeSet<T>, id: T) -> bool {
    let new = ids.insert(id);
    if ids.len() > REMEMBERED {
        ids.pop_first();
    }
    new
}

fn log(alarm: &OwedAlarm, receiver: bool) {
    let result = match (alarm.enforced, receiver) {
        (true, true) => "work of an actor was stopped or slowed",
        (true, false) => "work of an actor was stopped or slowed, and nobody can be told",
        (false, _) => "work of an actor went on, and would have been stopped or slowed",
    };
    tracing::error!(
        event_name = signal_codes::SignalCode::ActorWorkHeld.as_str(),
        reason = alarm.reason.as_str(),
        operation = alarm.operation.as_str(),
        session_id = alarm.session_id.as_deref(),
        count = alarm.count,
        pending = alarm.pending,
        age_ms = super::now_ms().saturating_sub(alarm.held_at_ms),
        "{result}"
    );
}

fn incident(alarm: &OwedAlarm) -> RuntimeIncidentWrite {
    let summary = if alarm.enforced {
        "Matrix stopped or slowed automatic work at its limit"
    } else {
        "Automatic work went over its limit; nothing was stopped"
    };
    RuntimeIncidentWrite {
        // The same after a restart, so that there is one.
        id: format!("actor-work-held-{}-{}", alarm.held_at_ms, alarm.id),
        occurred_at_ms: alarm.held_at_ms,
        source: "controller".into(),
        classification: "actor_work_held".into(),
        severity: "error".into(),
        state: "failed".into(),
        summary: format!("{summary}: {} ({})", alarm.operation, alarm.reason),
        fingerprint: format!("actor.work_held:{}:{}", alarm.reason, alarm.operation),
        session_id: alarm.session_id.clone(),
        client_id: None,
        machine_id: None,
        trace_id: None,
        build: Some(env!("CARGO_PKG_VERSION").into()),
        evidence_start_ms: alarm.held_at_ms.saturating_sub(30_000),
        evidence_end_ms: alarm.held_at_ms.saturating_add(30_000),
        detail: serde_json::json!({
            "reason": alarm.reason,
            "operation": alarm.operation,
            "count": alarm.count,
            "pending": alarm.pending,
            "enforced": alarm.enforced,
        }),
    }
}

/// Stores incidents beside everything else. The connections of the store belong to the
/// runtime of the server. Nobody waits for it, and nothing depends on it.
#[derive(Clone)]
struct Incidents {
    store: Option<Store>,
    server: Handle,
}

impl Incidents {
    fn note(&self, new: Vec<RuntimeIncidentWrite>) {
        let Some(store) = self.store.clone().filter(|_| !new.is_empty()) else {
            return;
        };
        self.server.spawn(async move {
            for incident in new {
                let note = store.note_runtime_incident(&incident);
                match tokio::time::timeout(LIMIT, note).await {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => tracing::warn!(%error, "an alarm has no incident"),
                    Err(error) => {
                        tracing::warn!(%error, "the store takes no incident of an alarm in time");
                        return;
                    }
                }
            }
        });
    }
}

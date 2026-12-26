//! The one thread that writes the ledger. Jobs that wait together share one
//! commit and one fsync, and nobody hears of a result before it is durable.
//! Reads and Object staging happen on the caller's side (req-ab5312).
use std::{
    collections::VecDeque,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, anyhow, ensure};
use parking_lot::{Condvar, Mutex};
use rusqlite::Connection;
use tokio::sync::{oneshot, watch};

use super::{
    BackgroundWritesPaused, BackupReader, Checkpoint, CheckpointController, CoreTables, CoreTx,
    HomeWriter, LocalCas, Pruned, history,
};

/// How long background work waits for company. Urgent work ends the wait.
const GATHER: Duration = Duration::from_millis(5);
/// Background work in one commit, so that a command behind it stays quick.
const BATCH_JOBS: usize = 128;
const BATCH_BYTES: usize = 1024 * 1024;
const MAX_COMMANDS: usize = 256;
const MAX_BACKGROUND: usize = 1024;
const MAX_BACKGROUND_BYTES: usize = 16 * 1024 * 1024;
/// Frames of 4 KiB that gather in the WAL before a checkpoint starts.
const CHECKPOINT_FRAMES: u64 = 4096;

/// Who waits for a write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteClass {
    /// A user. Commits at once, ahead of background work.
    Command,
    /// The host's own bookkeeping, such as an effect's outcome or a
    /// revocation. Commits at once and is never refused, so its callers must
    /// bound themselves.
    Control,
    /// Nobody in particular. Waits a few milliseconds to share a commit, and
    /// is refused while a backup keeps the WAL at its cap. `bytes` is about
    /// what it writes.
    Background { bytes: usize },
    /// Output that already exists and must be stored, such as a transcript.
    /// Shares commits like background work, but a backup does not stop it:
    /// its source would have to keep everything meanwhile. `LedgerBusy` can
    /// still refuse it, so its caller keeps the input and retries.
    Stream { bytes: usize },
}

/// Too much work is waiting. Nothing was written; keep the input and retry.
#[derive(Debug, PartialEq, Eq)]
pub struct LedgerBusy;

impl std::fmt::Display for LedgerBusy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ledger queue full; retry")
    }
}

impl std::error::Error for LedgerBusy {}

/// Tells the caller. The argument is why the shared commit failed, if it did.
type Answer = Box<dyn FnOnce(Option<&str>) + Send>;
/// Runs in the open transaction. False rolls this job back.
type Work = Box<dyn FnOnce(&mut HomeWriter) -> (bool, Answer) + Send>;
/// Needs the writer's connection but no transaction.
type Outside = Box<dyn FnOnce(&HomeWriter) + Send>;

struct Job {
    work: Work,
    bytes: usize,
}

#[derive(Default)]
struct Waiting {
    /// A write that must not wait. It goes first, in a commit of its own.
    now: Option<Job>,
    /// The writer has taken work and has not come back for more.
    working: bool,
    urgent: VecDeque<Job>,
    commands: usize,
    background: VecDeque<Job>,
    background_bytes: usize,
    background_since: Option<Instant>,
    outside: VecDeque<Outside>,
    closed: bool,
    progress: Progress,
}

/// Whether commits go on, for a watch that must not ask the ledger itself.
#[derive(Default)]
struct Progress {
    /// Since when something waits, or is being written, without a commit.
    owed_since: Option<Instant>,
    /// The first and the last commit that failed since one that did not.
    failing: Option<(Instant, Instant)>,
    /// This process has changed the ledger and committed that.
    wrote: bool,
}

impl Progress {
    fn committed(&mut self, Committed { ok, wrote }: Committed, more: bool) {
        self.wrote |= wrote;
        let now = Instant::now();
        self.owed_since = more.then_some(now);
        self.failing = (!ok).then(|| (self.failing.map_or(now, |(first, _)| first), now));
    }

    fn stalled_for(&self) -> Duration {
        let owed = self.owed_since.map(|since| since.elapsed());
        let failing = self.failing.map(|(first, last)| last - first);
        owed.max(failing).unwrap_or_default()
    }
}

/// What became of some jobs.
#[derive(Clone, Copy)]
struct Committed {
    /// The last commit.
    ok: bool,
    /// One of them changed something, so it proves more than that nothing failed.
    wrote: bool,
}

#[derive(Default)]
struct Queue {
    waiting: Mutex<Waiting>,
    changed: Condvar,
}

enum Next {
    Outside(Outside),
    Commit(Vec<Job>),
    Close,
}

impl Queue {
    fn push(&self, class: WriteClass, work: Work) -> Result<()> {
        let mut waiting = self.waiting.lock();
        ensure!(!waiting.closed, "ledger closed");
        let now = Instant::now();
        match class {
            WriteClass::Command => {
                ensure!(waiting.commands < MAX_COMMANDS, LedgerBusy);
                waiting.commands += 1;
                waiting.urgent.push_back(Job { work, bytes: 0 });
            }
            WriteClass::Control => waiting.urgent.push_back(Job { work, bytes: 0 }),
            WriteClass::Background { bytes } | WriteClass::Stream { bytes } => {
                // One job of any size fits an empty queue.
                let full = waiting.background.len() >= MAX_BACKGROUND
                    || waiting.background_bytes.saturating_add(bytes) > MAX_BACKGROUND_BYTES;
                ensure!(!full || waiting.background.is_empty(), LedgerBusy);
                waiting.background_bytes += bytes;
                waiting.background_since.get_or_insert_with(Instant::now);
                waiting.background.push_back(Job { work, bytes });
            }
        }
        waiting.progress.owed_since.get_or_insert(now);
        drop(waiting);
        self.changed.notify_one();
        Ok(())
    }

    /// Only if the writer would take it at once. Background work that still gathers
    /// waits behind it.
    fn push_now(&self, work: Work) -> Result<()> {
        let mut waiting = self.waiting.lock();
        ensure!(!waiting.closed, "ledger closed");
        let busy = waiting.working
            || waiting.now.is_some()
            || !waiting.urgent.is_empty()
            || !waiting.outside.is_empty();
        ensure!(!busy, LedgerBusy);
        waiting.now = Some(Job { work, bytes: 0 });
        waiting.progress.owed_since.get_or_insert_with(Instant::now);
        drop(waiting);
        self.changed.notify_one();
        Ok(())
    }

    fn push_outside(&self, work: Outside) -> Result<()> {
        let mut waiting = self.waiting.lock();
        ensure!(!waiting.closed, "ledger closed");
        waiting.outside.push_back(work);
        drop(waiting);
        self.changed.notify_one();
        Ok(())
    }

    /// The jobs of the last [`Next::Commit`] have their answer.
    fn committed(&self, jobs: Committed) {
        let mut waiting = self.waiting.lock();
        let more = !waiting.urgent.is_empty() || !waiting.background.is_empty();
        waiting.progress.committed(jobs, more);
    }

    /// Wait for work. What was accepted before closing is still written.
    fn next(&self) -> Next {
        let mut waiting = self.waiting.lock();
        waiting.working = false;
        loop {
            if let Some(job) = waiting.now.take() {
                waiting.working = true;
                return Next::Commit(vec![job]);
            }
            if let Some(work) = waiting.outside.pop_front() {
                waiting.working = true;
                return Next::Outside(work);
            }
            let due = waiting.background_since.map(|since| since + GATHER);
            if !waiting.urgent.is_empty()
                || waiting.background.len() >= BATCH_JOBS
                || waiting.background_bytes >= BATCH_BYTES
                || due.is_some_and(|due| waiting.closed || due <= Instant::now())
            {
                waiting.working = true;
                return Next::Commit(waiting.take());
            }
            match due {
                Some(due) => {
                    self.changed.wait_until(&mut waiting, due);
                }
                None if waiting.closed => return Next::Close,
                None => self.changed.wait(&mut waiting),
            }
        }
    }
}

impl Waiting {
    /// Everything urgent, then background work up to its share.
    fn take(&mut self) -> Vec<Job> {
        let mut jobs: Vec<_> = self.urgent.drain(..).collect();
        self.commands = 0;
        let mut bytes = 0;
        for _ in 0..BATCH_JOBS {
            let Some(job) = self.background.pop_front() else {
                break;
            };
            bytes += job.bytes;
            self.background_bytes -= job.bytes;
            jobs.push(job);
            if bytes >= BATCH_BYTES {
                break;
            }
        }
        if self.background.is_empty() {
            self.background_since = None;
        }
        jobs
    }
}

/// Run `jobs` in as few transactions as possible, usually one.
fn commit(writer: &mut HomeWriter, jobs: Vec<Job>) -> Committed {
    let (mut ok, mut wrote) = (true, false);
    let mut jobs = jobs.into_iter().peekable();
    while jobs.peek().is_some() {
        if let Err(error) = writer.db.execute_batch("BEGIN IMMEDIATE") {
            // Dropping a job tells its caller that nothing was written.
            tracing::error!(%error, "could not start a ledger commit");
            return Committed { ok: false, wrote };
        }
        let mut answers = Vec::new();
        let mut changed = false;
        let mut lost = None;
        for job in jobs.by_ref() {
            let (kept, answer) = run(writer, job);
            changed |= kept;
            answers.push(answer);
            // A full disk or an I/O error ends the whole transaction.
            if writer.db.is_autocommit() {
                lost = Some("the shared transaction was rolled back".to_owned());
                break;
            }
        }
        if lost.is_none()
            && let Err(error) = writer.db.execute_batch("COMMIT")
        {
            lost = Some(error.to_string());
        }
        writer.end_batch();
        ok = lost.is_none();
        wrote |= ok && changed;
        if let Some(error) = &lost {
            tracing::error!(%error, jobs = answers.len(), "a ledger commit failed");
        }
        for answer in answers {
            answer(lost.as_deref());
        }
    }
    Committed { ok, wrote }
}

/// Each job is a savepoint, so a refused one leaves no trace in the commit it
/// shares with others. Whether it left a change, and what its caller hears.
fn run(writer: &mut HomeWriter, job: Job) -> (bool, Answer) {
    // Without a savepoint, or with one in an unknown state, give up the
    // transaction. The caller sees that and tells everyone in it.
    let give_up = |writer: &mut HomeWriter, error: rusqlite::Error| {
        tracing::error!(%error, "ledger savepoint failed");
        writer.end_batch();
    };
    if let Err(error) = writer.db.execute_batch("SAVEPOINT job") {
        give_up(writer, error);
        return (false, Box::new(move |_| drop(job)));
    }
    let before = writer.db.total_changes();
    let (keep, answer) = (job.work)(writer);
    let changed = keep && writer.db.total_changes() > before;
    if !writer.db.is_autocommit() {
        let end = if keep {
            "RELEASE job"
        } else {
            "ROLLBACK TO job; RELEASE job"
        };
        if let Err(error) = writer.db.execute_batch(end) {
            give_up(writer, error);
        }
    }
    (changed, answer)
}

fn work<T: Send + 'static>(
    write: impl FnOnce(&mut HomeWriter) -> Result<T> + Send + 'static,
    reply: impl FnOnce(Result<T>) + Send + 'static,
) -> Work {
    Box::new(move |writer| {
        let result = catch_unwind(AssertUnwindSafe(|| write(writer)))
            .unwrap_or_else(|_| Err(anyhow!("ledger write panicked")));
        let keep = result.is_ok();
        let answer = move |lost: Option<&str>| {
            reply(match (result, lost) {
                (Ok(_), Some(reason)) => Err(anyhow!("ledger commit failed: {reason}")),
                (result, _) => result,
            });
        };
        (keep, Box::new(answer))
    })
}

/// The connection that copies the WAL beside the writer, once needed.
type Checkpointer = Arc<Mutex<Option<Connection>>>;

struct Shared {
    queue: Arc<Queue>,
    checkpoints: CheckpointController,
    checkpointer: Checkpointer,
    cas: LocalCas,
    epoch: i64,
    committed: watch::Sender<()>,
    writer: Option<JoinHandle<()>>,
}

impl Drop for Shared {
    fn drop(&mut self) {
        self.queue.waiting.lock().closed = true;
        self.queue.changed.notify_one();
        if let Some(writer) = self.writer.take()
            // A job can own the last handle.
            && writer.thread().id() != thread::current().id()
            && writer.join().is_err()
        {
            tracing::error!("ledger writer panicked");
        }
    }
}

/// A handle to the ledger's writer thread. When the last handle goes, the
/// thread finishes what it accepted and closes the ledger.
#[derive(Clone)]
pub struct Ledger(Arc<Shared>);

impl Ledger {
    /// Move `writer` to a thread of its own.
    ///
    /// # Panics
    /// If the system cannot start a thread, as `std::thread::spawn` does.
    pub fn start(writer: HomeWriter) -> Self {
        let queue = Arc::new(Queue::default());
        let checkpoints = writer.checkpoints().clone();
        let checkpointer = Arc::new(Mutex::new(None));
        let committed = watch::Sender::new(());
        let (cas, epoch) = (writer.cas().clone(), writer.epoch);
        let thread = {
            let (queue, committed) = (queue.clone(), committed.clone());
            let checkpointer = checkpointer.clone();
            thread::Builder::new()
                .name("ledger-writer".into())
                .spawn(move || serve(writer, &queue, &committed, &checkpointer))
                .expect("start the ledger writer")
        };
        Self(Arc::new(Shared {
            queue,
            checkpoints,
            checkpointer,
            cas,
            epoch,
            committed,
            writer: Some(thread),
        }))
    }

    /// The Home epoch, fixed for as long as this writer is open.
    pub fn epoch(&self) -> i64 {
        self.0.epoch
    }

    pub fn cas(&self) -> &LocalCas {
        &self.0.cas
    }

    pub fn checkpoints(&self) -> &CheckpointController {
        &self.0.checkpoints
    }

    /// Changes after each commit that can have queued input or an effect.
    pub fn committed(&self) -> watch::Receiver<()> {
        self.0.committed.subscribe()
    }

    /// Make whoever waits for `committed` look again.
    pub fn wake(&self) {
        self.0.committed.send_replace(());
    }

    /// Read the last committed state, beside the writer. Blocking.
    pub fn read<T>(&self, read: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        self.0.checkpoints.with_reader(read)
    }

    /// How long work has waited, or a job has run, without a commit, or for how long
    /// every commit has failed. Zero when all goes well. It never waits for the writer.
    #[must_use]
    pub fn stalled_for(&self) -> Duration {
        self.0.queue.waiting.lock().progress.stalled_for()
    }

    /// Whether this process has changed the ledger and committed that. A job that was
    /// refused or found nothing to do does not count.
    #[must_use]
    pub fn has_written(&self) -> bool {
        self.0.queue.waiting.lock().progress.wrote
    }

    #[cfg(test)]
    pub(super) fn waiting(&self) -> usize {
        let waiting = self.0.queue.waiting.lock();
        waiting.urgent.len() + waiting.background.len()
    }

    fn submit(&self, class: WriteClass, work: Work) -> Result<()> {
        let background = matches!(class, WriteClass::Background { .. });
        if background && self.0.checkpoints.status().background_writes_paused {
            return Err(BackgroundWritesPaused.into());
        }
        self.0.queue.push(class, work)
    }

    /// Run `write` in a commit shared with other work, and return once it is
    /// durable. An error leaves nothing behind. Blocking.
    pub fn write<T: Send + 'static>(
        &self,
        class: WriteClass,
        write: impl FnOnce(&mut HomeWriter) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (reply, result) = mpsc::sync_channel(1);
        self.submit(class, work(write, move |value| drop(reply.send(value))))?;
        result.recv().context("ledger write lost")?
    }

    /// `write` for async callers. An accepted write happens even if the
    /// caller stops waiting.
    pub async fn write_async<T: Send + 'static>(
        &self,
        class: WriteClass,
        write: impl FnOnce(&mut HomeWriter) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (reply, result) = oneshot::channel();
        self.submit(class, work(write, move |value| drop(reply.send(value))))?;
        result.await.context("ledger write lost")?
    }

    /// `core` for a caller that holds a lock on which others wait, such as the one of the
    /// main Store. It never stands in line: if the writer has other work, or has not quite
    /// finished the write before, it is refused.
    ///
    /// Background and stream work that was accepted earlier can follow it. So that work
    /// has to check place and generation in its own commit, not when it is queued.
    ///
    /// # Errors
    /// `LedgerBusy`: `write` did not run. After any other error the commit may have
    /// happened, so ask the ledger.
    pub async fn core_now<D: CoreTables, T: Send + 'static>(
        &self,
        write: impl FnOnce(&CoreTx<'_, D>) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (reply, result) = oneshot::channel();
        let work = work(
            move |home| home.core::<D, T>(write),
            move |value| drop(reply.send(value)),
        );
        self.0.queue.push_now(work)?;
        result.await.context("ledger write lost")?
    }

    /// Write Core rows, and any messages to actors, in one commit.
    pub async fn core<D: CoreTables, T: Send + 'static>(
        &self,
        class: WriteClass,
        write: impl FnOnce(&CoreTx<'_, D>) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        self.write_async(class, move |home| home.core::<D, T>(write))
            .await
    }

    /// Create or extend the tables of `D`. Call at each start. Blocking.
    pub fn install_core<D: CoreTables>(&self) -> Result<()> {
        self.write(WriteClass::Control, |home| home.install_core::<D>())
    }

    /// Check committed state and perform one nonblocking handoff before the next
    /// write. Never wait for I/O, a lock or another ledger job in this callback.
    pub async fn between_commits<T: Send + 'static>(
        &self,
        action: impl FnOnce(&Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (reply, result) = oneshot::channel();
        self.0.queue.push_outside(Box::new(move |writer| {
            if !reply.is_closed() {
                let _ = reply.send(writer.checkpoints().with_reader(action));
            }
        }))?;
        result.await.context("ledger closed")?
    }

    /// Copy the WAL into the ledger file. Most copying happens beside the
    /// writer, which only does the rest. Blocking.
    pub fn checkpoint(&self) -> Result<Checkpoint> {
        let mut beside = self.0.checkpointer.lock();
        copy_wal(&self.0.checkpoints, &mut beside)?;
        let (reply, result) = mpsc::sync_channel(1);
        self.0.queue.push_outside(Box::new(move |writer| {
            let _ = reply.send(writer.checkpoint());
        }))?;
        result.recv().context("ledger closed")?
    }

    /// Prune history, what it alone referred to and what deleted actors left,
    /// in small commits between other work. Stops early while a backup pauses
    /// background work or the queue is full; the next pass goes on. Blocking.
    pub fn prune(&self) -> Result<Pruned> {
        let mut total = Pruned::default();
        while let Some(plan) = self.read(history::plan)? {
            let class = WriteClass::Background { bytes: 64 * 1024 };
            match self.write(class, move |home| home.apply_prune(&plan)) {
                Ok(pruned) => total.add(pruned),
                Err(error) if error.is::<BackgroundWritesPaused>() || error.is::<LedgerBusy>() => {
                    break;
                }
                Err(error) => return Err(error),
            }
        }
        Ok(total)
    }

    /// Remove Object files that nothing refers to. Blocking.
    pub fn collect_orphans(&self) -> Result<usize> {
        self.read(|db| self.0.cas.collect(db))
    }

    pub fn backup(&self) -> Result<BackupReader> {
        self.0.checkpoints.backup()
    }
}

fn serve(
    mut writer: HomeWriter,
    queue: &Arc<Queue>,
    committed: &watch::Sender<()>,
    checkpointer: &Checkpointer,
) {
    let mut checkpoint_at = CHECKPOINT_FRAMES;
    loop {
        match queue.next() {
            Next::Close => return,
            Next::Outside(work) => {
                work(&writer);
            }
            Next::Commit(jobs) => {
                queue.committed(commit(&mut writer, jobs));
                if std::mem::take(&mut writer.work_queued) {
                    committed.send_replace(());
                }
                let frames = writer.checkpoints().status().total_frames;
                if frames < CHECKPOINT_FRAMES {
                    // The WAL started over.
                    checkpoint_at = CHECKPOINT_FRAMES;
                } else if frames >= checkpoint_at {
                    // While a reader pins the WAL, retry only as it grows.
                    checkpoint_at = frames + CHECKPOINT_FRAMES;
                    checkpoint_beside(&writer, queue, checkpointer);
                }
            }
        }
    }
}

fn copy_wal(checkpoints: &CheckpointController, db: &mut Option<Connection>) -> Result<Checkpoint> {
    let db = match db {
        Some(db) => db,
        none => none.insert(checkpoints.open_checkpointer()?),
    };
    checkpoints.passive(db)
}

/// Let another thread do the copying, then finish on the writer, where no
/// new frame can arrive. The next write then starts the WAL over.
fn checkpoint_beside(writer: &HomeWriter, queue: &Arc<Queue>, checkpointer: &Checkpointer) {
    let (checkpoints, checkpointer) = (writer.checkpoints().clone(), checkpointer.clone());
    let queue = Arc::downgrade(queue);
    let copy = move || {
        // Another checkpoint is running.
        let Some(mut db) = checkpointer.try_lock() else {
            return;
        };
        if let Err(error) = copy_wal(&checkpoints, &mut db) {
            tracing::warn!(%error, "ledger checkpoint failed");
            return;
        }
        if let Some(queue) = queue.upgrade() {
            let _ = queue.push_outside(Box::new(|writer| {
                if let Err(error) = writer.checkpoint() {
                    tracing::warn!(%error, "ledger checkpoint failed");
                }
            }));
        }
    };
    let thread = thread::Builder::new().name("ledger-checkpoint".into());
    if let Err(error) = thread.spawn(copy) {
        tracing::warn!(%error, "could not start a ledger checkpoint");
    }
}

#[cfg(test)]
mod tests;

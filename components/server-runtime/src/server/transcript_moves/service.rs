//! A person moves transcripts through the local operator endpoint of the running
//! Controller. Nothing else does.
//!
//! One run at a time moves one session after the other, the smallest first, and
//! rests in between. It ends when it is stopped, when sessions keep failing, and
//! at once when a session had to wait long or nobody knows where a transcript is.
//! Only a person begins the next one.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, bail, ensure};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::task::{JoinHandle, spawn_blocking};

use super::{LONG, Mover, Outcome, REST};
use crate::actor_ledger::{BackgroundWritesPaused, Ledger, LedgerBusy};
use crate::ledger_format;
use crate::server::home_domains::Target;
use crate::server::{AppState, now_ms};
use crate::transcript::import::{Gate, Pace, Stopped, Unsealed, copies, drop_copy};
use crate::transcript::sqlite::TranscriptTables;

/// How long and how often a full or paused ledger is waited for.
const LATER: Duration = Duration::from_secs(5);
const TRIES: usize = 60;
/// So many sessions in a row may fail.
const FAILURES: usize = 3;
/// The latest failures that a run names.
const NAMED: usize = 20;

/// What to move. Either these sessions, or so many that can move.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    to: Target,
    #[serde(default)]
    sessions: Vec<String>,
    #[serde(default)]
    count: usize,
}

#[derive(Debug, Clone, Serialize)]
struct Failure {
    session_id: String,
    error: String,
}

/// A session that stays for now.
#[derive(Debug, Clone, Serialize)]
struct Left {
    session_id: String,
    reason: &'static str,
}

/// What a run did so far.
#[derive(Debug, Clone, Serialize)]
struct Run {
    to: Target,
    began_at_ms: i64,
    ended_at_ms: Option<i64>,
    /// Why it ended.
    ended: Option<String>,
    session_id: Option<String>,
    moved: usize,
    rows: u64,
    already: usize,
    /// How many sessions stay for now, for each reason.
    waits: BTreeMap<&'static str, usize>,
    /// Each of them. A new run tries them again.
    left: Vec<Left>,
    failed: usize,
    failures: Vec<Failure>,
    /// The longest pause of a session, moved or not.
    longest_gate_ms: u128,
    /// How long each moved session had to wait, in ms.
    #[serde(skip)]
    gated: Vec<u128>,
}

impl Run {
    fn new(to: Target) -> Self {
        Self {
            to,
            began_at_ms: now_ms(),
            ended_at_ms: None,
            ended: None,
            session_id: None,
            moved: 0,
            rows: 0,
            already: 0,
            waits: BTreeMap::new(),
            left: Vec::new(),
            failed: 0,
            failures: Vec::new(),
            longest_gate_ms: 0,
            gated: Vec::new(),
        }
    }

    fn shown(&self) -> Value {
        let mut shown = json!(self);
        let mut gated = self.gated.clone();
        gated.sort_unstable();
        if let Some(last) = gated.len().checked_sub(1) {
            shown["gated_ms"] = json!({
                "p50": gated[last / 2], "p99": gated[last * 99 / 100], "max": gated[last],
            });
        }
        shown
    }
}

struct Shared {
    mover: Mover,
    /// None on a host that records no floor.
    floor: Option<PathBuf>,
    /// The latest one.
    run: Mutex<Option<Run>>,
    pace: Mutex<Pace>,
}

pub struct TranscriptMoves {
    shared: Arc<Shared>,
    /// Held by a run, and closed for good before the ledger is.
    task: tokio::sync::Mutex<Option<JoinHandle<()>>>,
}

/// Whether the same call can work a little later.
fn is_later(error: &anyhow::Error) -> bool {
    let later = |cause: &(dyn std::error::Error + 'static)| {
        cause.is::<LedgerBusy>() || cause.is::<BackgroundWritesPaused>()
    };
    error.chain().any(later)
}

impl TranscriptMoves {
    /// `floor` is the file named by `MATRIX_LEDGER_READER_FLOOR`.
    #[must_use]
    pub fn new(state: &AppState, ledger: Ledger, floor: Option<PathBuf>) -> Option<Arc<Self>> {
        let mover = Mover {
            store: state.store.clone()?,
            hub: state.hub.clone(),
            machines: Arc::clone(&state.runtime_router),
            ledger,
            gate: Gate::new(floor.clone().unwrap_or_default()),
            decide: super::DECIDE,
            longest: Mutex::default(),
        };
        Some(Self::with(mover, floor))
    }

    pub(in crate::server) fn with(mover: Mover, floor: Option<PathBuf>) -> Arc<Self> {
        let shared = Arc::new(Shared {
            mover,
            floor,
            run: Mutex::new(None),
            pace: Mutex::new(Pace::resting()),
        });
        // What a stopped Controller left keeps the collector of images waiting.
        let own = Arc::clone(&shared);
        let clean = tokio::spawn(async move {
            let pace = own.pace.lock().clone();
            own.drop_copies(&pace).await;
        });
        Arc::new(Self {
            shared,
            task: tokio::sync::Mutex::new(Some(clean)),
        })
    }

    /// # Errors
    /// When the main Store cannot be read.
    pub async fn status(&self) -> anyhow::Result<Value> {
        let shared = &self.shared;
        let refused = shared.mover.gate.check().err();
        let floor = shared.floor.as_deref().map(ledger_format::reader_floor);
        let run = shared.run.lock().as_ref().map(Run::shown);
        let running = self.task.try_lock().map_or(true, |task| {
            task.as_ref().is_some_and(|task| !task.is_finished())
        });
        Ok(json!({
            "format": ledger_format::TRANSCRIPTS,
            "reader": ledger_format::READER,
            "writes": ledger_format::WRITES,
            "floor": floor,
            "may_move": refused.is_none(),
            "refused": refused.map(|error| format!("{error:#}")),
            "in_home": shared.mover.store.moved_sessions().await?.len(),
            "running": running,
            "run": run,
        }))
    }

    /// Begin a run. It goes on when the caller is gone.
    ///
    /// # Errors
    /// While another one runs, and when this release or host moves nothing.
    pub async fn start(&self, request: Request) -> anyhow::Result<()> {
        ensure!(
            request.sessions.is_empty() != (request.count == 0),
            "name the sessions, or say how many"
        );
        if request.to == Target::Home {
            self.shared.mover.gate.check()?;
            // One wrong name stops the whole request.
            for id in &request.sessions {
                self.shared.mover.admit(id).await?;
            }
        }
        let mut task = self.task.lock().await;
        match &*task {
            Some(task) => ensure!(task.is_finished(), "another run goes on"),
            None => bail!("the Controller stops"),
        }
        let pace = Pace::resting();
        *self.shared.pace.lock() = pace.clone();
        *self.shared.run.lock() = Some(Run::new(request.to));
        let own = Arc::clone(&self.shared);
        let run = async move { own.run(request, pace).await };
        #[cfg(test)]
        let run = {
            use crate::store::fixtures::SqliteWriteLatch;
            SqliteWriteLatch::scope_optional(SqliteWriteLatch::current(), run)
        };
        *task = Some(tokio::spawn(run));
        Ok(())
    }

    /// End the run after the session that is being moved, or in its copy.
    pub fn stop(&self) {
        self.shared.pace.lock().stop();
    }

    /// The same, for good. Returns when nothing uses the ledger any more.
    pub async fn shutdown(&self) {
        self.stop();
        let task = self.task.lock().await.take();
        if let Some(task) = task
            && let Err(error) = task.await
        {
            tracing::error!(%error, "a run that moves transcripts failed");
        }
    }
}

impl Shared {
    fn note<T>(&self, note: impl FnOnce(&mut Run) -> T) -> Option<T> {
        self.run.lock().as_mut().map(note)
    }

    async fn run(&self, request: Request, pace: Pace) {
        let to = request.to;
        let ended = match self.sessions(request, &pace).await {
            Ok(ended) => ended.to_owned(),
            Err(error) if error.is::<Stopped>() => "stopped".to_owned(),
            Err(error) => format!("{error:#}"),
        };
        if ended != UNKNOWN {
            self.drop_copies(&Pace::resting()).await;
        }
        tracing::info!(?to, ended, "a run that moves transcripts ended");
        self.note(|run| {
            run.session_id = None;
            run.ended = Some(ended);
            run.ended_at_ms = Some(now_ms());
        });
    }

    async fn sessions(&self, request: Request, pace: &Pace) -> anyhow::Result<&'static str> {
        if request.to == Target::Home {
            let ledger = self.mover.ledger.clone();
            spawn_blocking(move || ledger.install_core::<TranscriptTables>()).await??;
        }
        self.drop_copies(pace).await;
        let count = match request.count {
            0 => usize::MAX,
            count => count,
        };
        let mut in_a_row = 0;
        for id in self.choose(&request).await? {
            if self.note(|run| run.moved) >= Some(count) {
                break;
            }
            if pace.stopped() {
                return Ok("stopped");
            }
            self.note(|run| run.session_id = Some(id.clone()));
            let outcome = self.one(&id, request.to, pace).await;
            let held = std::mem::take(&mut *self.mover.longest.lock());
            self.note(|run| run.longest_gate_ms = run.longest_gate_ms.max(held.as_millis()));
            match outcome {
                Ok(outcome) => {
                    in_a_row = 0;
                    self.moved(&id, request.to, outcome);
                }
                Err(error) if error.is::<Stopped>() => return Ok("stopped"),
                Err(error) => {
                    in_a_row += 1;
                    let unknown = matches!(error.downcast_ref(), Some(Unsealed::Unknown(_)));
                    self.failed(id.clone(), &error);
                    if unknown {
                        return Ok(UNKNOWN);
                    }
                    if in_a_row == FAILURES {
                        return Ok("too_many_failures");
                    }
                }
            }
            if held > LONG {
                tracing::warn!(session_id = id, ?held, "a session had to wait long");
                return Ok("slow_gate");
            }
            tokio::time::sleep(REST).await;
        }
        Ok("done")
    }

    fn moved(&self, id: &str, to: Target, outcome: Outcome) {
        match &outcome {
            Outcome::Moved { rows, gated } => {
                tracing::info!(session_id = id, ?to, rows, ?gated, "a transcript moved");
            }
            other => tracing::info!(session_id = id, ?to, ?other, "a transcript stays"),
        }
        self.note(|run| match outcome {
            Outcome::Moved { rows, gated } => {
                run.moved += 1;
                run.rows += rows;
                run.gated.push(gated.as_millis());
            }
            Outcome::Already => run.already += 1,
            Outcome::Waits(reason) => {
                *run.waits.entry(reason).or_default() += 1;
                let session_id = id.to_owned();
                run.left.push(Left { session_id, reason });
            }
        });
    }

    fn failed(&self, session_id: String, error: &anyhow::Error) {
        let error = format!("{error:#}");
        tracing::error!(session_id, error, "a transcript did not move");
        self.note(|run| {
            run.failed += 1;
            if run.failures.len() == NAMED {
                run.failures.remove(0);
            }
            run.failures.push(Failure { session_id, error });
        });
    }

    async fn one(&self, id: &str, to: Target, pace: &Pace) -> anyhow::Result<Outcome> {
        let mut tried = 0;
        loop {
            tried += 1;
            let moved = match to {
                Target::Home => self.mover.to_ledger(id, pace).await,
                Target::Main => self.mover.to_main(id, pace).await,
            };
            match moved {
                Err(error)
                    if tried < TRIES
                        && !pace.stopped()
                        && !self.mover.was_long()
                        && is_later(&error) =>
                {
                    tokio::time::sleep(LATER).await;
                }
                moved => return moved,
            }
        }
    }

    /// The named sessions as they come, or all that can move, the smallest first.
    async fn choose(&self, request: &Request) -> anyhow::Result<Vec<String>> {
        if !request.sessions.is_empty() {
            return Ok(request.sessions.clone());
        }
        let mut all = self.mover.store.transcript_candidates().await?;
        all.retain(|one| match request.to {
            Target::Main => one.moved,
            // The gate knows the Providers.
            Target::Home => {
                self.mover.gate.admits(&one.providers)
                    && one.reasons.iter().all(|reason| *reason == "provider")
            }
        });
        all.sort_by_key(|one| one.bytes);
        Ok(all.into_iter().map(|one| one.session_id).collect())
    }

    /// Copies that nobody reads. While there is one, no image is collected.
    async fn drop_copies(&self, pace: &Pace) {
        let ledger = &self.mover.ledger;
        let dropped = async {
            let own = ledger.clone();
            for id in spawn_blocking(move || own.read(copies)).await?? {
                let mut tried = 0;
                while let Err(error) = drop_copy(pace, ledger, &id).await {
                    tried += 1;
                    if tried == TRIES || pace.stopped() || !is_later(&error) {
                        return Err(error).context(id);
                    }
                    tokio::time::sleep(LATER).await;
                }
            }
            anyhow::Ok(())
        };
        if let Err(error) = dropped.await {
            let error = format!("{error:#}");
            tracing::warn!(error, "a copy of a transcript is left in the ledger");
        }
    }
}

/// Only a start of the Controller finds out.
const UNKNOWN: &str = "unknown_outcome";

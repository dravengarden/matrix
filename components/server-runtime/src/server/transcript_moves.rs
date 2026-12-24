//! Moving the transcripts of sessions into the ledger, and back, while the
//! Controller serves them.
//!
//! Everything that takes long happens beside the session. Under its advance gate
//! only the rows since then are copied, so its worker waits for a moment, and
//! nobody else does. A session that is not idle, or whose worker's position is
//! not known, stays where it is for now.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use parking_lot::Mutex;
use tokio::time::timeout;

use super::now_ms;
use crate::actor_ledger::Ledger;
use crate::core::{Aside, Hub, OpenRows};
use crate::runtime_router::RuntimeRouter;
use crate::store::Store;
use crate::transcript::import::{Gate, Handover, Moving, Pace, Returning, Unsealed};
use crate::transcript::position::Position;

mod service;
pub use service::{Request, TranscriptMoves};

/// How long a move waits for an event that is being projected.
const GATE: Duration = Duration::from_secs(2);
/// How long the gate may be held to store and copy the last rows.
const PREPARE: Duration = Duration::from_secs(2);
/// How long it may be held while the ledger decides. After that nobody waits any
/// more, and the session is held until the next start finds out. If its worker
/// says something meanwhile, the connection of its Machine stands still, with
/// all other sessions there.
pub(in crate::server) const DECIDE: Duration = Duration::from_secs(3);
/// What may be left to copy under the gate, in bytes.
const AT_GATE: usize = 256 * 1024;
/// What the Machine has and the Hub has projected: each worker's last event.
type Positions = Vec<(String, u64)>;
/// What a Machine says of a worker without an event since the start.
const UNKNOWN: &str = "worker_position_unknown";
/// Between two times that a gate is held, so that the pauses of a Machine do not
/// add up.
const REST: Duration = Duration::from_secs(2);
/// Longer than this no gate should be held. A run ends after one that was.
const LONG: Duration = Duration::from_secs(1);
/// How long a move waits for a moment in which the Machine owes no answer.
const CALM: Duration = Duration::from_secs(2);
/// How often a move copies what came meanwhile before it gives up.
const ROUNDS: usize = 3;

/// What a move of one session came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Moved {
        rows: u64,
        /// How long the session's worker had to wait.
        gated: Duration,
    },
    /// The transcript is where it should go.
    Already,
    /// It stays for now. Try again when this reason is gone.
    Waits(&'static str),
}

enum Round<T> {
    Over(Outcome),
    /// Too much is new. Copy it without the gate.
    Behind(T),
}

fn waits<T>(reason: &'static str) -> Round<T> {
    Round::Over(Outcome::Waits(reason))
}

pub struct Mover {
    pub store: Store,
    pub hub: Hub,
    pub machines: Arc<RuntimeRouter>,
    pub ledger: Ledger,
    pub gate: Gate,
    /// [`DECIDE`], but for tests that stop in the middle.
    pub(in crate::server) decide: Duration,
    /// The longest time that a gate was held, since somebody took it.
    pub(in crate::server) longest: Mutex<Duration>,
}

/// Notes how long the gate was held, however that ended.
struct Holds<'a>(&'a Mover, Instant);

impl Drop for Holds<'_> {
    fn drop(&mut self) {
        let mut longest = self.0.longest.lock();
        *longest = (*longest).max(self.1.elapsed());
    }
}

/// Ended here, a decision is as open as after a crash.
async fn in_time<T>(
    limit: Duration,
    decision: impl Future<Output = Result<T, Unsealed>>,
) -> Result<T, Unsealed> {
    let answer = timeout(limit, decision).await;
    answer.unwrap_or_else(|late| Err(Unsealed::Unknown(late.into())))
}

impl Mover {
    /// The last event of each worker that the Hub has projected.
    fn positions(&self, id: &str) -> Result<Positions, &'static str> {
        if let Some(reason) = self.hub.handover_refusal(id) {
            return Err(reason);
        }
        let machine = self.hub.session_machine_id(id).ok_or("no_session")?;
        let machine = self.machines.runtime(&machine);
        machine.ok_or("machine_not_connected")?.output_positions(id)
    }

    /// The same for the way back. The ledger knows where each worker stands, also
    /// right after a start.
    fn positions_of_moved(&self, id: &str) -> Result<Positions, &'static str> {
        match self.positions(id) {
            Err(UNKNOWN) if !self.hub.durable_outputs(id).is_empty() => {
                Ok(self.hub.durable_outputs(id))
            }
            positions => positions,
        }
    }

    /// Refuse a session of a Provider that does not move, before anything of it
    /// is touched.
    async fn admit(&self, id: &str) -> anyhow::Result<()> {
        let providers = self.store.transcript_providers(id).await?;
        self.gate.check_providers(&providers)
    }

    /// Move one session.
    ///
    /// # Errors
    /// The session stays in the main Store. Only after [`Unsealed::Unknown`]
    /// nobody knows, and then the Hub holds it.
    pub async fn to_ledger(&self, id: &str, pace: &Pace) -> anyhow::Result<Outcome> {
        self.admit(id).await?;
        if let Err(reason) = self.positions(id) {
            return Ok(Outcome::Waits(reason));
        }
        self.store.backfill_subagent_anchors(id).await?;
        let moving = Moving::begin(
            &self.gate.clone().paced(pace.clone()),
            &self.store,
            &self.ledger,
            id,
        )
        .await?;
        let Some(mut moving) = moving else {
            return Ok(Outcome::Already);
        };
        for _ in 0..ROUNDS {
            moving.catch_up(None).await?;
            match self.under_gate(id, moving).await? {
                Round::Over(outcome) => return Ok(outcome),
                Round::Behind(left) => moving = left,
            }
            if self.was_long() {
                return Ok(Outcome::Waits("too_slow"));
            }
            tokio::time::sleep(REST).await;
        }
        Ok(Outcome::Waits("too_much_output"))
    }

    /// Give one session back to the main Store.
    ///
    /// # Errors
    /// As for [`Self::to_ledger`]; the session stays in the ledger.
    pub async fn to_main(&self, id: &str, pace: &Pace) -> anyhow::Result<Outcome> {
        if let Err(reason) = self.positions_of_moved(id) {
            return Ok(Outcome::Waits(reason));
        }
        let returning = Returning::begin(pace, &self.store, &self.ledger, id).await?;
        let Some(mut returning) = returning else {
            return Ok(Outcome::Already);
        };
        for _ in 0..ROUNDS {
            returning.catch_up(None).await?;
            match self.back_under_gate(id, returning).await? {
                Round::Over(outcome) => return Ok(outcome),
                Round::Behind(left) => returning = left,
            }
            if self.was_long() {
                return Ok(Outcome::Waits("too_slow"));
            }
            tokio::time::sleep(REST).await;
        }
        Ok(Outcome::Waits("too_much_output"))
    }

    fn was_long(&self) -> bool {
        *self.longest.lock() > LONG
    }

    /// Better hold the gate while the Machine owes no answer to any session. After
    /// a while any moment will do.
    async fn calm(&self, id: &str) {
        let machine = self.hub.session_machine_id(id);
        let Some(machine) = machine.and_then(|id| self.machines.runtime(&id)) else {
            return;
        };
        let answered = async {
            while machine.awaits_answer() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        if timeout(CALM, answered).await.is_err() {
            tracing::debug!(session_id = id, "the Machine always owes an answer");
        }
    }

    /// Everything of the session is stored where it is kept now, and what comes
    /// is set aside. Dropped before the ledger decides, that changes nothing.
    async fn quiet(
        &self,
        id: &str,
        positions: Result<Positions, &'static str>,
    ) -> anyhow::Result<Result<Quiet, &'static str>> {
        let positions = match positions {
            Ok(positions) => positions,
            Err(reason) => return Ok(Err(reason)),
        };
        let mut aside = self.hub.set_output_aside(id).context("no store queue")?;
        let Some(open_rows) = aside.stored().await else {
            return Ok(Err("rows_not_stored"));
        };
        Ok(Ok(Quiet {
            aside,
            positions,
            open_rows,
        }))
    }

    async fn under_gate(&self, id: &str, mut moving: Moving) -> anyhow::Result<Round<Moving>> {
        self.calm(id).await;
        // No Clear, deletion or change of the agent begins from here on.
        let Ok(_lifecycle) = self.hub.reserve_execution_maintenance(id) else {
            return Ok(waits("changing"));
        };
        let gate = self.hub.agent_advance_gate(id);
        let Ok(_projection) = timeout(GATE, gate.lock()).await else {
            return Ok(waits("busy"));
        };
        let started = Instant::now();
        let _holds = Holds(self, started);
        let ready = async {
            let quiet = self.quiet(id, self.positions(id)).await?;
            let all = quiet.is_ok() && moving.catch_up(Some(AT_GATE)).await?;
            anyhow::Ok((quiet, all))
        };
        let Ok(ready) = timeout(PREPARE, ready).await else {
            return Ok(waits("too_slow"));
        };
        let (quiet, all) = ready?;
        let Quiet {
            mut aside,
            positions,
            open_rows,
        } = match quiet {
            Ok(quiet) => quiet,
            Err(reason) => return Ok(waits(reason)),
        };
        if !all {
            return Ok(Round::Behind(moving));
        }
        let handover = Handover {
            positions: positions.iter().map(position).collect(),
            open_rows,
        };
        aside.deciding();
        match in_time(self.decide, moving.seal(handover, now_ms())).await {
            Ok(copied) => {
                aside.to_ledger(positions);
                Ok(Round::Over(Outcome::Moved {
                    rows: copied.rows,
                    gated: started.elapsed(),
                }))
            }
            Err(Unsealed::Kept(error)) => {
                aside.back();
                Err(error)
            }
            Err(unknown) => Err(unknown.into()),
        }
    }

    async fn back_under_gate(
        &self,
        id: &str,
        mut returning: Returning,
    ) -> anyhow::Result<Round<Returning>> {
        self.calm(id).await;
        let Ok(_lifecycle) = self.hub.reserve_execution_maintenance(id) else {
            return Ok(waits("changing"));
        };
        let gate = self.hub.agent_advance_gate(id);
        let Ok(_projection) = timeout(GATE, gate.lock()).await else {
            return Ok(waits("busy"));
        };
        let started = Instant::now();
        let _holds = Holds(self, started);
        // The ledger has the rows then, and the main Store their effects.
        let ready = async {
            let quiet = self.quiet(id, self.positions_of_moved(id)).await?;
            let all = quiet.is_ok() && returning.catch_up(Some(AT_GATE)).await?;
            anyhow::Ok((quiet, all))
        };
        let Ok(ready) = timeout(PREPARE, ready).await else {
            return Ok(waits("too_slow"));
        };
        let (quiet, all) = ready?;
        let mut aside = match quiet {
            Ok(quiet) => quiet.aside,
            Err(reason) => return Ok(waits(reason)),
        };
        let machine = self.hub.session_machine_id(id);
        let machine = machine.and_then(|id| self.machines.runtime(&id));
        let machine = machine.context("the Machine is gone")?;
        if !all {
            return Ok(Round::Behind(returning));
        }
        aside.deciding();
        match in_time(self.decide, returning.settle()).await {
            Ok(returned) => {
                machine.adopt_positions(id, self.hub.durable_outputs(id));
                aside.to_main(returned.freeze_floor);
                // The Hub acknowledges the worker's events again.
                machine.output_stored();
                Ok(Round::Over(Outcome::Moved {
                    rows: returned.rows,
                    gated: started.elapsed(),
                }))
            }
            Err(Unsealed::Kept(error)) => {
                aside.back();
                Err(error)
            }
            Err(unknown) => Err(unknown.into()),
        }
    }
}

struct Quiet {
    aside: Aside,
    positions: Positions,
    open_rows: OpenRows,
}

fn position((worker_epoch, durable): &(String, u64)) -> Position {
    Position {
        worker_epoch: worker_epoch.clone(),
        durable: *durable,
    }
}

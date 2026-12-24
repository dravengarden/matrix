//! Moving the transcripts of sessions into the ledger while the Controller
//! serves them.
//!
//! Everything that takes long happens beside the session. Under its advance gate
//! only the rows since then are copied, so its worker waits for a moment, and
//! nobody else does. A session that is not idle, or whose worker's position is
//! not known, stays where it is for now.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use tokio::time::timeout;

use super::now_ms;
use crate::actor_ledger::Ledger;
use crate::core::Hub;
use crate::runtime_router::RuntimeRouter;
use crate::store::Store;
use crate::transcript::import::{Gate, Handover, Moving, Unsealed};
use crate::transcript::position::Position;

/// How long a move waits for an event that is being projected.
const GATE: Duration = Duration::from_secs(2);
/// How long the session waits for its rows in the store queue.
const ROWS: Duration = Duration::from_secs(2);
/// What may be left to copy under the gate, in bytes.
const AT_GATE: usize = 256 * 1024;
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
    /// It was there already.
    Already,
    /// It stays for now. Try again when this reason is gone.
    Waits(&'static str),
}

enum Round {
    Over(Outcome),
    /// Too much is new. Copy it without the gate.
    Behind(Moving),
}

pub struct Mover {
    pub store: Store,
    pub hub: Hub,
    pub machines: Arc<RuntimeRouter>,
    pub ledger: Ledger,
    pub gate: Gate,
}

impl Mover {
    /// The last event of each worker that the Hub has projected.
    fn positions(&self, id: &str) -> Result<Vec<(String, u64)>, &'static str> {
        if let Some(reason) = self.hub.handover_refusal(id) {
            return Err(reason);
        }
        let machine = self.hub.session_machine_id(id).ok_or("no_session")?;
        let machine = self.machines.runtime(&machine);
        machine.ok_or("machine_not_connected")?.output_positions(id)
    }

    /// Move one session.
    ///
    /// # Errors
    /// The session stays in the main Store. Only after [`Unsealed::Unknown`]
    /// nobody knows, and then the Hub holds it.
    pub async fn to_ledger(&self, id: &str) -> anyhow::Result<Outcome> {
        if let Err(reason) = self.positions(id) {
            return Ok(Outcome::Waits(reason));
        }
        self.store.backfill_subagent_anchors(id).await?;
        let moving = Moving::begin(&self.gate, &self.store, &self.ledger, id).await?;
        let Some(mut moving) = moving else {
            return Ok(Outcome::Already);
        };
        for _ in 0..ROUNDS {
            moving.catch_up(None).await?;
            match self.under_gate(id, moving).await? {
                Round::Over(outcome) => return Ok(outcome),
                Round::Behind(left) => moving = left,
            }
        }
        Ok(Outcome::Waits("too_much_output"))
    }

    async fn under_gate(&self, id: &str, mut moving: Moving) -> anyhow::Result<Round> {
        let waits = |reason| Ok(Round::Over(Outcome::Waits(reason)));
        // No Clear, deletion or change of the agent begins from here on.
        let Ok(_lifecycle) = self.hub.reserve_execution_maintenance(id) else {
            return waits("changing");
        };
        let gate = self.hub.agent_advance_gate(id);
        let Ok(_projection) = timeout(GATE, gate.lock()).await else {
            return waits("busy");
        };
        let started = Instant::now();
        let positions = match self.positions(id) {
            Ok(positions) => positions,
            Err(reason) => return waits(reason),
        };
        // Dropped before the ledger decides, it changes nothing.
        let mut aside = self.hub.set_output_aside(id).context("no store queue")?;
        let Ok(Some(open_rows)) = timeout(ROWS, aside.stored()).await else {
            return waits("rows_not_stored");
        };
        if !moving.catch_up(Some(AT_GATE)).await? {
            return Ok(Round::Behind(moving));
        }
        let handover = Handover {
            positions: positions.iter().map(position).collect(),
            open_rows,
        };
        aside.deciding();
        match moving.seal(handover, now_ms()).await {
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
}

fn position((worker_epoch, durable): &(String, u64)) -> Position {
    Position {
        worker_epoch: worker_epoch.clone(),
        durable: *durable,
    }
}

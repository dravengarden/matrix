//! Per-Home persistence. The trusted host authenticates device proofs, supplies
//! the current Machine journal and serializes commands through one HomeWriter.
//! Timestamps are UTC milliseconds and costs are integer host accounting units.
mod alarms;
mod checkpoint;
mod core_rows;
mod delivery;
mod effects;
mod end_actor;
mod guard;
mod history;
mod ledger;
mod local_cas;
pub mod records;
mod resources;
mod writer;

pub use alarms::{OwedAlarm, ToldAlarm, owed_alarms};
pub use checkpoint::{BackgroundWritesPaused, BackupReader, Checkpoint, CheckpointController};
pub use core_rows::{CoreMessage, CoreSent, CoreTables, CoreTx, is_reserved};
pub use delivery::{
    Delivery, DeliveryCounts, DeliveryKind, HeldEffect, LedgerReads, MOST_TRIES, ParkedDelivery,
    Recipients, ScheduledEffect, TurnMeta, component_of,
};
pub use effects::{
    Attempt, Effect, EffectClass, EffectIntent, EffectOutcome, ExecutionState, NegativeCharge,
};
pub(crate) use end_actor::unfinished;
pub use guard::{
    GuardRefused, Hold, HoldReason, Lane, Limit, OwnerReleases, PromptPayer, Source, Untold, holds,
    only_held_before, prompt_holds, prompts_held, recovered_holds, untold, waiting,
};
pub use history::Pruned;
pub use ledger::{
    Authority, DEFAULT_WAL_CAP_FRAMES, HomeWriter, LedgerOrigin, Message, Receipt,
    RecoveryEvidence, SNAPSHOT_ID, Startup, Transition, TransitionPriority, Wake,
};
pub use local_cas::{LocalCas, ObjectRef};
pub use resources::ResourceBinding;
/// What a read of the ledger gets.
pub use rusqlite::Connection;
pub use writer::{Ledger, LedgerBusy, WriteClass};

#[cfg(test)]
mod tests;

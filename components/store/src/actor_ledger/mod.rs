//! Per-Home persistence. The trusted host authenticates device proofs, supplies
//! the current Machine journal and serializes commands through one HomeWriter.
//! Timestamps are UTC milliseconds and costs are integer host accounting units.
mod checkpoint;
mod core_rows;
mod delivery;
mod effects;
mod history;
mod ledger;
mod local_cas;
mod resources;

pub use checkpoint::{BackgroundWritesPaused, BackupReader, Checkpoint, CheckpointController};
pub use core_rows::{CoreMessage, CoreTables, CoreTx, is_reserved};
pub use delivery::{
    Delivery, DeliveryCounts, DeliveryKind, ParkedDelivery, ScheduledEffect, TurnMeta, component_of,
};
pub use effects::{
    Attempt, Effect, EffectClass, EffectIntent, EffectOutcome, ExecutionState, NegativeCharge,
};
pub use history::Pruned;
pub use ledger::{
    Authority, HomeWriter, LedgerOrigin, Message, Receipt, RecoveryEvidence, SNAPSHOT_ID, Startup,
    Transition, TransitionPriority, Wake,
};
pub use local_cas::{LocalCas, ObjectRef};
pub use resources::ResourceBinding;

#[cfg(test)]
mod tests;

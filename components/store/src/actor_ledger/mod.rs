//! Per-Home persistence. The trusted host authenticates device proofs, supplies
//! the current Machine journal and serializes commands through one HomeWriter.
//! Timestamps are UTC milliseconds and costs are integer host accounting units.
mod alarms;
mod checkpoint;
mod core_rows;
mod delivery;
mod effects;
mod guard;
mod history;
mod ledger;
mod local_cas;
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

/// Read one committed Home snapshot without opening a writer or creating files.
///
/// # Errors
/// Refuses a missing, restored, unmarked or incompatible ledger.
#[cfg(debug_assertions)]
pub fn rehearsal<T>(
    home: &Path,
    floor: &Path,
    read: impl FnOnce(&Connection, &LocalCas) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    use crate::ledger_format::{
        CATALOG_MOVE, READER, SCHEMA_VERSION, SESSIONS, reader_floor, required_reader,
    };
    use anyhow::{Context as _, ensure};
    use rusqlite::OpenFlags;
    let db = Connection::open_with_flags(
        home.join("home.sqlite3"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    let tx = db.unchecked_transaction()?;
    let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let application: i64 = tx.pragma_query_value(None, "application_id", |r| r.get(0))?;
    ensure!(
        version == SCHEMA_VERSION && application != SNAPSHOT_ID,
        "unrecognized or restored Home"
    );
    let required = required_reader(&tx)?.context("missing ledger mark")?;
    ensure!(
        ((SESSIONS..=READER).contains(&required) || required == CATALOG_MOVE)
            && reader_floor(floor) >= required,
        "incompatible ledger reader or floor"
    );
    let epoch: i64 = tx.query_row("SELECT epoch FROM home WHERE singleton=1", [], |r| r.get(0))?;
    ensure!(epoch > 0, "invalid Home epoch");
    read(&tx, &LocalCas::reader(home))
}

#[cfg(test)]
mod tests;

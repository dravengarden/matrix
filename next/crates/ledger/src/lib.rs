//! Single-owner SQLite storage. Native callers supply scope and check rights.
//! Adapted from actor_ledger at 68e580ad7ad79c634f211474a3e522253b27a265.
mod ahead;
mod attached;
mod attempts;
mod backup;
pub mod copy;

/// Minimum application support for the contents of a checked image.
pub enum BackupReader {
    Current,
    NewerRelease,
}
mod database;
mod erase;
mod follow;
mod growth;
mod hold;
mod kept;
mod line;
mod packed;
mod pages;
pub use packed::packed_bound;
pub use pages::{Cause, Entry, Pending, Unresolved};
mod readers;
mod snapshots;
mod spent;
#[cfg(any(test, feature = "steps"))]
pub mod steps;
mod turns;
mod upkeep;
mod watch;

use anyhow::{Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use std::sync::{Arc, Mutex, RwLock, atomic::AtomicBool};

pub use attempts::{Claimed, Item, Status};
use database::Database;
pub use erase::{ERASED, OWN, Table, Walk};
pub use follow::{Follow, Rows};
pub use kept::Kept;
pub use line::Still;
pub use readers::HOLD;
pub use spent::{LIMIT, LONG_READ, Log, Over, Slowest, Strain, spent};
pub use watch::{Watch, mark};

#[derive(Clone)]
pub struct Journal(Arc<Shared>, snapshots::Owners, u32);

/// Ends in this order: no more work on the log file, no reader, then the
/// writer, which leaves one plain file as every earlier release had it.
struct Shared {
    /// None in a copy, which others write.
    upkeep: Option<upkeep::Upkeep>,
    readers: Arc<readers::Readers>,
    marks: Arc<RwLock<watch::Marks>>,
    strain: Arc<spent::Record>,
    line: Arc<line::Line>,
    /// What `Database::blocked` was when the last writer left.
    review: Arc<AtomicBool>,
    /// One backup at a time.
    copying: Mutex<()>,
    commits: Arc<copy::trail::Commits>,
    /// The one writer. None in a copy: nothing there can decide anything.
    db: Option<Mutex<Database>>,
}

const MAX: u64 = 9_007_199_254_740_991;

fn encode<T: Serialize + DeserializeOwned>(value: &T) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(value)?;
    decode::<T>(&bytes)?;
    Ok(bytes)
}

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    actor_contract::decode(bytes).map_err(|_| anyhow::anyhow!("invalid record"))
}

fn id(value: &str) -> Result<()> {
    ensure!(
        (1..=256).contains(&value.len())
            && value.as_bytes()[0].is_ascii_alphanumeric()
            && value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.:/-".contains(&c)),
        "invalid identifier"
    );
    Ok(())
}

#[cfg(test)]
mod tests;

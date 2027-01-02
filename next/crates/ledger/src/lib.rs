//! Single-owner SQLite storage. Native callers supply scope and check rights.
//! Adapted from actor_ledger at 68e580ad7ad79c634f211474a3e522253b27a265.
mod attached;
mod attempts;
mod backup;

/// Minimum application support for the contents of a checked image.
pub enum BackupReader {
    Current,
    NewerRelease,
}
mod database;
mod erase;
mod growth;
mod hold;
mod kept;
mod packed;
mod pages;
pub use packed::packed_bound;
pub use pages::{Cause, Entry, Pending, Unresolved};
mod snapshots;
mod spent;
mod turns;
mod watch;

use anyhow::{Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use std::sync::{Arc, Mutex};

pub use attempts::{Claimed, Item, Status};
use database::Database;
pub use erase::{ERASED, Table};
pub use kept::Kept;
pub use spent::spent;
pub use watch::Watch;

#[derive(Clone)]
pub struct Journal(Arc<Mutex<Database>>, snapshots::Owners, u32);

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

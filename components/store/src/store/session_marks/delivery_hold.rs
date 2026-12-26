//! Whether the waiting work of this start may come from a restored copy.
//!
//! A copy does not know what was sent since, so its queue and its timers can hold a
//! prompt that the agent already has.
use anyhow::Result;

use super::Store;

/// Why nothing that was restored may leave by itself, and which copies that is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeliveryHold {
    pub reason: String,
    /// The restore epochs of the two files, as this start observed them.
    pub main: Option<i64>,
    pub ledger: Option<i64>,
}

impl Store {
    /// None: nothing is held. This build does not look yet.
    ///
    /// # Errors
    /// When it cannot be told. The caller then lets nothing leave.
    pub async fn delivery_hold(&self) -> Result<Option<DeliveryHold>> {
        Ok(None)
    }
}

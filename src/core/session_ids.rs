//! Opaque session identity allocation and independent creation ordering.

use std::sync::atomic::{AtomicI64, Ordering};

use super::{Hub, RestoredSession};

// Millisecond wall-clock readings alone can tie in overlapping creates. Stamp
// each new registration once, in metadata preparation order, using a logical
// millisecond step for ties (including a clock adjustment). Persist the same
// stamp, rather than allowing an asynchronous database write to reorder them.
static LAST_CREATED_AT_MS: AtomicI64 = AtomicI64::new(0);

pub(super) fn next_creation_time_ms() -> i64 {
    let now = super::now_ms();
    let previous = LAST_CREATED_AT_MS
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |last| {
            Some(now.max(last.saturating_add(1)))
        })
        .expect("creation clock always advances");
    now.max(previous.saturating_add(1))
}

fn observe_creation_time_ms(created_at_ms: Option<i64>) {
    if let Some(created_at_ms) = created_at_ms {
        LAST_CREATED_AT_MS.fetch_max(created_at_ms, Ordering::Relaxed);
    }
}

impl Hub {
    pub(super) fn seed_restored_ids(&self, sessions: &[RestoredSession]) {
        self.seed_restored_queue_ids(sessions);
        self.remember_session_ids(sessions.iter().map(|row| {
            observe_creation_time_ms(row.meta.created_at_ms);
            row.meta.id.clone()
        }));
    }

    /// Reserve identities that are already durable, including soft-deleted
    /// sessions and retained receipts. They may still be referenced outside
    /// the live session map after a Controller restart.
    pub fn remember_session_ids(&self, ids: impl IntoIterator<Item = String>) {
        self.inner.reserved_session_ids.lock().extend(ids);
    }

    /// Serialize only the short ID claim, never the asynchronous creation.
    /// A second reservation cannot pick a still-preparing ID, nor can one
    /// reuse an ID that has been removed from the Hub during this lifetime.
    pub(crate) fn reserve_session_id_with(
        &self,
        mut mint: impl FnMut() -> String,
    ) -> Option<String> {
        let sessions = self.inner.sessions.lock();
        let mut reserved = self.inner.reserved_session_ids.lock();
        (0..8)
            .map(|_| mint())
            .find(|id| !sessions.contains_key(id) && reserved.insert(id.clone()))
    }
}

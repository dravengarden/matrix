//! Which rows others write while somebody looks at everything in snapshots.
//! A change can then look at these alone, and the long look needs no turn.
use crate::Journal;
use anyhow::Result;
use std::collections::BTreeSet;
use std::panic::Location;
use std::sync::{Arc, Mutex, PoisonError, Weak};

/// Who follows longer than so many rows has to begin again.
const MOST: usize = 10_000;

/// Table and rowid.
pub type Rows = BTreeSet<(String, i64)>;
/// None once there were too many.
type Kept = Mutex<Option<Rows>>;
pub(crate) type Followers = Arc<Mutex<Vec<Weak<Kept>>>>;

pub struct Follow(Arc<Kept>);

impl Follow {
    /// Everything written since, also by a change that is open and by one that
    /// was refused. None if it was too much. A table WITHOUT ROWID tells nothing.
    pub fn rows(&self) -> Option<Rows> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

pub(crate) fn wrote(followers: &Followers, table: &str, row: i64) {
    let mut all = followers.lock().unwrap_or_else(PoisonError::into_inner);
    all.retain(|one| {
        let Some(one) = one.upgrade() else {
            return false;
        };
        let mut rows = one.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(seen) = rows.as_mut() {
            seen.insert((table.to_owned(), row));
            if seen.len() > MOST {
                *rows = None;
            }
        }
        true
    });
}

impl Journal {
    /// A read that begins after this sees every change that is not followed.
    #[track_caller]
    pub fn follow(&self) -> Result<Follow> {
        self.turn(Location::caller(), |db| {
            let kept = Arc::new(Mutex::new(Some(Rows::new())));
            db.followers
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(Arc::downgrade(&kept));
            Ok(Follow(kept))
        })
    }
}

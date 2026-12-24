//! Which old rows of a session change while its transcript is copied.
//!
//! Every function that writes `events` says so with a [`Changing`], which notes
//! the rows when it goes: after the commit, and also when nobody knows whether
//! there was one. So whoever copies a row, and finds no note once the writers
//! are done, has the newest one.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use anyhow::{Result, ensure};
use parking_lot::Mutex;

use super::Store;
use crate::model::Envelope;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changed {
    pub rows: BTreeSet<u64>,
    /// The transcript was cleared, deleted or rebuilt.
    pub all: bool,
}

#[derive(Clone, Default)]
pub(super) struct Watched(Arc<Mutex<HashMap<String, Changed>>>);

/// Notes the changes of one session until it goes.
pub struct Watch {
    watched: Watched,
    session_id: String,
}

impl Watch {
    /// What changed since the last call. A write that has not returned yet may
    /// be missing.
    #[must_use]
    pub fn take(&self) -> Changed {
        let mut watched = self.watched.0.lock();
        watched
            .get_mut(&self.session_id)
            .map(std::mem::take)
            .unwrap_or_default()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.watched.0.lock().remove(&self.session_id);
    }
}

enum Rows<'a> {
    Of(&'a [Envelope]),
    All(&'a str),
}

/// Held around a write.
pub(super) struct Changing<'a> {
    watched: &'a Watched,
    rows: Rows<'a>,
}

impl Drop for Changing<'_> {
    fn drop(&mut self) {
        let mut watched = self.watched.0.lock();
        if watched.is_empty() {
            return;
        }
        match self.rows {
            Rows::Of(rows) => {
                for row in rows {
                    if let Some(changed) = watched.get_mut(&row.session_id) {
                        changed.rows.insert(row.seq);
                    }
                }
            }
            Rows::All(session_id) => {
                if let Some(changed) = watched.get_mut(session_id) {
                    changed.all = true;
                }
            }
        }
    }
}

impl Store {
    /// # Errors
    /// While somebody else watches the session.
    pub(crate) fn watch_transcript(&self, session_id: &str) -> Result<Watch> {
        let mut watched = self.transcripts.1.0.lock();
        ensure!(
            !watched.contains_key(session_id),
            "the transcript of {session_id} is being copied already"
        );
        watched.insert(session_id.to_owned(), Changed::default());
        Ok(Watch {
            watched: self.transcripts.1.clone(),
            session_id: session_id.to_owned(),
        })
    }

    pub(super) fn changing<'a>(&'a self, rows: &'a [Envelope]) -> Changing<'a> {
        Changing {
            watched: &self.transcripts.1,
            rows: Rows::Of(rows),
        }
    }

    pub(super) fn rebuilding<'a>(&'a self, session_id: &'a str) -> Changing<'a> {
        Changing {
            watched: &self.transcripts.1,
            rows: Rows::All(session_id),
        }
    }
}

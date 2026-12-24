//! Which sessions are in the Trash, as the ledger knows it. The sessions
//! themselves are in the main Store, and so is the mark that every guard reads.
//! This second list is there for a restore of one side from a backup: a start
//! compares both before anything can be deleted for ever.
//!
//! A session that only one side has in the Trash stays there, but it is kept:
//! nothing deletes it until its user has restored it. Which side is older is not
//! known, so a mark is never taken away.
use std::{collections::BTreeMap, sync::Arc};

use anyhow::Result;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use tokio::sync::OwnedMutexGuard;

#[cfg(any(test, feature = "test-support"))]
use super::faults;
use super::{
    Store,
    rows::{Command, LibraryTables},
    side::{HomeLibrary, LibraryUnavailable},
    trash::{Request, Sessions},
};
use crate::actor_ledger::{Connection, CoreTx};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mark {
    pub at_ms: i64,
    /// Only one side had it in the Trash.
    pub kept: bool,
}

impl Mark {
    const fn new(at_ms: i64) -> Self {
        Self { at_ms, kept: false }
    }
}

/// `None` takes a session out of the Trash.
pub type Marks = Vec<(String, Option<Mark>)>;

/// What the ledger has to store after a correction. `None` before one.
pub type Corrected = Option<Marks>;

/// # Errors
/// When the ledger cannot be read.
pub fn read(db: &Connection) -> Result<BTreeMap<String, Mark>> {
    Ok(db
        .prepare("SELECT session,at_ms,kept FROM core_library_trashed")?
        .query_map([], |row| {
            let (at_ms, kept) = (row.get(1)?, row.get(2)?);
            Ok((row.get(0)?, Mark { at_ms, kept }))
        })?
        .collect::<Result<_, _>>()?)
}

/// # Errors
/// When a row cannot be written.
pub fn write(tx: &CoreTx<'_, LibraryTables>, marks: &Marks) -> Result<()> {
    for (session, mark) in marks {
        match mark {
            Some(mark) => tx.execute(
                "INSERT INTO core_library_trashed VALUES(?,?,?)
                 ON CONFLICT(session) DO UPDATE SET at_ms=excluded.at_ms,kept=excluded.kept",
                params![session, mark.at_ms, mark.kept],
            )?,
            None => tx.execute(
                "DELETE FROM core_library_trashed WHERE session=?",
                [session],
            )?,
        };
    }
    Ok(())
}

impl Request {
    /// What it does with the sessions when it becomes final.
    #[must_use]
    pub fn marks(&self) -> Marks {
        match &self.sessions {
            Sessions::Trash { at_ms, members } => {
                let mark = |(id, _): &(String, _)| (id.clone(), Some(Mark::new(*at_ms)));
                members.iter().map(mark).collect()
            }
            Sessions::Live { members } => members.iter().map(|id| (id.clone(), None)).collect(),
        }
    }
}

impl HomeLibrary {
    /// Store the marks of these sessions in the ledger. The caller holds the
    /// answer until the main Store has them too.
    pub(in crate::store) async fn mark(
        &self,
        sessions: &[String],
        at_ms: Option<i64>,
    ) -> Result<OwnedMutexGuard<Corrected>> {
        let turn = Arc::clone(&self.corrected).lock_owned().await;
        let mark = at_ms.map(Mark::new);
        let marks = sessions.iter().map(|id| (id.clone(), mark)).collect();
        self.command(Command::Mark { marks }).await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the library has a mark")?;
        Ok(turn)
    }
}

impl Store {
    /// At a start, before anything reads the sessions: end what a killed process
    /// left reserved, and correct the marks of the main Store if the library is
    /// in the ledger. This starts and sends nothing.
    ///
    /// # Errors
    /// When the sides cannot be compared. Then no session of the Trash may be
    /// deleted until the next start.
    pub async fn check_trash_marks(&self) -> Result<()> {
        if let Some(reason) = self.library_lost().await {
            return Err(LibraryUnavailable::new(reason).into());
        }
        self.settle_trash_moves().await?;
        let Some(home) = self.library_home().await? else {
            return Ok(());
        };
        let mut corrected = home.corrected.lock().await;
        let ledger = home.read(read).await?;
        let done = self.correct_trash_marks(&ledger).await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the marks are corrected")?;
        if !done.is_nothing() {
            tracing::warn!(
                only_main = done.only_main,
                only_ledger = done.only_ledger,
                other_time = done.other_time,
                left_live = done.left_live,
                "the main Store and the library were put back from different times; \
                 sessions that only one of them has in the Trash are kept there"
            );
        }
        *corrected = Some(done.ledger);
        Ok(())
    }

    /// Once the Home is open: the ledger gets what [`Self::check_trash_marks`]
    /// has found. Until then each start finds it again.
    ///
    /// # Errors
    /// When either side cannot be read or written.
    pub async fn store_corrected_marks(&self) -> Result<()> {
        let Some(home) = self.library_writer().await? else {
            return Ok(());
        };
        let mut corrected = home.corrected.lock().await;
        let Some(marks) = corrected.as_mut() else {
            return Ok(());
        };
        if !marks.is_empty() {
            // A user can have restored one meanwhile.
            let now = self.trashed_sessions().await?;
            marks.retain(|(id, mark)| now.get(id) == mark.as_ref());
            let command = Command::Mark {
                marks: marks.clone(),
            };
            home.command(command).await?;
            marks.clear();
            #[cfg(any(test, feature = "test-support"))]
            faults::hit("after the library has the corrected marks")?;
        }
        Ok(())
    }
}

//! A move of folders and sessions into the Trash, or out of it, in the Home
//! ledger. `moves` runs these steps.
//!
//! 1. `Record` checks the folders and holds them: no other change until the end.
//! 2. The sessions are reserved in the main Store, all or none.
//! 3. `Decide` moves the folders and places and ends the operation. This commit
//!    decides; the sessions follow it.
//!
//! An operation that is still open at a start was not decided, so it is aborted.
use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{OptionalExtension as _, params};
use serde::{Deserialize, Serialize};

use super::{
    Store,
    folders::{self, Refused, Written},
    rows::LibraryTables,
};
use crate::{
    actor_ledger::{Connection, CoreTx},
    session_folders::{FolderActor, SessionFolders},
    store::reservations::{Decision, Direction, Reservation},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub user: Option<String>,
    pub sees_all: bool,
    /// The folders that the user chose, without those below them.
    pub folders: Vec<String>,
    pub sessions: Sessions,
}

/// Every session that moves. The Hub works them out: owner, cascade and
/// project belong to the sessions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "to", rename_all = "snake_case", deny_unknown_fields)]
pub enum Sessions {
    Trash {
        at_ms: i64,
        /// With the folder each one shows in now, so that a restore finds it.
        members: Vec<(String, Option<String>)>,
    },
    Live {
        members: Vec<String>,
    },
}

impl Request {
    fn holds(&self, session: &str) -> bool {
        match &self.sessions {
            Sessions::Trash { members, .. } => members.iter().any(|(id, _)| id == session),
            Sessions::Live { members } => members.iter().any(|id| id == session),
        }
    }

    pub(super) fn apply(
        &self,
        tree: &mut SessionFolders,
    ) -> Result<Vec<(String, Option<String>)>, String> {
        let actor = FolderActor {
            user_id: self.user.clone(),
            sees_all: self.sees_all,
        };
        Ok(match &self.sessions {
            Sessions::Trash { at_ms, members } => {
                tree.trash(&actor, &self.folders, *at_ms)?;
                // An unfiled session keeps following its project.
                let filed = members.iter().filter(|(_, folder)| folder.is_some());
                tree.pin(&filed.cloned().collect::<Vec<_>>())
            }
            Sessions::Live { members } => {
                tree.restore(&actor, &self.folders)?;
                tree.pin_restored(members)
            }
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Open,
    Final,
    Aborted,
}

impl Phase {
    const fn code(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Final => "final",
            Self::Aborted => "aborted",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Operation {
    pub id: String,
    pub phase: Phase,
    pub request: Request,
}

fn find(db: &Connection, query: &str, value: &str) -> Result<Option<Operation>> {
    let row: Option<(String, String, String)> = db
        .query_row(query, [value], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .optional()?;
    row.map(|(id, phase, request)| {
        let phase = match phase.as_str() {
            "open" => Phase::Open,
            "final" => Phase::Final,
            "aborted" => Phase::Aborted,
            other => bail!("unknown phase of a library operation: {other}"),
        };
        let request = serde_json::from_str(&request).context("unreadable library operation")?;
        Ok(Operation { id, phase, request })
    })
    .transpose()
}

/// # Errors
/// When the ledger cannot be read.
pub fn operation(db: &Connection, id: &str) -> Result<Option<Operation>> {
    find(
        db,
        "SELECT id,phase,request FROM core_library_operations WHERE id=?",
        id,
    )
}

/// The one operation that holds the folders.
///
/// # Errors
/// When the ledger cannot be read.
pub fn open_operation(db: &Connection) -> Result<Option<Operation>> {
    find(
        db,
        "SELECT id,phase,request FROM core_library_operations WHERE phase=?",
        Phase::Open.code(),
    )
}

/// No folder changes while an operation is open.
///
/// # Errors
/// [`Refused`], as the Hub answers it.
pub fn refuse_while_open(open: Option<&Operation>) -> Result<()> {
    match open {
        Some(_) => bail!(Refused(
            "A folder Trash operation is in progress; try again".into()
        )),
        None => Ok(()),
    }
}

/// A session that an operation holds is not deleted meanwhile.
///
/// # Errors
/// [`Refused`], if it is held.
pub fn refuse_held(open: Option<&Operation>, sessions: &[String]) -> Result<()> {
    if let Some(open) = open
        && sessions.iter().any(|session| open.request.holds(session))
    {
        bail!(Refused(
            "Another folder Trash operation is in progress; try again".into()
        ));
    }
    Ok(())
}

/// Whether to store a new operation. False if it is stored already.
///
/// # Errors
/// [`Refused`] with the reason for the user, or when the ID was used for
/// something else.
pub fn record(
    mut tree: SessionFolders,
    stored: Option<&Operation>,
    open: Option<&Operation>,
    request: &Request,
) -> Result<bool> {
    if let Some(stored) = stored {
        ensure!(
            stored.request == *request,
            "this operation ID was used for something else"
        );
        return Ok(false);
    }
    if open.is_some() {
        bail!(Refused(
            "Another folder Trash operation is in progress; try again".into()
        ));
    }
    request.apply(&mut tree).map_err(Refused)?;
    Ok(true)
}

/// What an open operation writes when it becomes final.
///
/// # Errors
/// When the folders refuse it now. They cannot: it held them.
pub fn finish(mut tree: SessionFolders, request: &Request) -> Result<Written> {
    let before = folders::by_owner(&tree);
    let places = request.apply(&mut tree).map_err(Refused)?;
    Ok(match &request.sessions {
        // As today: only the folders in the Trash get a new revision.
        Sessions::Trash { .. } => Written::only_changed(&before, &tree, places),
        Sessions::Live { .. } => Written::changed(&before, &tree, &[], places),
    })
}

/// # Errors
/// When the row cannot be written.
pub fn insert(
    tx: &CoreTx<'_, LibraryTables>,
    id: &str,
    request: &Request,
    now_ms: i64,
) -> Result<()> {
    tx.execute(
        "INSERT INTO core_library_operations VALUES(?,?,?,?,NULL)",
        params![
            id,
            Phase::Open.code(),
            serde_json::to_string(request)?,
            now_ms
        ],
    )?;
    Ok(())
}

/// # Errors
/// When the operation is not open.
pub fn end(tx: &CoreTx<'_, LibraryTables>, id: &str, phase: Phase, now_ms: i64) -> Result<()> {
    let ended = tx.execute(
        "UPDATE core_library_operations SET phase=?,ended_at_ms=? WHERE id=? AND phase='open'",
        params![phase.code(), now_ms, id],
    )?;
    ensure!(ended == 1, "the library operation {id} is not open");
    Ok(())
}

impl Store {
    /// At a start: end what an earlier process left reserved, as the ledger
    /// has decided. Nothing else can decide an operation any more, so one that
    /// is open or unknown there counts as aborted.
    ///
    /// Returns the restores that are final. Their sessions keep their marks
    /// until the Hub has put aside the timers that came due in the Trash.
    ///
    /// # Errors
    /// When the ledger or the Store cannot be read. The sessions then stay
    /// reserved and take no work.
    pub async fn settle_reserved_sessions(
        &self,
        phase: impl Fn(&str) -> Result<Option<Phase>>,
    ) -> Result<Vec<Reservation>> {
        let reserved = self.reserved_sessions().await?;
        let decided = reserved
            .into_iter()
            .map(|held| Ok((phase(&held.operation)?, held)))
            .collect::<Result<Vec<_>>>()?;
        let mut restores = Vec::new();
        for (phase, held) in decided {
            let decision = match (phase, held.direction) {
                (Some(Phase::Final), Direction::Restore) => {
                    restores.push(held);
                    continue;
                }
                (Some(Phase::Final), Direction::Trash) => Decision::Final,
                (Some(Phase::Open | Phase::Aborted) | None, _) => Decision::Aborted,
            };
            self.release_sessions(&held.operation, decision).await?;
        }
        Ok(restores)
    }
}

//! Removing folders in the Home ledger. Nothing uses it yet.
//!
//! 1. `Record` stores which folders go.
//! 2. The caller clears the pinned documents of those folders, elsewhere.
//! 3. `End` removes the folders, if they are still as recorded.
//!
//! An open removal holds up no folder change: whoever is first wins, and `End`
//! leaves a changed folder alone. Only a new pin and a second removal are
//! refused. The attempts are counted in the ledger, so that a clearing that
//! always fails ends the removal, also over restarts. Clearing twice is
//! harmless: the second finds no pin.
use std::collections::BTreeSet;

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{OptionalExtension as _, Row, params};
use serde::{Deserialize, Serialize};

use super::{
    agents,
    folders::{self, Change, Refused, Written},
    purge::{self, Folders},
    rows::LibraryTables,
    trash,
};
use crate::{
    actor_ledger::{Connection, CoreTx},
    session_folders::SessionFolders,
};

/// How often the pins are cleared before the removal is given up.
pub const ATTEMPTS: i64 = 3;

const CHANGED: &str = "The folder was changed meanwhile; refresh and try again";
const PINS: &str =
    "The folder was not deleted because its pinned documents could not be moved; try again";
const BUSY: &str = "A folder Trash operation is in progress; try again";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    /// A live folder. What it holds moves up.
    Remove(Change),
    /// Folders of the Trash, with those below them.
    Purge(Folders),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    Record {
        operation: String,
        request: Request,
    },
    /// Another attempt after a failed or interrupted one, or the end of it.
    Retry {
        operation: String,
        busy: bool,
    },
    End {
        operation: String,
    },
}

impl Step {
    #[must_use]
    pub fn operation(&self) -> &str {
        match self {
            Self::Record { operation, .. }
            | Self::Retry { operation, .. }
            | Self::End { operation } => operation,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    /// Clear the pins of these folders, each with the owner of its pins.
    Clear {
        folders: Vec<(String, String)>,
        attempt: i64,
    },
    /// Empty if no folder could go.
    Removed(Vec<String>),
    /// Nothing was removed, for this reason.
    Kept(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Removal {
    pub id: String,
    phase: String,
    request: Request,
    /// Owner of the pins and ID.
    folders: Vec<(String, String)>,
    pub attempts: i64,
    /// For the user, if it was given up.
    reason: Option<String>,
    pub recorded_at_ms: i64,
}

impl Removal {
    fn answer(&self) -> Answer {
        match self.phase.as_str() {
            "open" => Answer::Clear {
                folders: self.folders.clone(),
                attempt: self.attempts,
            },
            "final" => Answer::Removed(self.folders.iter().map(|(_, id)| id.clone()).collect()),
            _ => Answer::Kept(self.reason.clone().unwrap_or_default()),
        }
    }

    fn is_open(&self) -> bool {
        self.phase == "open"
    }
}

/// What a step needs of the rows.
pub struct Facts {
    tree: SessionFolders,
    /// A move into the Trash or out of it holds the folders.
    busy: bool,
    named: Option<Removal>,
    open: Vec<Removal>,
}

const COLUMNS: &str =
    "SELECT id,phase,request,folders,attempts,reason,recorded_at_ms FROM core_library_removals";

type Stored = (String, String, String, String, i64, Option<String>, i64);

fn stored(row: &Row<'_>) -> rusqlite::Result<Stored> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
    ))
}

fn removal(stored: Stored) -> Result<Removal> {
    let (id, phase, request, folders, attempts, reason, recorded_at_ms) = stored;
    Ok(Removal {
        request: serde_json::from_str(&request).context("unreadable removal of folders")?,
        folders: serde_json::from_str(&folders).context("unreadable folders of a removal")?,
        id,
        phase,
        attempts,
        reason,
        recorded_at_ms,
    })
}

/// The removals that have not ended, oldest first.
///
/// # Errors
/// When the ledger cannot be read.
pub fn open(db: &Connection) -> Result<Vec<Removal>> {
    db.prepare(&format!(
        "{COLUMNS} WHERE phase='open' ORDER BY recorded_at_ms,id"
    ))?
    .query_map([], stored)?
    .map(|row| removal(row?))
    .collect()
}

impl Facts {
    /// # Errors
    /// When the ledger cannot be read.
    pub fn read(db: &Connection, operation: &str) -> Result<Self> {
        let named = db
            .query_row(&format!("{COLUMNS} WHERE id=?"), [operation], stored)
            .optional()?;
        Ok(Self {
            tree: folders::read(db)?.tree()?,
            busy: trash::open_operation(db)?.is_some() || agents::open(db)?.is_some(),
            named: named.map(removal).transpose()?,
            open: open(db)?,
        })
    }
}

/// Whether a pin may be placed into this folder now. Ask it under the lock that
/// the clearing of a removal takes too.
///
/// # Errors
/// When the ledger cannot be read. The pin is then refused.
pub fn accepts(db: &Connection, owner: &str, folder: &str) -> Result<bool> {
    let mut tree = folders::read(db)?.tree()?;
    let live = |tree: &SessionFolders| {
        tree.folders().iter().any(|one| {
            one.id == folder
                && one.trashed_at_ms.is_none()
                && one.owner_user_id.as_deref().unwrap_or("local") == owner
        })
    };
    if !live(&tree) {
        return Ok(false);
    }
    if let Some(moving) = trash::open_operation(db)? {
        moving.request.apply(&mut tree).map_err(Refused)?;
        if !live(&tree) {
            return Ok(false);
        }
    }
    Ok(!holds(&open(db)?, folder))
}

fn holds(open: &[Removal], folder: &str) -> bool {
    let mut held = open.iter().flat_map(|removal| &removal.folders);
    held.any(|(_, id)| id == folder)
}

/// What is removed now, with the rows for it.
fn plan(tree: SessionFolders, request: &Request) -> Result<(Vec<String>, Written)> {
    let before: Vec<String> = tree.folders().iter().map(|one| one.id.clone()).collect();
    Ok(match request {
        Request::Remove(change) => {
            ensure!(change.mutation == "remove", "this change removes no folder");
            let mut after = tree.clone();
            let written = folders::decide(tree, change)?;
            after
                .apply(&change.actor(), &change.mutation, &change.args)
                .map_err(Refused)?;
            let gone = before.into_iter().filter(|id| !after.contains_folder(id));
            (gone.collect(), written)
        }
        Request::Purge(folders) => {
            let removed = purge::folders(tree, folders);
            (removed.folders, removed.written)
        }
    })
}

/// What a step stores.
pub enum Rows {
    New(Box<Removal>),
    Attempt,
    GiveUp(&'static str),
    Remove(Vec<(String, String)>, Box<Written>),
}

/// # Errors
/// [`Refused`] with the reason for the user. The removal then stays as it is.
pub fn decide(facts: Facts, step: &Step, now_ms: i64) -> Result<(Answer, Option<Rows>)> {
    let Facts {
        tree,
        busy,
        named,
        open,
    } = facts;
    if let Step::Record { operation, request } = step {
        return record(tree, busy, named, &open, operation, request, now_ms);
    }
    let mut named = named.context("unknown removal of folders")?;
    if !named.is_open() {
        return Ok((named.answer(), None));
    }
    let give_up = |reason: &'static str| {
        let kept = Answer::Kept(reason.into());
        Ok((kept, Some(Rows::GiveUp(reason))))
    };
    if let Step::Retry { busy, .. } = step {
        if named.attempts >= ATTEMPTS {
            return give_up(if *busy { BUSY } else { PINS });
        }
        named.attempts += 1;
        return Ok((named.answer(), Some(Rows::Attempt)));
    }
    if busy {
        bail!(Refused(BUSY.into()));
    }
    let (removed, written) = match plan(tree, &named.request) {
        Ok(plan) => plan,
        Err(error) if error.is::<Refused>() => return give_up(CHANGED),
        Err(error) => return Err(error),
    };
    // Only of the recorded folders the pins are cleared.
    let recorded: BTreeSet<_> = named.folders.iter().map(|(_, id)| id).collect();
    if removed.is_empty() || !removed.iter().all(|id| recorded.contains(id)) {
        return give_up(CHANGED);
    }
    named.folders.retain(|(_, id)| removed.contains(id));
    let write = Rows::Remove(named.folders, Box::new(written));
    Ok((Answer::Removed(removed), Some(write)))
}

fn record(
    tree: SessionFolders,
    busy: bool,
    named: Option<Removal>,
    open: &[Removal],
    operation: &str,
    request: &Request,
    now_ms: i64,
) -> Result<(Answer, Option<Rows>)> {
    let mut request = request.clone();
    if let Some(named) = named {
        // An exact time was filled in below.
        let same = match (&request, &named.request) {
            (Request::Purge(new), Request::Purge(old)) => new.asks_for(old),
            (new, old) => new == old,
        };
        ensure!(same, "this operation ID was used for something else");
        // One that was given up does not use up its ID, like a refused change.
        if named.phase != "aborted" {
            return Ok((named.answer(), None));
        }
    }
    if busy {
        return match request {
            Request::Remove(_) => bail!(Refused(BUSY.into())),
            // As today: they stay, and the sweep tries again.
            Request::Purge(_) => Ok((Answer::Removed(Vec::new()), None)),
        };
    }
    if let Request::Purge(folders) = &mut request {
        // Later only the folder as it is now may go.
        for (id, at) in &mut folders.folders {
            let trashed = tree.folders().iter().find(|one| one.id == *id);
            *at = at.or_else(|| trashed.and_then(|one| one.trashed_at_ms));
        }
    }
    let owners = tree.clone();
    let (removed, _) = plan(tree, &request)?;
    if removed.is_empty() {
        return Ok((Answer::Removed(removed), None));
    }
    if removed.iter().any(|id| holds(open, id)) {
        bail!(Refused(
            "Folder is being deleted permanently; try again".into()
        ));
    }
    let leaving = owners
        .folders()
        .iter()
        .filter(|one| removed.contains(&one.id));
    let removal = Removal {
        id: operation.into(),
        phase: "open".into(),
        request,
        folders: leaving
            .map(|one| {
                let owner = one.owner_user_id.as_deref().unwrap_or("local");
                (owner.to_owned(), one.id.clone())
            })
            .collect(),
        attempts: 1,
        reason: None,
        recorded_at_ms: now_ms,
    };
    Ok((removal.answer(), Some(Rows::New(Box::new(removal)))))
}

/// # Errors
/// When a row cannot be written.
pub fn write(
    tx: &CoreTx<'_, LibraryTables>,
    operation: &str,
    change: &Rows,
    now_ms: i64,
) -> Result<()> {
    let written = match change {
        Rows::New(removal) => tx.execute(
            "INSERT INTO core_library_removals VALUES(?,'open',?,?,?,NULL,?,NULL)
             ON CONFLICT(id) DO UPDATE SET phase='open',request=excluded.request,
                 folders=excluded.folders,attempts=excluded.attempts,reason=NULL,
                 recorded_at_ms=excluded.recorded_at_ms,ended_at_ms=NULL
             WHERE phase='aborted'",
            params![
                removal.id,
                serde_json::to_string(&removal.request)?,
                serde_json::to_string(&removal.folders)?,
                removal.attempts,
                now_ms
            ],
        ),
        Rows::Attempt => tx.execute(
            "UPDATE core_library_removals SET attempts=attempts+1 WHERE id=? AND phase='open'",
            [operation],
        ),
        Rows::GiveUp(reason) => tx.execute(
            "UPDATE core_library_removals SET phase='aborted',reason=?,ended_at_ms=?
             WHERE id=? AND phase='open'",
            params![reason, now_ms, operation],
        ),
        Rows::Remove(removed, written) => {
            folders::write(tx, written, now_ms)?;
            for (_, id) in removed {
                // Places of sessions that no longer exist.
                tx.execute("DELETE FROM core_library_places WHERE folder=?", [id])?;
            }
            tx.execute(
                "UPDATE core_library_removals SET phase='final',folders=?,ended_at_ms=?
                 WHERE id=? AND phase='open'",
                params![serde_json::to_string(removed)?, now_ms, operation],
            )
        }
    }?;
    ensure!(written == 1, "the removal {operation} is not open");
    Ok(())
}

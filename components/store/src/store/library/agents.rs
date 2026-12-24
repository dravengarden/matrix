//! The folders of an Agent that is replaced or archived. The Agent is decided in
//! the main Store, the folders follow in the Home ledger. Nothing uses it yet.
//!
//! 1. `Hold` records the operation and answers which folders use the Agent. No
//!    folder changes until the end.
//! 2. The caller decides the Agent with that list, in the main Store.
//! 3. `Finish` gives the chosen folders the new Agent and ends the operation, in
//!    one commit. Without a receipt it only ends.
//!
//! It never finishes while step 1 or 2 may still run: the caller keeps those
//! apart in its process, and asks for the receipt under the lock that step 2
//! takes.
use std::collections::BTreeMap;

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{OptionalExtension as _, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{folders::Refused, rows::LibraryTables, trash};
use crate::{
    actor_ledger::{Connection, CoreTx},
    store::agents::replacement::Folders,
};

/// What holds the folders.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "to", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    /// Give these folders, each at this revision, another Agent.
    Replace { source: String, folders: Folders },
    /// Only as long as nothing uses it.
    Archive { agent: String },
}

impl Request {
    /// The Agent that is replaced or archived.
    #[must_use]
    pub fn agent(&self) -> &str {
        match self {
            Self::Replace { source: agent, .. } | Self::Archive { agent } => agent,
        }
    }
}

/// The decision of the main Store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub digest: String,
    pub agent: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    Hold {
        owner: String,
        operation: String,
        /// Of the request of the user.
        digest: String,
        request: Request,
    },
    Finish {
        owner: String,
        operation: String,
        receipt: Option<Receipt>,
    },
    /// Give a folder of an earlier release its Agent, if it names none.
    Translate {
        owner: String,
        folder: String,
        agent: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    /// The folders that use the Agent; to archive it, also those in the Trash.
    Held(Folders),
    /// The chosen folders have the new Agent, now or since an earlier step.
    Applied,
    /// It ended and changed no folder.
    Released,
    /// The operation ID stands for something else, or a chosen folder does not
    /// use the Agent at this revision.
    Conflict,
    Translated(bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hold {
    pub owner: String,
    pub operation: String,
    phase: String,
    digest: String,
    pub request: Request,
}

const COLUMNS: &str = "SELECT owner,operation,phase,digest,request FROM core_library_agent_changes";

type Stored = (String, String, String, String, String);

fn stored(row: &rusqlite::Row<'_>) -> rusqlite::Result<Stored> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
    ))
}

fn hold((owner, operation, phase, digest, request): Stored) -> Result<Hold> {
    Ok(Hold {
        request: serde_json::from_str(&request).context("unreadable change of an Agent")?,
        owner,
        operation,
        phase,
        digest,
    })
}

fn named(db: &Connection, owner: &str, operation: &str) -> Result<Option<Hold>> {
    let row = db
        .query_row(
            &format!("{COLUMNS} WHERE owner=? AND operation=?"),
            [owner, operation],
            stored,
        )
        .optional()?;
    row.map(hold).transpose()
}

/// The one that holds the folders.
///
/// # Errors
/// When the ledger cannot be read.
pub fn open(db: &Connection) -> Result<Option<Hold>> {
    let row = db
        .query_row(&format!("{COLUMNS} WHERE phase='open'"), [], stored)
        .optional()?;
    row.map(hold).transpose()
}

/// No folder changes while an Agent is replaced or archived.
///
/// # Errors
/// [`Refused`], as the Hub answers it.
pub fn refuse_while_held(db: &Connection) -> Result<()> {
    if open(db)?.is_some() {
        bail!(Refused(
            "Another folder Trash operation is in progress; try again".into()
        ));
    }
    Ok(())
}

/// The folders of an owner whose defaults name this Agent.
///
/// # Errors
/// When the ledger cannot be read.
pub fn using(db: &Connection, owner: &str, agent: &str, trashed: bool) -> Result<Folders> {
    let mut query = db.prepare(
        "SELECT id,revision,defaults FROM core_library_folders
         WHERE owner=? AND (? OR trashed_at_ms IS NULL)",
    )?;
    let rows = query.query_map(params![owner, trashed], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    })?;
    let mut found = Folders::new();
    for row in rows {
        let (id, revision, defaults): (String, i64, String) = row?;
        if serde_json::from_str::<Value>(&defaults)?["default_agent_id"] == agent {
            found.insert(id, revision);
        }
    }
    Ok(found)
}

/// What a step needs of the rows.
pub struct Facts {
    named: Option<Hold>,
    /// Something else holds the folders.
    busy: bool,
    using: Folders,
    /// The defaults that this step would change, by folder.
    defaults: BTreeMap<String, Option<(i64, String)>>,
}

impl Facts {
    /// # Errors
    /// When the ledger cannot be read.
    pub fn read(db: &Connection, step: &Step) -> Result<Self> {
        let of = |owner: &str, id: &str| {
            db.query_row(
                "SELECT revision,defaults FROM core_library_folders WHERE owner=? AND id=?",
                [owner, id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
        };
        let mut facts = Self {
            named: None,
            busy: trash::open_operation(db)?.is_some(),
            using: Folders::new(),
            defaults: BTreeMap::new(),
        };
        let other = |owner: &str, operation: &str| {
            let open = open(db)?;
            Ok::<_, anyhow::Error>(
                open.is_some_and(|open| (open.owner != owner) || (open.operation != operation)),
            )
        };
        match step {
            Step::Hold {
                owner,
                operation,
                request,
                ..
            } => {
                facts.named = named(db, owner, operation)?;
                facts.busy |= other(owner, operation)?;
                facts.using = match request {
                    Request::Replace { source, .. } => using(db, owner, source, false)?,
                    Request::Archive { agent } => using(db, owner, agent, true)?,
                };
            }
            Step::Finish {
                owner, operation, ..
            } => {
                facts.named = named(db, owner, operation)?;
                if let Some(Request::Replace { folders, .. }) =
                    facts.named.as_ref().map(|named| &named.request)
                {
                    for id in folders.keys() {
                        facts.defaults.insert(id.clone(), of(owner, id)?);
                    }
                }
            }
            Step::Translate { owner, folder, .. } => {
                facts.busy |= open(db)?.is_some();
                facts.defaults.insert(folder.clone(), of(owner, folder)?);
            }
        }
        Ok(facts)
    }
}

/// What a step stores.
pub enum Rows {
    Hold,
    /// The defaults of these folders, and how the operation ends.
    End {
        phase: &'static str,
        folders: Vec<(String, i64, String)>,
    },
    Defaults(String, i64, String),
}

/// # Errors
/// [`Refused`] while something else holds the folders. The caller can try again.
pub fn decide(facts: Facts, step: &Step) -> Result<(Answer, Option<Rows>)> {
    match step {
        Step::Hold {
            digest, request, ..
        } => {
            if let Some(named) = facts.named {
                let same = named.digest == *digest && named.request == *request;
                match named.phase.as_str() {
                    // A repeat: the folders have not changed since.
                    "open" if same => return Ok((Answer::Held(facts.using), None)),
                    // One that changed nothing does not use up its ID. The main
                    // Store has no receipt of it either.
                    "ended" => {}
                    // If it was applied, its receipt answers before this step.
                    _ => return Ok((Answer::Conflict, None)),
                }
            }
            if facts.busy {
                bail!(Refused(
                    "Another folder Trash operation is in progress; try again".into()
                ));
            }
            // The main Store does not see the chosen folders of the request.
            if let Request::Replace { folders, .. } = request
                && folders
                    .iter()
                    .any(|(id, revision)| facts.using.get(id) != Some(revision))
            {
                return Ok((Answer::Conflict, None));
            }
            Ok((Answer::Held(facts.using), Some(Rows::Hold)))
        }
        Step::Finish { receipt, .. } => finish(facts, receipt.as_ref()),
        Step::Translate { folder, agent, .. } => {
            let mut defaults = facts.defaults;
            let (revision, text) = defaults
                .remove(folder)
                .flatten()
                .context("unknown folder")?;
            let mut fields: serde_json::Map<String, Value> = serde_json::from_str(&text)?;
            if fields.contains_key("default_agent_id") {
                return Ok((Answer::Translated(false), None));
            }
            if facts.busy {
                bail!(Refused(
                    "Another folder Trash operation is in progress; try again".into()
                ));
            }
            fields.insert("default_agent_id".into(), agent.as_str().into());
            let rows = Rows::Defaults(folder.clone(), revision, serde_json::to_string(&fields)?);
            Ok((Answer::Translated(true), Some(rows)))
        }
    }
}

fn finish(facts: Facts, receipt: Option<&Receipt>) -> Result<(Answer, Option<Rows>)> {
    let named = facts.named.context("unknown change of an Agent")?;
    let (Request::Replace { folders, .. }, Some(receipt)) = (&named.request, receipt) else {
        return Ok(match named.phase.as_str() {
            "open" => (Answer::Released, Some(ended(Vec::new()))),
            "final" => (Answer::Applied, None),
            _ => (Answer::Released, None),
        });
    };
    if named.digest != receipt.digest {
        let end = (named.phase == "open").then(|| ended(Vec::new()));
        return Ok((Answer::Conflict, end));
    }
    match named.phase.as_str() {
        "open" => {}
        "final" => return Ok((Answer::Applied, None)),
        _ => bail!("a replacement of an Agent was ended before it was decided"),
    }
    let mut changed = Vec::new();
    let mut defaults = facts.defaults;
    for (id, held) in folders {
        // The Agent is decided, so an error here would hold all folders for
        // ever. As when the catalog is repaired, a later change stays.
        let found = defaults.remove(id).flatten();
        let Some((revision, text)) = found.filter(|(revision, _)| revision == held) else {
            tracing::error!(folder = id, "a held folder has changed and keeps its Agent");
            continue;
        };
        let mut fields: Value = serde_json::from_str(&text)?;
        fields["default_agent_id"] = json!(receipt.agent);
        fields["_agent_epoch"] = json!(receipt.agent);
        changed.push((id.clone(), revision, fields.to_string()));
    }
    let rows = Rows::End {
        phase: "final",
        folders: changed,
    };
    Ok((Answer::Applied, Some(rows)))
}

const fn ended(folders: Vec<(String, i64, String)>) -> Rows {
    Rows::End {
        phase: "ended",
        folders,
    }
}

/// Like the statements of the main Store, whose trigger raises the revision:
/// the time of the folder stays.
fn set_defaults(
    tx: &CoreTx<'_, LibraryTables>,
    (id, revision, defaults): &(String, i64, String),
) -> Result<()> {
    let written = tx.execute(
        "UPDATE core_library_folders SET defaults=?,revision=revision+1 WHERE id=? AND revision=?",
        params![defaults, id, revision],
    )?;
    ensure!(written == 1, "a folder has changed meanwhile");
    Ok(())
}

/// # Errors
/// When a row cannot be written.
pub fn write(tx: &CoreTx<'_, LibraryTables>, step: &Step, rows: &Rows, now_ms: i64) -> Result<()> {
    match (step, rows) {
        (
            Step::Hold {
                owner,
                operation,
                digest,
                request,
            },
            Rows::Hold,
        ) => {
            let written = tx.execute(
                "INSERT INTO core_library_agent_changes VALUES(?,?,'open',?,?,?,NULL)
                 ON CONFLICT(owner,operation) DO UPDATE SET phase='open',digest=excluded.digest,
                     request=excluded.request,recorded_at_ms=excluded.recorded_at_ms,
                     ended_at_ms=NULL
                 WHERE phase='ended'",
                params![
                    owner,
                    operation,
                    digest,
                    serde_json::to_string(request)?,
                    now_ms
                ],
            )?;
            ensure!(written == 1, "this operation has not ended");
        }
        (
            Step::Finish {
                owner, operation, ..
            },
            Rows::End { phase, folders },
        ) => {
            for folder in folders {
                set_defaults(tx, folder)?;
            }
            let written = tx.execute(
                "UPDATE core_library_agent_changes SET phase=?,ended_at_ms=?
                 WHERE owner=? AND operation=? AND phase='open'",
                params![phase, now_ms, owner, operation],
            )?;
            ensure!(written == 1, "this operation is not open");
        }
        (Step::Translate { .. }, Rows::Defaults(id, revision, defaults)) => {
            set_defaults(tx, &(id.clone(), *revision, defaults.clone()))?;
        }
        _ => bail!("these are the rows of another step"),
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn a_folder_that_differs_never_keeps_the_hold() {
    let folders = Folders::from([("gone".into(), 1), ("later".into(), 2), ("same".into(), 3)]);
    let facts = Facts {
        named: Some(Hold {
            owner: "a".into(),
            operation: "op".into(),
            phase: "open".into(),
            digest: "digest".into(),
            request: Request::Replace {
                source: "old".into(),
                folders,
            },
        }),
        busy: false,
        using: Folders::new(),
        defaults: BTreeMap::from([
            ("gone".into(), None),
            ("later".into(), Some((4, "{}".into()))),
            ("same".into(), Some((3, "{}".into()))),
        ]),
    };
    let receipt = Receipt {
        digest: "digest".into(),
        agent: "new".into(),
    };
    let (answer, rows) = finish(facts, Some(&receipt)).unwrap();
    assert_eq!(answer, Answer::Applied);
    let Some(Rows::End { phase, folders }) = rows else {
        panic!("it stays open");
    };
    assert_eq!(phase, "final");
    let ids: Vec<_> = folders.iter().map(|(id, ..)| id.as_str()).collect();
    assert_eq!(ids, ["same"]);
}

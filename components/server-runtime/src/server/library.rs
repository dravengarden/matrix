//! The `library` actor, one per Home. For now it keeps the two orders of the
//! sidebar once they are in the Home ledger; the Hub still decides them.
use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    sync::{Arc, Weak},
    time::Duration,
};

use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use super::actor_commands::Source;
use super::home_admission_http::HomeAdmissionHttpService;
use crate::actor_ledger::{Connection, CoreTx};
use crate::actor_runtime::{ActorCall, ActorInput, CoreRows, Decision, RustActor};
use crate::core::Hub;
use crate::session_folders::SessionFolders;
use crate::store::Store;
use crate::store::library::{
    LibraryCommands, agents,
    documents::{self, Began, Beside, Draft, Transfer, draft_folders},
    folder_only::{self, Moved, Receipt},
    folders, marks, purge, removal,
    rows::{self, Command, LibraryTables, Reply},
    trash::{self, Operation, Phase},
};

pub mod actor_moves;
pub mod moves;
pub mod removals;
pub mod sessions;
pub mod transfers;

const LIBRARY: &str = "library";

/// The lists are rows, because one can be larger than a state may be.
#[derive(Default, Serialize, Deserialize)]
pub struct Library {
    /// Committed changes since the move.
    writes: u64,
}

/// What a command needs of the rows.
pub enum Facts {
    None,
    /// The list that the command replaces.
    Order(Option<String>),
    /// Only the operation that holds the folders.
    Open(Option<Box<Operation>>),
    Folders {
        tree: SessionFolders,
        /// The operation that the command names.
        named: Option<Box<Operation>>,
        /// The one that holds the folders.
        open: Option<Box<Operation>>,
    },
    PurgeDrafts {
        tree: SessionFolders,
        found: BTreeMap<String, purge::Found>,
        open: Option<Box<Operation>>,
    },
    FolderOnly {
        tree: SessionFolders,
        /// The drafts outside the Trash.
        live: Moved,
        stored: Option<Box<Receipt>>,
        open: Option<Box<Operation>>,
    },
    Removal(Box<removal::Facts>),
    Agent(Box<agents::Facts>),
    Draft {
        draft: Arc<Draft>,
        facts: Box<documents::Facts>,
        open: Option<Box<Operation>>,
    },
    DraftFolders {
        import: Box<draft_folders::Import>,
        open: Option<Box<Operation>>,
    },
    /// The answer, and what to store for it.
    Archive {
        draft: Arc<Draft>,
        began: Began,
        new: Option<Box<(documents::Changed, Transfer)>>,
    },
    Restore {
        began: Began,
        new: Option<Box<Transfer>>,
    },
    Transfer {
        open: Option<Box<Transfer>>,
        /// Whether the operation has moved its draft.
        moved: bool,
    },
}

/// Only this actor writes the rows, and a turn commits only on the state it
/// has read. So the facts still hold.
fn write(rows: impl FnOnce(&CoreTx<'_, LibraryTables>) -> Result<()> + Send + 'static) -> CoreRows {
    Box::new(move |home, _| home.core::<LibraryTables, _>(rows))
}

/// What one commit does with the Trash, or one step of a removal. No rows
/// if there is nothing to do.
fn single_commit(command: Command, facts: Facts, now: i64) -> Result<(Reply, Option<CoreRows>)> {
    let only_folder = |done: folder_only::Done, undone| {
        let reply = Reply::FolderOnly {
            receipt: Box::new(done.receipt.clone()),
            drafts: done.moved.clone(),
        };
        let rows = write(move |tx| folder_only::write(tx, &done, undone, now));
        (reply, Some(rows))
    };
    let delete = |owner: String, drafts: purge::Drafts| {
        let reply = Reply::PurgedDrafts(drafts.purged.clone());
        let rows = (!drafts.is_empty())
            .then(|| write(move |tx| purge::delete_drafts(tx, &owner, &drafts, now)));
        (reply, rows)
    };
    Ok(match (command, facts) {
        (
            Command::TrashFolderOnly(request),
            Facts::FolderOnly {
                tree,
                live,
                stored,
                open,
            },
        ) => {
            trash::refuse_while_open(open.as_deref())?;
            let done = folder_only::trash(tree, live, stored.as_deref(), &request)?;
            only_folder(done, false)
        }
        (
            Command::UndoFolderOnly(undo),
            Facts::FolderOnly {
                tree,
                live,
                stored,
                open,
            },
        ) => {
            trash::refuse_while_open(open.as_deref())?;
            let stored = stored.map(|stored| *stored);
            only_folder(folder_only::undo(tree, live, stored, &undo, now)?, true)
        }
        (Command::PurgeDrafts { owner, targets }, Facts::PurgeDrafts { tree, found, open }) => {
            let drafts = purge::drafts(&tree, &owner, &found, &targets)?;
            if drafts.by_folder {
                // The operation may bring that folder back.
                trash::refuse_while_open(open.as_deref())?;
            }
            delete(owner, drafts)
        }
        (
            Command::PurgeExpiredDraft {
                owner,
                document,
                trashed_at_ms,
            },
            Facts::PurgeDrafts { found, .. },
        ) => delete(owner, purge::expired(&found, &document, trashed_at_ms)),
        (Command::ImportDraftFolders, Facts::DraftFolders { import, open }) => {
            let reply = Reply::DraftFolders(import.folders());
            if import.is_empty() {
                return Ok((reply, None));
            }
            trash::refuse_while_open(open.as_deref())?;
            let rows = write(move |tx| draft_folders::write(tx, &import, now));
            (reply, Some(rows))
        }
        (Command::Removal(step), Facts::Removal(facts)) => {
            let (answer, change) = removal::decide(*facts, &step, now)?;
            let rows = change
                .map(|change| write(move |tx| removal::write(tx, step.operation(), &change, now)));
            (Reply::Removal(answer), rows)
        }
        (Command::Agent(step), Facts::Agent(facts)) => {
            let (answer, rows) = agents::decide(*facts, &step)?;
            let rows = rows.map(|rows| write(move |tx| agents::write(tx, &step, &rows, now)));
            (Reply::Agent(answer), rows)
        }
        _ => bail!("the library read something else"),
    })
}

/// With the texts of the drafts that commands change.
#[derive(Default)]
pub struct LibraryActor(pub Beside);

impl RustActor for LibraryActor {
    const COMPONENT: &'static str = LIBRARY;
    const PREFIX: &'static str = LIBRARY;
    type State = Library;
    type Command = Command;
    type Facts = Facts;
    type Reply = Reply;

    fn facts(
        &self,
        db: &Connection,
        call: ActorCall<'_>,
        input: &ActorInput<Command>,
    ) -> Result<Facts> {
        // A move of folders waits for the end of a change of an Agent.
        if let ActorInput::Command(
            Command::Folders(_)
            | Command::Put { .. }
            | Command::Record { .. }
            | Command::TrashFolderOnly(_)
            | Command::UndoFolderOnly(_),
        ) = input
        {
            agents::refuse_while_held(db)?;
        }
        Ok(match input {
            ActorInput::Command(Command::SetOrder { key, .. }) => {
                Facts::Order(rows::order(db, key)?)
            }
            ActorInput::Command(Command::Draft(named)) => {
                let draft = self.0.get(named)?;
                Facts::Draft {
                    facts: Box::new(documents::Facts::read(db, &draft)?),
                    draft,
                    open: trash::open_operation(db)?.map(Box::new),
                }
            }
            ActorInput::Command(Command::ArchiveDraft {
                transfer,
                draft,
                session,
                row_key,
            }) => {
                let draft = self.0.get(draft)?;
                let facts = documents::Facts::read(db, &draft)?;
                let now = call.now_ms;
                let (began, new) =
                    documents::begin_archive(db, facts, &draft, transfer, session, row_key, now)?;
                Facts::Archive {
                    draft,
                    began,
                    new: new.map(Box::new),
                }
            }
            ActorInput::Command(Command::RestoreDraft { transfer, restore }) => {
                let (began, new) = documents::begin_restore(db, transfer, restore)?;
                Facts::Restore {
                    began,
                    new: new.map(Box::new),
                }
            }
            ActorInput::Command(Command::EndTransfer {
                transfer,
                owner,
                operation,
                ..
            }) => {
                let open = documents::open_transfer(db, owner, operation)?;
                Facts::Transfer {
                    moved: open.is_none() && documents::transferred(db, owner, operation)?,
                    open: open.filter(|open| open.id == *transfer).map(Box::new),
                }
            }
            ActorInput::Command(
                Command::TrashFolderOnly(folder_only::Request { receipt, .. })
                | Command::UndoFolderOnly(folder_only::Undo { receipt, .. }),
            ) => Facts::FolderOnly {
                tree: folders::read(db)?.tree()?,
                live: documents::live_heads(db)?,
                stored: folder_only::receipt(db, receipt)?.map(Box::new),
                open: trash::open_operation(db)?.map(Box::new),
            },
            ActorInput::Command(Command::ImportDraftFolders) => Facts::DraftFolders {
                import: Box::new(draft_folders::plan(db)?),
                open: trash::open_operation(db)?.map(Box::new),
            },
            ActorInput::Command(Command::PurgeDrafts { owner, targets }) => Facts::PurgeDrafts {
                tree: folders::read(db)?.tree()?,
                found: purge::find(db, owner, targets.iter().map(|target| target.id.as_str()))?,
                open: trash::open_operation(db)?.map(Box::new),
            },
            ActorInput::Command(Command::PurgeExpiredDraft {
                owner, document, ..
            }) => Facts::PurgeDrafts {
                tree: SessionFolders::default(),
                found: purge::find(db, owner, [document.as_str()])?,
                open: None,
            },
            ActorInput::Command(Command::Removal(step)) => {
                Facts::Removal(Box::new(removal::Facts::read(db, step.operation())?))
            }
            ActorInput::Command(Command::Agent(step)) => {
                Facts::Agent(Box::new(agents::Facts::read(db, step)?))
            }
            ActorInput::Command(Command::Mark { .. } | Command::Forget { .. }) => {
                Facts::Open(trash::open_operation(db)?.map(Box::new))
            }
            ActorInput::Command(command) => Facts::Folders {
                tree: folders::read(db)?.tree()?,
                named: match command {
                    Command::Record { operation, .. } | Command::Decide { operation, .. } => {
                        trash::operation(db, operation)?
                    }
                    _ => None,
                }
                .map(Box::new),
                open: trash::open_operation(db)?.map(Box::new),
            },
            ActorInput::Delivered(_) => Facts::None,
        })
    }

    fn apply(
        &self,
        call: ActorCall<'_>,
        state: Option<Library>,
        input: ActorInput<Command>,
        facts: Facts,
    ) -> Result<Decision<Library, Reply>> {
        ensure!(call.actor == LIBRARY, "a Home has one library");
        let ActorInput::Command(command) = input else {
            bail!("the library takes no messages");
        };
        let library = Library {
            writes: state.unwrap_or_default().writes + 1,
        };
        let mut decision = Decision::change(library, Reply::Stored);
        let now = call.now_ms;
        decision.rows = Some(match (command, facts) {
            (Command::SetOrder { key, keys }, Facts::Order(stored)) => {
                let value = serde_json::to_string(&keys)?;
                if stored.as_ref() == Some(&value) {
                    return Ok(Decision::keep(Reply::Unchanged));
                }
                write(move |tx| rows::set_order(tx, &key, &value))
            }
            (Command::Folders(change), Facts::Folders { tree, open, .. }) => {
                ensure!(
                    change.mutation != "remove",
                    "a removal of a folder is recorded first"
                );
                trash::refuse_while_open(open.as_deref())?;
                let written = folders::decide(tree, &change)?;
                write(move |tx| folders::write(tx, &written, now))
            }
            (Command::Put { owners, places }, Facts::Folders { open, .. }) => {
                trash::refuse_while_open(open.as_deref())?;
                let written = folders::Written::decided(owners, places);
                write(move |tx| folders::write(tx, &written, now))
            }
            (Command::Mark { marks }, Facts::Open(open)) => {
                let sessions: Vec<_> = marks.iter().map(|(id, _)| id.clone()).collect();
                trash::refuse_held(open.as_deref(), &sessions)?;
                write(move |tx| marks::write(tx, &marks))
            }
            (Command::Forget { sessions }, Facts::Open(open)) => {
                trash::refuse_held(open.as_deref(), &sessions)?;
                write(move |tx| {
                    for session in &sessions {
                        folders::forget(tx, session)?;
                    }
                    let gone = sessions.into_iter().map(|session| (session, None));
                    marks::write(tx, &gone.collect())
                })
            }
            (Command::Record { operation, request }, Facts::Folders { tree, named, open }) => {
                if !trash::record(tree, named.as_deref(), open.as_deref(), &request)? {
                    return Ok(Decision::keep(Reply::Unchanged));
                }
                write(move |tx| trash::insert(tx, &operation, &request, now))
            }
            (Command::Decide { operation, commit }, Facts::Folders { tree, named, .. }) => {
                let Some(named) = named else {
                    // Its record failed: there is nothing to give up.
                    ensure!(!commit, "unknown library operation");
                    return Ok(Decision::keep(Reply::Aborted));
                };
                match named.phase {
                    Phase::Open => {}
                    Phase::Final => return Ok(Decision::keep(Reply::Final)),
                    Phase::Aborted => return Ok(Decision::keep(Reply::Aborted)),
                }
                let written = commit
                    .then(|| trash::finish(tree, &named.request))
                    .transpose()?;
                let phase = if commit { Phase::Final } else { Phase::Aborted };
                decision.reply = if commit { Reply::Final } else { Reply::Aborted };
                let request = named.request;
                write(move |tx| {
                    if let Some(written) = &written {
                        folders::write(tx, written, now)?;
                        marks::write(tx, &request.marks())?;
                    }
                    trash::end(tx, &operation, phase, now)
                })
            }
            (
                command @ (Command::TrashFolderOnly(_)
                | Command::UndoFolderOnly(_)
                | Command::PurgeDrafts { .. }
                | Command::PurgeExpiredDraft { .. }
                | Command::ImportDraftFolders
                | Command::Removal(_)
                | Command::Agent(_)),
                facts,
            ) => {
                let (reply, rows) = single_commit(command, facts, now)?;
                let Some(rows) = rows else {
                    return Ok(Decision::keep(reply));
                };
                decision.reply = reply;
                rows
            }
            (Command::Draft(_), Facts::Draft { draft, facts, open }) => {
                let (result, changed) = documents::decide(*facts, &draft, now)?;
                let folder = changed.as_ref().and_then(documents::Changed::new_folder);
                if folder.is_some() {
                    trash::refuse_while_open(open.as_deref())?;
                }
                decision.reply = Reply::Draft {
                    result: Box::new(result),
                    folder: folder.cloned().map(Box::new),
                };
                let Some(changed) = changed else {
                    return Ok(Decision::keep(decision.reply));
                };
                write(move |tx| documents::write(tx, &draft, &changed, now))
            }
            (Command::ArchiveDraft { .. }, Facts::Archive { draft, began, new }) => {
                let Some(new) = new else {
                    return Ok(Decision::keep(Reply::Transfer(began)));
                };
                decision.reply = Reply::Transfer(began);
                write(move |tx| {
                    let (changed, transfer) = *new;
                    documents::write(tx, &draft, &changed, now)?;
                    documents::begin(tx, &transfer, now)
                })
            }
            (Command::RestoreDraft { .. }, Facts::Restore { began, new }) => {
                let Some(new) = new else {
                    return Ok(Decision::keep(Reply::Transfer(began)));
                };
                decision.reply = Reply::Transfer(began);
                write(move |tx| documents::begin(tx, &new, now))
            }
            (Command::EndTransfer { commit, .. }, Facts::Transfer { open, moved }) => {
                let ended = |moved| if moved { Reply::Final } else { Reply::Aborted };
                let Some(open) = open else {
                    return Ok(Decision::keep(ended(moved)));
                };
                decision.reply = ended(commit);
                write(move |tx| documents::end(tx, &open, commit, now))
            }
            _ => bail!("the library read something else"),
        });
        Ok(decision)
    }
}

/// The library of an open Home. Its owner decides when it closes.
struct Commands(Weak<HomeAdmissionHttpService>);

impl LibraryCommands for Commands {
    fn command(&self, command: Command) -> Pin<Box<dyn Future<Output = Result<Reply>> + Send>> {
        let home = self.0.upgrade();
        Box::pin(async move {
            let home = home.context("the Home has closed")?;
            // Each attempt is new for the ledger: a whole list replaces the
            // last one, so repeating it changes nothing.
            let op_id = format!("library-{:032x}", rand::random::<u128>());
            let command = serde_json::to_value(command)?;
            let turn = home.command(LIBRARY, LIBRARY, &op_id, command).await?;
            Ok(serde_json::from_value(
                turn.reply.context("the library gave no answer")?,
            )?)
        })
    }

    fn drafts(&self) -> Option<documents::Beside> {
        self.0.upgrade().map(|home| home.drafts.clone())
    }

    fn closed(&self) -> bool {
        self.0.strong_count() == 0
    }
}

pub fn commands(home: &Arc<HomeAdmissionHttpService>) -> Arc<dyn LibraryCommands> {
    Arc::new(Commands(Arc::downgrade(home)))
}

/// Connect the Store to the library. After a failure, orders are written where
/// they are, or stay pending; nothing is guessed.
pub async fn start(store: Option<&Store>, home: &Arc<HomeAdmissionHttpService>, hub: &Hub) {
    let (Some(store), Some(ledger)) = (store, home.ledger().await) else {
        return;
    };
    if let Err(error) = store.connect_library(&ledger, commands(home)).await {
        tracing::error!(
            error = format!("{error:#}"),
            "the sidebar orders are not connected to the Home"
        );
    }
    if let Err(error) = store.resume_agent_changes().await {
        tracing::error!(
            error = format!("{error:#}"),
            "a change of an Agent still holds the folders"
        );
    }
    if let Err(error) = store.give_up_trash_move().await {
        tracing::error!(
            error = format!("{error:#}"),
            "a move into the Trash still holds the folders"
        );
    }
    if let Err(error) = store.store_corrected_marks().await {
        tracing::error!(
            error = format!("{error:#}"),
            "the library gets the corrected Trash marks at the next start"
        );
    }
    if !matches!(store.library_writer().await, Ok(Some(_))) {
        return;
    }
    // Before anybody deletes a draft for ever. No actor is there yet, so their
    // sessions wait for `settle_transfers` after they are.
    settle_transfers(store, home, hub, &Source::default()).await;
    match commands(home).command(Command::ImportDraftFolders).await {
        Ok(Reply::DraftFolders(folders)) => {
            for folder in folders {
                hub.adopt_imported_draft_folder(folder);
            }
        }
        Ok(_) => tracing::error!("the library answered something else"),
        Err(error) => tracing::error!(
            error = format!("{error:#}"),
            "old draft folders wait for the next start"
        ),
    }
}

/// The library follows the answers that sessions gave to an earlier process.
pub async fn settle_transfers(
    store: &Store,
    home: &Arc<HomeAdmissionHttpService>,
    hub: &Hub,
    actors: &Source,
) {
    if !matches!(store.library_writer().await, Ok(Some(_))) {
        return;
    }
    let sessions = sessions::Sessions { hub, store, actors };
    if let Err(error) = sessions.settle(home).await {
        tracing::error!(
            error = format!("{error:#}"),
            "drafts stay on their way until the next start"
        );
    }
}

/// Before the Home closes: hand it the orders, folders and places that still
/// wait in the write queue. The queue itself is emptied only afterwards.
pub async fn settle(store: Option<&Store>, hub: &Hub) {
    let Some(store) = store else {
        return;
    };
    let contents = matches!(store.library_home().await, Ok(Some(_)));
    if !contents && !store.library_is_home().await {
        return;
    }
    if let Some(barrier) = hub.store_barrier_for::<&str>(&[]) {
        let _ = tokio::time::timeout(Duration::from_secs(5), barrier).await;
    }
    if !store.settle_library().await {
        tracing::warn!("the last sidebar order was not stored");
    }
}

#[cfg(test)]
pub(super) mod tests;

//! Drafts that the library moves between the Trash and a session that is still
//! in the Hub. The Session actor follows the same rule
//! ([`transfer`](crate::matrix_session_rules::transfer)). Nothing starts a
//! transfer yet.
//!
//! The session answers in one transaction of the main Store, under the ID of the
//! transfer. A draft that came back stays held until the library has ended the
//! transfer, also across a restart.
use std::{sync::Arc, time::Duration};

use anyhow::{Context as _, Result, bail};

use super::{super::draft_documents::schedule_exact_eq, HomeAdmissionHttpService, commands};
use crate::{
    core::Hub,
    matrix_session_rules::{
        Now, Rules as _,
        transfer::{Answer, Command, Direction, Effect, Move, Record, Row, Transfer},
    },
    model::QueuedMessage,
    prompt_origin::DeliveryOrigin,
    store::{
        Store,
        draft_documents::{Answered, Known},
        library::{documents, rows},
    },
};

/// The queue and the drafts of a session.
type Lists = (Vec<QueuedMessage>, Vec<QueuedMessage>);

/// A draft on its way back into its session.
pub struct Restored {
    /// Its `cmid` there.
    pub cmid: String,
    pub text: String,
    pub content: Vec<serde_json::Value>,
    pub origin: Option<DeliveryOrigin>,
    pub is_recovery: bool,
}

/// How a transfer names a row.
fn key(row: &QueuedMessage) -> &str {
    row.cmid.as_ref().unwrap_or(&row.id)
}

/// Let the rule answer. `lists` are written if a draft moves.
pub(super) async fn answer(
    store: &Store,
    session: &str,
    transfer: &str,
    command: Command,
    lists: Option<Lists>,
) -> Result<Option<Record>> {
    let decide = |known: Known| {
        let state = known.record.as_deref().map(serde_json::from_str);
        let state: Option<Record> = state.transpose().context("unreadable draft transfer")?;
        let command = match command {
            Command::Move { it, row, .. } => Command::Move {
                it,
                row,
                trashed: known.trashed,
                reserved: known.reserved,
            },
            other => other,
        };
        let now = Now::from_unix_ms(chrono::Utc::now().timestamp_millis());
        let outcome = match Transfer::decide(&state, command, now) {
            Ok(outcome) => outcome,
            Err(never) => match never {},
        };
        let moves = |effect: &Effect| !matches!(effect, Effect::Release { .. });
        let lists = if outcome.effects.iter().any(moves) {
            Some(lists.context("a draft moves without the new lists")?)
        } else {
            None
        };
        let state = outcome.state;
        Ok(Answered {
            record: state.as_ref().map(serde_json::to_string).transpose()?,
            ended: state.as_ref().is_some_and(|record| record.ended),
            lists,
            reply: state,
        })
    };
    store.answer_draft_transfer(session, transfer, decide).await
}

/// What became of a transfer. One that the session never heard of is refused
/// from now on.
///
/// # Errors
/// When the Store fails.
pub async fn ask(store: &Store, session: &str, transfer: &str) -> Result<Record> {
    let record = answer(store, session, transfer, Command::Ask, None).await?;
    record.context("a session answers every question")
}

/// The answer that is stored already.
async fn stored(store: &Store, session: &str, transfer: &str) -> Result<Option<Record>> {
    let read = |known: Known| {
        let record = known.record.as_deref().map(serde_json::from_str);
        Ok(Answered {
            reply: record.transpose().context("unreadable draft transfer")?,
            record: known.record,
            ended: false,
            lists: None,
        })
    };
    store.answer_draft_transfer(session, transfer, read).await
}

/// The answer to a move. After an error nobody knows whether it was written, so
/// the drafts stay locked until the Store says it.
pub(super) async fn certain(
    store: &Store,
    session: &str,
    transfer: &str,
    answered: Result<Option<Record>>,
) -> Record {
    let mut error = match answered {
        Ok(Some(record)) => return record,
        Ok(None) => anyhow::anyhow!("a session answers every move"),
        Err(error) => error,
    };
    loop {
        tracing::warn!(
            session,
            transfer,
            error = format!("{error:#}"),
            "asking about a draft"
        );
        match ask(store, session, transfer).await {
            Ok(record) => return record,
            Err(again) => error = again,
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

async fn flushed(hub: &Hub) -> Result<()> {
    let barrier = hub.store_barrier().context("the Store has no writer")?;
    match barrier.await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(message)) => bail!(message),
        Err(_) => bail!("the writer of the Store has stopped"),
    }
}

/// Run `work` to its end, also when the caller has gone. The drafts of the
/// session could otherwise differ from the Store.
async fn to_the_end<T: Send + 'static>(
    work: impl Future<Output = Result<T>> + Send + 'static,
) -> Result<T> {
    tokio::spawn(work)
        .await
        .context("a draft transfer broke off")?
}

/// Put a draft of the Trash back into its session, and hold it there. A repeat
/// gives the first answer.
///
/// # Errors
/// When the session cannot be changed now. Nothing has moved then, and
/// [`ask`] makes that certain.
pub async fn take(
    hub: &Hub,
    store: &Store,
    session: &str,
    transfer: &str,
    draft: Restored,
) -> Result<Record> {
    let (hub, store) = (hub.clone(), store.clone());
    let (session, transfer) = (session.to_owned(), transfer.to_owned());
    to_the_end(async move {
        if let Some(record) = stored(&store, &session, &transfer).await? {
            return Ok(record);
        }
        let it = Move {
            direction: Direction::Take,
            draft: draft.cmid.clone(),
        };
        let staged = hub.stage_atomic_draft_restore(
            &session,
            draft.text,
            draft.content,
            draft.cmid,
            draft.origin,
            draft.is_recovery,
        );
        let (id, _, _, mut commit) = staged.map_err(anyhow::Error::msg)?;
        flushed(&hub).await?;
        let lists = hub.snapshot_for_staged_transfer(&commit);
        let lists = lists.map_err(anyhow::Error::msg)?;
        let there = |row: &QueuedMessage| row.id != id && key(row) == it.draft;
        let there = lists.0.iter().chain(&lists.1).any(there);
        let row = if there { Row::Present } else { Row::Absent };
        let command = moving(it, row);
        let answered = answer(&store, &session, &transfer, command, Some(lists)).await;
        let record = certain(&store, &session, &transfer, answered).await;
        if record.answer == Answer::Moved {
            commit.hold();
            hub.commit_durable_draft_transfer(&mut commit);
        } else {
            hub.abort_durable_draft_transfer(&mut commit);
        }
        Ok(record)
    })
    .await
}

/// The Store fills in what it knows about the session.
pub(super) const fn moving(it: Move, row: Row) -> Command {
    Command::Move {
        it,
        row,
        trashed: false,
        reserved: false,
    }
}

/// Take a draft out of its session, if it still is what the library has copied.
/// A repeat gives the first answer.
///
/// # Errors
/// When the draft is in use, or the session cannot be changed now. Nothing has
/// moved then, and [`ask`] makes that certain.
pub async fn give(
    hub: &Hub,
    store: &Store,
    session: &str,
    transfer: &str,
    copied: QueuedMessage,
) -> Result<Record> {
    let (hub, store) = (hub.clone(), store.clone());
    let (session, transfer) = (session.to_owned(), transfer.to_owned());
    to_the_end(async move {
        if let Some(record) = stored(&store, &session, &transfer).await? {
            return Ok(record);
        }
        let it = Move {
            direction: Direction::Give,
            draft: key(&copied).to_owned(),
        };
        // Alive until the end: nobody edits or sends the draft meanwhile.
        let reserved;
        let row = if held(&store, &session).await?.contains(&it.draft) {
            Row::Held
        } else {
            reserved = hub.reserve_draft_for_transfer(&session, &it.draft);
            match reserved.as_ref().map_err(|error| anyhow::anyhow!(*error))? {
                None => Row::Absent,
                Some((live, _))
                    if live.text == copied.text
                        && live.content == copied.content
                        && schedule_exact_eq(live.schedule.as_ref(), copied.schedule.as_ref()) =>
                {
                    Row::Present
                }
                Some(_) => Row::Changed,
            }
        };
        if row != Row::Present {
            let answered = answer(&store, &session, &transfer, moving(it, row), None).await;
            return Ok(certain(&store, &session, &transfer, answered).await);
        }
        let live = hub.stage_atomic_draft_removal(&session, &copied.id);
        let (_, _, mut commit) = live.map_err(anyhow::Error::msg)?;
        flushed(&hub).await?;
        let lists = hub.snapshot_for_staged_transfer(&commit);
        let lists = lists.map_err(anyhow::Error::msg)?;
        let command = moving(it, row);
        let answered = answer(&store, &session, &transfer, command, Some(lists)).await;
        let record = certain(&store, &session, &transfer, answered).await;
        if record.answer == Answer::Moved {
            hub.commit_durable_draft_transfer(&mut commit);
        } else {
            hub.abort_durable_draft_transfer(&mut commit);
        }
        Ok(record)
    })
    .await
}

/// The library has acted on the answer: let the draft go. Repeat it after an
/// error.
///
/// # Errors
/// When the Store fails. The draft stays held then.
pub async fn end(hub: &Hub, store: &Store, session: &str, transfer: &str) -> Result<()> {
    let record = answer(store, session, transfer, Command::End, None).await?;
    let moves = record.and_then(|record| record.moves);
    if let Some(it) = moves.filter(|it| it.direction == Direction::Take)
        && !held(store, session).await?.contains(&it.draft)
    {
        hub.release_restored_draft(session, &it.draft);
    }
    Ok(())
}

/// Every transfer that has not ended, by session and ID, with its answer.
async fn open(store: &Store) -> Result<Vec<(String, String, Record)>> {
    let open = store.open_draft_transfers().await?;
    open.into_iter()
        .map(|it| {
            let record = serde_json::from_str(&it.record).context("unreadable draft transfer")?;
            Ok((it.session, it.transfer, record))
        })
        .collect()
}

/// The drafts that a session holds.
async fn held(store: &Store, session: &str) -> Result<Vec<String>> {
    let open = open(store).await?.into_iter();
    let ours = open.filter(|(of, ..)| of == session);
    Ok(ours
        .filter_map(|(.., record)| record.holds().map(ToOwned::to_owned))
        .collect())
}

/// At a start, before timers are armed and before anybody can change a draft:
/// hold again what an earlier process held.
///
/// # Errors
/// When the Store fails, or an answer is not one of this version. A draft that
/// should be held could be sent otherwise.
pub async fn hold_open(store: &Store, hub: &Hub) -> Result<()> {
    for (session, transfer, record) in open(store).await? {
        if let Some(draft) = record.holds()
            && !hub.hold_restored_draft(&session, draft)
        {
            tracing::error!(session, transfer, "a held draft is not in its session");
        }
    }
    Ok(())
}

/// End what an earlier process left open: the library follows the answer of the
/// session, and only then the session lets the draft go.
///
/// # Errors
/// When the Store or the ledger fails. What is left stays hidden and held, and
/// this can be repeated.
pub async fn settle(hub: &Hub, store: &Store, home: &Arc<HomeAdmissionHttpService>) -> Result<()> {
    let ledger = home.ledger().await.context("the Home has no ledger")?;
    let library = commands(home);
    for left in ledger.read(documents::transfers)? {
        let record = ask(store, &left.session, &left.id).await?;
        let end = rows::Command::EndTransfer {
            transfer: left.id,
            owner: left.owner,
            operation: left.operation,
            commit: record.answer == Answer::Moved,
        };
        library.command(end).await?;
    }
    for (session, transfer, _) in open(store).await? {
        end(hub, store, &session, &transfer).await?;
    }
    Ok(())
}

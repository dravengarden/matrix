//! Drafts that the library moves between the Trash and a session that is still
//! in the Hub. The Session actor follows the same rule
//! ([`transfer`](crate::matrix_session_rules::transfer)).
//!
//! The session answers in one transaction of the main Store, under the ID of the
//! transfer. A draft that came back stays held until the library has ended the
//! transfer, also across a restart.
use std::{sync::Arc, time::Duration};

use anyhow::{Context as _, Result, bail};

use super::{super::draft_documents::schedule_exact_eq, HomeAdmissionHttpService, commands};
use crate::{
    core::{Hub, PendingDraftTransferCommit},
    matrix_session_rules::{
        Now, Rules as _,
        transfer::{Answer, Command, Direction, Effect, Move, Record, Row, Transfer},
    },
    model::QueuedMessage,
    prompt_origin::DeliveryOrigin,
    store::{
        Store,
        draft_documents::{Answered, Known},
        library::{documents, rows, side::HomeLibrary},
    },
};

/// The queue and the drafts of a session.
pub(super) type Lists = (Vec<QueuedMessage>, Vec<QueuedMessage>);

/// A draft on its way back into its session.
pub struct Restored {
    /// Its `cmid` there.
    pub cmid: String,
    pub text: String,
    pub content: Vec<serde_json::Value>,
    pub origin: Option<DeliveryOrigin>,
    pub is_recovery: bool,
}

/// The answer is not one of this version. Then it is not known which draft the
/// library still has, so the session moves none, and no draft of it is sent.
#[derive(Debug)]
struct Unreadable;

impl std::fmt::Display for Unreadable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("unreadable draft transfer")
    }
}

/// None if an answer of this session is unreadable. The transfer stays open.
fn readable<T>(session: &str, result: Result<T>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.is::<Unreadable>() => {
            tracing::error!(
                session,
                error = format!("{error:#}"),
                "a draft transfer stays open"
            );
            Ok(None)
        }
        Err(error) => Err(error),
    }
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
        let state: Option<Record> = state.transpose().context(Unreadable)?;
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
            reply: record.transpose().context(Unreadable)?,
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

/// Let the session answer a move that the Hub has staged, and do the same in the
/// Hub. A draft that comes back is held.
pub(super) async fn decided(
    (hub, store, session): (&Hub, &Store, &str),
    transfer: &str,
    command: Command,
    lists: Lists,
    commit: &mut PendingDraftTransferCommit,
) -> Record {
    let answered = answer(store, session, transfer, command, Some(lists)).await;
    let record = certain(store, session, transfer, answered).await;
    if record.answer == Answer::Moved {
        if record.holds().is_some() {
            commit.hold();
        }
        hub.commit_durable_draft_transfer(commit);
    } else {
        hub.abort_durable_draft_transfer(commit);
    }
    record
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
        // Refuses if it cannot be read what the session holds.
        held(&store, &session).await?;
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
        let place = (&hub, &store, session.as_str());
        Ok(decided(place, &transfer, moving(it, row), lists, &mut commit).await)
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
        let row = if held(&store, &session)
            .await?
            .iter()
            .any(|(_, draft)| *draft == it.draft)
        {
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
        let place = (&hub, &store, session.as_str());
        Ok(decided(place, &transfer, moving(it, row), lists, &mut commit).await)
    })
    .await
}

/// The library has acted on the answer: let the draft go. Repeat it after an
/// error.
///
/// # Errors
/// When the Store fails, or an answer of this session is unreadable. The draft
/// stays held then.
pub async fn end(hub: &Hub, store: &Store, session: &str, transfer: &str) -> Result<()> {
    let held = held(store, session).await?;
    let record = answer(store, session, transfer, Command::End, None).await?;
    let moves = record.and_then(|record| record.moves);
    if let Some(it) = moves.filter(|it| it.direction == Direction::Take)
        && !held
            .iter()
            .any(|(by, draft)| by != transfer && *draft == it.draft)
    {
        hub.release_restored_draft(session, &it.draft);
    }
    Ok(())
}

/// A transfer that has not ended, by session and ID, with its answer.
type Open = (String, String, Result<Record>);

async fn open(store: &Store) -> Result<Vec<Open>> {
    let open = store.open_draft_transfers().await?.into_iter();
    Ok(open
        .map(|it| {
            let record = serde_json::from_str(&it.record).context(Unreadable);
            (it.session, it.transfer, record)
        })
        .collect())
}

/// The drafts that a session holds, and the transfer of each. It fails if an
/// answer of this session is unreadable.
async fn held(store: &Store, session: &str) -> Result<Vec<(String, String)>> {
    let mut held = Vec::new();
    for (of, transfer, record) in open(store).await? {
        if of == session
            && let Some(draft) = record?.holds()
        {
            held.push((transfer, draft.to_owned()));
        }
    }
    Ok(held)
}

/// At a start, before timers are armed and before anybody can change a draft:
/// hold again what an earlier process held. If an answer is unreadable, its
/// session holds all of its drafts, so that it sends none that the library
/// still has. The other sessions work as usual.
///
/// # Errors
/// When the Store fails.
pub async fn hold_open(store: &Store, hub: &Hub) -> Result<()> {
    for (session, transfer, record) in open(store).await? {
        let found = match record {
            Ok(record) => match record.holds() {
                Some(draft) => hub.hold_restored_draft(&session, draft),
                None => true,
            },
            Err(error) => {
                let error = format!("{error:#}");
                tracing::error!(
                    session,
                    transfer,
                    error,
                    "all drafts of the session are held"
                );
                hub.hold_all_drafts(&session)
            }
        };
        if !found {
            tracing::error!(session, transfer, "a held draft is not in its session");
        }
    }
    Ok(())
}

/// End what an earlier process left open: the library follows the answer of the
/// session, and only then the session lets the draft go. A session with an
/// unreadable answer is left as it is.
///
/// # Errors
/// When the Store or the ledger fails. What is left stays hidden and held, and
/// this can be repeated.
pub async fn settle(hub: &Hub, store: &Store, home: &Arc<HomeAdmissionHttpService>) -> Result<()> {
    let ledger = home.ledger().await.context("the Home has no ledger")?;
    let library = commands(home);
    let left = ledger.read(documents::transfers)?;
    settle_these(hub, store, left, None, |end| library.command(end)).await
}

/// The same for one session. The caller has its lock, so none of its moves runs.
pub(super) async fn settle_session(
    (hub, store, session): (&Hub, &Store, &str),
    home: &Arc<HomeLibrary>,
) -> Result<()> {
    let mut left = home.read(documents::transfers).await?;
    left.retain(|transfer| transfer.session == session);
    settle_these(hub, store, left, Some(session), |end| home.command(end)).await
}

async fn settle_these<F: Future<Output = Result<rows::Reply>>>(
    hub: &Hub,
    store: &Store,
    left: Vec<documents::Transfer>,
    only: Option<&str>,
    library: impl Fn(rows::Command) -> F,
) -> Result<()> {
    for left in left {
        let answered = async {
            held(store, &left.session).await?;
            ask(store, &left.session, &left.id).await
        };
        let Some(record) = readable(&left.session, answered.await)? else {
            continue;
        };
        let end = rows::Command::EndTransfer {
            transfer: left.id,
            owner: left.owner,
            operation: left.operation,
            commit: record.answer == Answer::Moved,
        };
        library(end).await?;
        #[cfg(test)]
        crate::store::preferences::faults::hit("after the library ended")?;
    }
    for (session, transfer, _) in open(store).await? {
        if only.is_some_and(|only| only != session) {
            continue;
        }
        readable(&session, end(hub, store, &session, &transfer).await)?;
    }
    Ok(())
}

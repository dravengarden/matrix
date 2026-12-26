//! The row of a notice follows what its session has committed since. A session can hear
//! late that a notice never arrived, and by then its row in the main Store has ended in
//! doubt, where nobody looks any more.
//!
//! The committed rows of both sides are the only work here. A [`ChangedNotice`] says
//! where to look first, and [`repair`] finds the same without it. Nothing here tells a
//! session anything, or sends anything.
use std::future::ready;

use anyhow::{Context as _, Result, bail, ensure};

use super::{Desk, NoticeState, Settled, notice_state, settled};
use crate::{
    actor_ledger::Ledger,
    server::delivery_checks::ChangedNotice,
    session_rows as rows,
    store::{NoticeDeliveryState, Store},
};

/// Somebody else changed the row each time. The next look goes on.
const ATTEMPTS: usize = 8;

/// What a session says of a notice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Word {
    state: NoticeState,
    /// Of its row in the ledger, if that was asked.
    row: Option<Kept>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Kept {
    /// Of the ownership of the session.
    generation: u64,
    revision: u64,
    clear_generation: u64,
}

/// `None`: no actor has the session, or it was never told of this notice.
fn kept(ledger: &Ledger, session: &str, notice: &str) -> Result<Option<Word>> {
    ledger.read(|db| {
        let Some(generation) = rows::generation(db, session)? else {
            return Ok(None);
        };
        let Some(row) = rows::notice(db, session, notice)? else {
            return Ok(None);
        };
        let state = NoticeState::of_row(&row.state).context("an unknown state of a notice")?;
        Ok(Some(Word {
            state,
            row: Some(Kept {
                generation,
                revision: row.revision,
                clear_generation: row.clear_generation,
            }),
        }))
    })
}

/// Follow one change. A later change counts more than the one that was reported, and
/// one that is reported twice changes nothing. Returns the revision that the row
/// follows now: only a mark up to that one is done. `None`: this is no longer, or not
/// yet, a notice of this ownership.
///
/// # Errors
/// When a side cannot be read, or the two contradict each other. Then nothing more of
/// this session may leave before a later attempt succeeds.
pub async fn project(
    ledger: &Ledger,
    store: &Store,
    changed: &ChangedNotice,
    now_ms: i64,
) -> Result<Option<u64>> {
    let (session, notice) = (changed.session.as_str(), changed.notice.as_str());
    let first = kept(ledger, session, notice)?.and_then(|word| word.row);
    let Some(first) = first.filter(|row| row.generation == changed.generation) else {
        return Ok(None);
    };
    ensure!(
        first.revision >= changed.revision,
        "the ledger has revision {} of {notice}, and revision {} was reported",
        first.revision,
        changed.revision
    );
    let look = || ready(kept(ledger, session, notice));
    let word = align(store, (session, notice), now_ms, look).await?;
    Ok(word.and_then(|word| word.row).map(|row| row.revision))
}

/// Compare every notice of this session that waits or ended in doubt. For a start, and
/// before anything of the session leaves: it needs no report of a change.
///
/// # Errors
/// As [`project`], after the other notices were compared too.
pub async fn repair(ledger: &Ledger, store: &Store, session: &str, now_ms: i64) -> Result<()> {
    if ledger.read(|db| rows::generation(db, session))?.is_none() {
        return Ok(());
    }
    let mut failed = None;
    for notice in store.notices_to_compare(session).await? {
        let of = (session, notice.as_str());
        let look = || ready(kept(ledger, session, &notice));
        if let Err(error) = align(store, of, now_ms, look).await {
            failed.get_or_insert_with(|| error.context(format!("compare {notice}")));
        }
    }
    failed.map_or(Ok(()), Err)
}

/// The same for all sessions with an actor. Returns those that must wait, each with why.
///
/// # Errors
/// When the ledger cannot say which sessions have an actor.
pub async fn repair_all(
    ledger: &Ledger,
    store: &Store,
    now_ms: i64,
) -> Result<Vec<(String, anyhow::Error)>> {
    let mut waits = Vec::new();
    for (session, _) in ledger.read(rows::owned)? {
        if let Err(error) = repair(ledger, store, &session, now_ms).await {
            waits.push((session, error));
        }
    }
    Ok(waits)
}

/// The same for a caller that can only ask the session.
pub(super) async fn by_word(
    desk: &impl Desk,
    store: &Store,
    session: &str,
    notice: &str,
    now_ms: i64,
) -> Result<()> {
    let look = || async move {
        let state = notice_state(desk, session, notice).await?;
        Ok(Some(Word { state, row: None }))
    };
    let moved = store.told_row(session, notice).await?;
    if moved.is_some_and(|row| row.moved.is_some()) {
        align(store, (session, notice), now_ms, look).await?;
    }
    Ok(())
}

/// Main first, then the session. A row that is still the same at the write was so when
/// the session was asked, so an older word never replaces a newer one. The last look
/// always comes after the last write.
async fn align<F: Future<Output = Result<Option<Word>>>>(
    store: &Store,
    (session, notice): (&str, &str),
    now_ms: i64,
    look: impl Fn() -> F,
) -> Result<Option<Word>> {
    for _ in 0..ATTEMPTS {
        let row = store.told_row(session, notice).await?;
        let Some(word) = look().await? else {
            return Ok(None);
        };
        let Some(row) = row else {
            return Ok(Some(word));
        };
        if let Some(its) = word.row {
            ensure!(
                row.moved == Some(its.generation),
                "the main Store has move {:?} of the session, and the ledger move {}",
                row.moved,
                its.generation
            );
        }
        let Some(to) = next(
            row.reason.as_deref(),
            row.waits(),
            row.in_doubt(),
            word.state,
        ) else {
            return Ok(Some(word));
        };
        if let (NoticeDeliveryState::Enqueued, Some(its), Some(own)) =
            (to.0, word.row, row.clear_generation)
        {
            ensure!(
                u64::try_from(own).ok() == Some(its.clear_generation),
                "{notice} is from another conversation than its session says"
            );
        }
        (store.change_told_row(session, notice, &row, to, now_ms)).await?;
    }
    bail!("the row of {notice} changes all the time")
}

type End = (NoticeDeliveryState, Option<&'static str>);

/// What the row must say instead. `None`: it is right, or it has an end that no word of
/// the session changes.
fn next(reason: Option<&str>, waits: bool, in_doubt: bool, state: NoticeState) -> Option<End> {
    const WAITS: End = (NoticeDeliveryState::Enqueued, None);
    if !waits && !in_doubt {
        return None;
    }
    let to = match settled(state) {
        Settled::Open => WAITS,
        // The transcript decides, and whoever follows the notice reads it first.
        Settled::ByTranscript if reason == Some("dispatch_unconfirmed") => WAITS,
        Settled::ByTranscript | Settled::NeverTaken => return None,
        // Whoever took it back knows why.
        Settled::Ended(..) if waits && state == NoticeState::Withdrawn => return None,
        Settled::Ended(state, reason) => (state, Some(reason)),
    };
    let same = if waits {
        to == WAITS
    } else {
        to.0 == NoticeDeliveryState::Unknown && to.1 == reason
    };
    (!same).then_some(to)
}

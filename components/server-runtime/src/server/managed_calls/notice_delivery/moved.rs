//! The recovery of a start for notices that are in the Home ledger. The decisions
//! are those for the main Store. The actor carries them out, and only it tells
//! the session.
use std::collections::HashMap;

use anyhow::{Context as _, Result};

use super::{
    CallNoticeDelivery, DispatchGate, Hub, LiveNotice, MAX_CONFLICT_RETRIES,
    NoticeDeliveryState as State, NoticeKind, Store, decision, s3, wait_for,
};
use crate::store::notices::{
    ledger::{Left, Open, moves},
    rules::Notice,
    start::Verdict,
};

/// Decide about everything that the last Controller left open. `true` when
/// something has to be tried again.
pub(super) async fn recover(hub: &Hub, store: &Store) -> bool {
    let mut again = false;
    match in_order(hub, store).await {
        Ok(open) => {
            for one in open {
                if let Err(error) = decide(hub, store, one).await {
                    tracing::warn!(
                        error = format!("{error:#}"),
                        "an open notice stays as it is"
                    );
                    again = true;
                }
            }
        }
        Err(error) => {
            tracing::warn!(error = format!("{error:#}"), "notice recovery unavailable");
            again = true;
        }
    }
    // The dispatcher would never get a claim for these copies.
    for (session, delivery) in hub.queued_call_notices() {
        if !NoticeKind::from_cmid(&delivery).is_some_and(moves) {
            continue;
        }
        match store.notice_past_the_hub(&session, &delivery).await {
            Ok(true) => again |= !drop_copy(hub, &session, &delivery),
            Ok(false) => {}
            Err(_) => again = true,
        }
    }
    again
}

/// Those in the queue of their session as they stand there, then the others, the
/// oldest first.
async fn in_order(hub: &Hub, store: &Store) -> Result<Vec<Open>> {
    let queued: HashMap<_, _> = (hub.queued_call_notices().into_iter())
        .enumerate()
        .map(|(place, of)| (of, place))
        .collect();
    let mut open = store.left_notices().await?;
    // Stable, so that the others keep their order.
    open.sort_by_key(|one| {
        let of = (one.session.clone(), one.entry.notice.delivery.clone());
        queued.get(&of).copied().unwrap_or(usize::MAX)
    });
    Ok(open)
}

/// Remove the copy and nothing else of that queue. `false` if a hold keeps it there.
fn drop_copy(hub: &Hub, session: &str, delivery: &str) -> bool {
    if NoticeKind::from_cmid(delivery).is_some_and(NoticeKind::rebindable) {
        // A message of a client with the same ID stays.
        hub.remove_trusted_queued_by_cmid(session, delivery)
            || !hub.has_trusted_queued_cmid(session, delivery)
    } else {
        hub.remove_queued_by_cmid(session, delivery)
            || hub.queued_row_id_by_cmid(session, delivery).is_none()
    }
}

/// What the dispatcher does with the copy of a notice that is in the Home ledger. It
/// sends none. One that shows up only after the recovery goes, too, or the messages
/// behind it would wait for ever. `None`: the main Store decides.
pub(super) async fn gate(
    hub: &Hub,
    store: &Store,
    session: &str,
    delivery: &str,
) -> Option<DispatchGate> {
    let kind = NoticeKind::from_cmid(delivery).filter(|kind| moves(*kind))?;
    if !store.notices_tell_themselves().await.unwrap_or(false) {
        return None;
    }
    let foreign = kind.rebindable()
        && hub.has_foreign_queued_cmid(session, delivery)
        && !hub.has_trusted_queued_cmid(session, delivery);
    if foreign {
        return None;
    }
    Some(match store.notice_past_the_hub(session, delivery).await {
        Ok(true) => DispatchGate::DropDuplicate,
        Ok(false) => wait_for("the recovery decides about the completion notice"),
        Err(error) => wait_for(&format!("completion notices are unavailable: {error}")),
    })
}

/// The notice as the main Store would show it.
fn as_delivery(open: &Open) -> CallNoticeDelivery {
    let text = |name| open.old(name).as_str().map(str::to_owned);
    CallNoticeDelivery {
        completion_id: open.entry.notice.delivery.clone(),
        call_id: open.entry.subject.clone(),
        parent_session_id: open.session.clone(),
        state: open.entry.notice.state,
        dispatch_started_at_ms: open.old("dispatch_started_at_ms").as_i64(),
        dispatch_command_id: text("dispatch_command_id"),
        dispatch_worker_epoch: text("dispatch_worker_epoch"),
        echo_seq: open.entry.notice.echo_seq,
        reason: open.entry.notice.reason.clone(),
        last_undelivered_key: text("last_undelivered_key"),
        created_at_ms: open.created_at_ms,
        updated_at_ms: open.created_at_ms,
    }
}

async fn decide(hub: &Hub, store: &Store, mut open: Open) -> Result<()> {
    let commands = store.notice_commands()?;
    for _ in 0..MAX_CONFLICT_RETRIES {
        let Some(verdict) = verdict(hub, store, &open).await? else {
            return Ok(());
        };
        if commands.decide(&open, verdict).await? {
            return Ok(());
        }
        let left = store.left_notices().await?;
        let same = left.into_iter().find(|one| one.entry.id == open.entry.id);
        let Some(now) = same else {
            return Ok(());
        };
        open = now;
    }
    anyhow::bail!("the notice {} keeps changing", open.entry.id)
}

/// What becomes of it now. `None`: someone else settles it.
async fn verdict(hub: &Hub, store: &Store, open: &Open) -> Result<Option<Verdict>> {
    use decision::{Action, Unclaimed};
    let notice = as_delivery(open);
    let (session, delivery) = (&notice.parent_session_id, &notice.completion_id);
    let evidence = store.call_notice_echo_outcome(session, delivery).await?;
    let live = LiveNotice {
        hub,
        notice: &notice,
    };
    let is = |state, reason: Option<&str>, echo_seq: Option<u64>| {
        let notice = Notice {
            delivery: delivery.clone(),
            state,
            echo_seq: notice.echo_seq.or(echo_seq),
            reason: reason.map(str::to_owned),
        };
        Some(Verdict::Is { notice })
    };
    Ok(match decision::settle(&notice, evidence, &live) {
        Action::Leave | Action::DropCopy => None,
        Action::Consume { echo_seq } => is(State::Consumed, Some("turn_completed"), Some(echo_seq)),
        Action::Accept { .. } if notice.state == State::Accepted => None,
        Action::Accept { echo_seq } => is(State::Accepted, None, Some(echo_seq)),
        Action::Unknown {
            reason, echo_seq, ..
        } => is(State::Unknown, Some(reason), echo_seq),
        Action::Deliver => {
            let known = if NoticeKind::from_cmid(delivery).is_some_and(NoticeKind::rebindable) {
                let queued = hub.has_trusted_queued_cmid(session, delivery);
                s3::unclaimed(hub, store, &notice, queued).await?
            } else {
                Unclaimed::Enqueue
            };
            match known {
                Unclaimed::Leave => None,
                // The session tells notices apart by this ID.
                Unclaimed::Rebind => anyhow::bail!("a message of a client has the ID {delivery}"),
                Unclaimed::Enqueue => Some(tell(store, open).await?),
                Unclaimed::Unknown(reason) => is(State::Unknown, Some(reason), None),
            }
        }
    })
}

/// The text that the last Controller would have sent.
async fn tell(store: &Store, open: &Open) -> Result<Verdict> {
    anyhow::ensure!(
        open.entry.left == Some(Left::Unsent),
        "a worker may have it"
    );
    let (session, subject) = (&open.session, &open.entry.subject);
    if NoticeKind::from_cmid(&open.entry.id) == Some(NoticeKind::Call) {
        let call = store.managed_call(session, subject).await?;
        let call = call.filter(|call| call.state.terminal());
        let generation = store.session_widget_generation(session).await?;
        return Ok(Verdict::Tell {
            text: crate::managed_calls::notice::call_notice(&call.context("its call is not over")?),
            clear_generation: u64::try_from(generation)?,
        });
    }
    let text = open.old("notice_text").as_str().context("it has no text")?;
    Ok(Verdict::Tell {
        text: text.to_owned(),
        clear_generation: open.old("clear_generation").as_u64().unwrap_or(0),
    })
}

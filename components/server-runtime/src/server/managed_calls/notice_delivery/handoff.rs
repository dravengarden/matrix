//! The ledger side of moving an untaken notice to the session that replaced
//! its recipient. The relayed copy is committed first; only then does the
//! original settle, so a crash repeats an idempotent relay and loses nothing.
use super::*;
use crate::store::{NoticeDeliveryState, PeerNoticeKind};

const REASON: &str = "handed_off";

pub enum HandedOff {
    /// A turn is taking it; its own recovery owns the outcome.
    Busy,
    /// Nothing to relay: it settled (or only reminded the old agent), and at
    /// most its queue copy is left.
    Stale,
    Waiting,
}

pub async fn handed_off_notice(
    store: &Store,
    parent: &str,
    cmid: &str,
) -> anyhow::Result<HandedOff> {
    let Some(row) = store
        .call_notice_by_parent_completion_id(parent, cmid)
        .await?
    else {
        // A row from before its ledger existed: the queue copy is all there is.
        return Ok(HandedOff::Waiting);
    };
    match row.state {
        NoticeDeliveryState::Enqueued if row.dispatch_started_at_ms.is_none() => {}
        NoticeDeliveryState::Consumed | NoticeDeliveryState::Unknown => {
            return Ok(HandedOff::Stale);
        }
        _ => return Ok(HandedOff::Busy),
    }
    let reminder = store
        .peer_notice(parent, cmid)
        .await?
        .is_some_and(|row| row.notice_kind == PeerNoticeKind::Reminder);
    Ok(if reminder {
        HandedOff::Stale
    } else {
        HandedOff::Waiting
    })
}

/// Settle the original and drop its queue copy under its pending-commit lock.
pub async fn settle_handed_off_notice(
    hub: &Hub,
    store: &Store,
    parent: &str,
    cmid: &str,
) -> anyhow::Result<()> {
    let _commit = hub.pending_commit_lock(parent).await;
    if let Some(row) = store
        .call_notice_by_parent_completion_id(parent, cmid)
        .await?
        && row.state == NoticeDeliveryState::Enqueued
        && !store
            .mark_call_notice_unknown_if(
                parent,
                cmid,
                NoticeDeliveryState::Enqueued,
                None,
                row.echo_seq,
                REASON,
                None,
                now_ms(),
            )
            .await?
    {
        anyhow::bail!("notice changed while its session was handed off");
    }
    hub.remove_queued_by_cmid(parent, cmid);
    Ok(())
}

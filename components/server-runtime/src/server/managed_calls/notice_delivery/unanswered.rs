//! A notice that was handed over and never showed up in its session.
use super::{
    AppState, Hub, LiveNotice, NoticeDeliveryState, NoticeKind, RECOVERY_PAGE_SIZE, Store,
    carry_out, decision, decision::Live as _, now_ms,
};
use crate::server::managed_calls::runner::lost_prompt::worker_may_have_prompt;
use crate::store::CallNoticeDelivery;
use std::time::Duration;

/// The ledgers whose claimed notices nobody else settles while this Controller
/// runs. The workflow reconciler looks after its own.
const LEDGERS: [NoticeKind; 4] = [
    NoticeKind::Call,
    NoticeKind::Peer,
    NoticeKind::Approval,
    NoticeKind::Subagent,
];

const LOOK_AGAIN: Duration = Duration::from_secs(30);

/// How long a notice may stay unanswered while its session does nothing.
const ANSWER_WAIT_MS: i64 = 60_000;

/// The claim of this Controller counts like any other: the wait is over.
struct Overdue<'a>(LiveNotice<'a>);

impl decision::Live for Overdue<'_> {
    fn parent_busy(&self) -> bool {
        self.0.parent_busy()
    }

    fn parent_gone(&self) -> bool {
        self.0.parent_gone()
    }

    fn owns_claim(&self, _stamp: i64) -> bool {
        false
    }
}

/// End the notices that get no answer, until the Controller stops.
pub(in crate::server::managed_calls) async fn watch_unanswered(state: &AppState, store: &Store) {
    let mut shutdown = state.shutdown.clone();
    loop {
        // Without its Machine a worker may still have the notice, however long
        // that takes.
        settle_unanswered(&state.hub, store, now_ms(), |session| {
            worker_may_have_prompt(state, session, false)
        })
        .await;
        tokio::select! {
            _ = shutdown.wait_for(|stopping| *stopping) => return,
            () = tokio::time::sleep(LOOK_AGAIN) => {}
        }
    }
}

/// One look at every claimed notice. `may_have_it`: a worker of that session can
/// still show that it has a prompt. Returns how many it decided about.
pub(super) async fn settle_unanswered(
    hub: &Hub,
    store: &Store,
    now: i64,
    may_have_it: impl Fn(&str) -> bool,
) -> usize {
    let mut decided = 0;
    // Their actors settle the notices that moved. Those of subagents stay.
    let moved = match store.notices_tell_themselves().await {
        Ok(moved) => moved,
        Err(error) => {
            tracing::warn!(%error, "nobody knows who settles the notices");
            return decided;
        }
    };
    for kind in LEDGERS {
        if moved && kind != NoticeKind::Subagent {
            continue;
        }
        let mut after: Option<(i64, String)> = None;
        loop {
            let cursor = after.as_ref().map(|(at, id)| (*at, id.as_str()));
            let page = match page(store, kind, cursor).await {
                Ok(page) => page,
                Err(error) => {
                    tracing::warn!(
                        ?kind,
                        error = format!("{error:#}"),
                        "unanswered notices cannot be read"
                    );
                    break;
                }
            };
            for row in &page {
                if !row.claimed || may_have_it(&row.parent) {
                    continue;
                }
                decided += 1;
                let settled =
                    settle_unanswered_notice(hub, store, &row.parent, &row.cmid, now).await;
                if let Err(error) = settled {
                    tracing::warn!(
                        parent = %row.parent,
                        completion_id = %row.cmid,
                        error = format!("{error:#}"),
                        "unanswered notice cannot be settled yet"
                    );
                }
            }
            if i64::try_from(page.len()).unwrap_or(0) < RECOVERY_PAGE_SIZE {
                break;
            }
            after = page.into_iter().last().map(|row| row.place);
        }
    }
    decided
}

struct Row {
    place: (i64, String),
    parent: String,
    /// What the notice is sent and echoed under.
    cmid: String,
    /// Handed over, and nothing came back.
    claimed: bool,
}

async fn page(
    store: &Store,
    kind: NoticeKind,
    after: Option<(i64, &str)>,
) -> anyhow::Result<Vec<Row>> {
    macro_rules! rows {
        ($page:expr, $row:ident => $ledger:expr, $cmid:expr) => {
            $page
                .into_iter()
                .map(|$row| Row {
                    place: ($ledger.created_at_ms, $ledger.completion_id.clone()),
                    parent: $ledger.parent_session_id.clone(),
                    cmid: $cmid,
                    claimed: $ledger.state == NoticeDeliveryState::Enqueued
                        && $ledger.dispatch_started_at_ms.is_some(),
                })
                .collect()
        };
    }
    let limit = RECOVERY_PAGE_SIZE;
    Ok(match kind {
        NoticeKind::Call => {
            let page = store.unsettled_call_notices_page(after, limit).await?;
            rows!(page, row => row, row.completion_id.clone())
        }
        NoticeKind::Peer => {
            let page = store.unsettled_peer_notices_page(after, limit).await?;
            rows!(page, row => row.ledger, row.ledger.effective_cmid().to_owned())
        }
        NoticeKind::Approval => {
            let page = store.unsettled_approval_notices_page(after, limit).await?;
            rows!(page, row => row.ledger, row.ledger.effective_cmid().to_owned())
        }
        NoticeKind::Subagent => {
            let page = store.unsettled_subagent_notices_page(after, limit).await?;
            rows!(page, row => row, row.completion_id.clone())
        }
        _ => Vec::new(),
    })
}

/// Settle a claimed notice by what its session shows. Without an echo it may
/// have arrived, so it ends `unknown` and nothing sends it again. A late echo
/// or a proof of non-delivery still corrects that.
pub(in crate::server) async fn settle_unanswered_notice(
    hub: &Hub,
    store: &Store,
    parent: &str,
    completion_id: &str,
    now: i64,
) -> anyhow::Result<()> {
    let Some(mut notice) = store
        .call_notice_by_parent_completion_id(parent, completion_id)
        .await?
    else {
        return Ok(());
    };
    // The Hub and the transcript know a rebound notice by its delivery ID.
    completion_id.clone_into(&mut notice.completion_id);
    if !overdue(hub, &notice, now) {
        return Ok(());
    }
    let evidence = store
        .call_notice_echo_outcome(parent, completion_id)
        .await?;
    let live = Overdue(LiveNotice {
        hub,
        notice: &notice,
    });
    match decision::settle(&notice, evidence, &live) {
        decision::Action::Unknown {
            reason: reason @ "dispatch_unconfirmed",
            drop_copy,
            ..
        } => {
            let _commit_guard = hub.pending_commit_lock(parent).await;
            if !overdue(hub, &notice, now) {
                return Ok(());
            }
            let written = store
                .mark_call_notice_unknown_if(
                    parent,
                    completion_id,
                    notice.state,
                    notice.dispatch_started_at_ms,
                    notice.echo_seq,
                    reason,
                    None,
                    now,
                )
                .await?;
            if written && drop_copy {
                let _ = hub.remove_queued_by_cmid(parent, completion_id);
            }
        }
        // The next pass repeats what could not be written.
        action => {
            let _ = carry_out(hub, store, &notice, action, now).await;
        }
    }
    Ok(())
}

/// Whether nothing can be expected any more for this claim.
fn overdue(hub: &Hub, notice: &CallNoticeDelivery, now: i64) -> bool {
    let (parent, id) = (&notice.parent_session_id, &notice.completion_id);
    let Some(stamp) = notice.dispatch_started_at_ms else {
        return false;
    };
    let live = LiveNotice { hub, notice };
    // Refused before it left and back in the queue: the next dispatch
    // releases the claim.
    let refused = live.owns_claim(stamp) && hub.has_queued_cmid(parent, id);
    notice.state == NoticeDeliveryState::Enqueued
        && now.saturating_sub(stamp) >= ANSWER_WAIT_MS
        && !hub.is_notice_withdrawing(parent, id)
        && !hub.is_notice_claiming(parent, id)
        && !live.parent_busy()
        && !refused
}

#[cfg(test)]
#[path = "unanswered_tests.rs"]
mod tests;

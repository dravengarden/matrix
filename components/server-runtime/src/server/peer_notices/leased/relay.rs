//! What the agent of a replaced session never got goes to the session that took over,
//! once. The session gives it back before the other one gets it. If it was on its way
//! already, for example because the owner went on there, it stays.
use super::{super::handoff, *};
use crate::{
    matrix_session_rules::work::NoticeState,
    server::managed_calls::moved_session::{Told, notice_state, tell},
    store::managed_calls::{HandingOver, Leaving},
};

/// Relay every notice that waits at the actor of `source`. Returns whether none is left.
pub(in crate::server::peer_notices) async fn all(
    state: &AppState,
    source: &str,
    successor: &str,
) -> anyhow::Result<bool> {
    let store = state.store.as_ref().context("there is no Store")?;
    let desk = desk(state);
    let mut waiting = queued(&state.hub, source);
    for (of, id, text) in store.open_peer_notices().await? {
        // The session does not know this one yet.
        if of == source && !waiting.iter().any(|(queued, _)| *queued == id) {
            waiting.push((id, text));
        }
    }
    for (id, text) in waiting {
        // One that it has sent, or that the owner took out, is not for anybody else.
        if !matches!(
            notice_state(&desk, source, &id).await?,
            NoticeState::Waiting | NoticeState::Unknown
        ) {
            continue;
        }
        let row = store.peer_notice(source, &id).await?;
        if row.is_some_and(|row| row.notice_kind == PeerNoticeKind::Reminder) {
            // Its watch moves too, and repeats it if needed.
            let because = (NoticeDeliveryState::Unknown, "handed_off");
            take_back(&desk, store, source, &id, because).await?;
            continue;
        }
        let over = HandingOver {
            to: successor.to_owned(),
            text,
        };
        if store.hand_notice_over(source, &id, &over, now_ms()).await? {
            pass_on(state, store, source, &id).await?;
        }
    }
    Ok(queued(&state.hub, source).is_empty())
}

/// The notices in the queue of the session, with their text.
fn queued(hub: &Hub, source: &str) -> Vec<(String, String)> {
    let (queue, _) = hub.queue_and_drafts(source, |_| true).unwrap_or_default();
    let notice = |row: crate::model::QueuedMessage| {
        let id = row
            .cmid
            .filter(|id| crate::agent_model::is_runtime_ledger_notice_cmid(id))?;
        Some((id, row.text))
    };
    queue.into_iter().filter_map(notice).collect()
}

/// Before the session is deleted.
pub(super) async fn finish(state: &AppState, store: &Store, source: &str) -> anyhow::Result<()> {
    for one in store.leaving_notices().await? {
        if one.session == source {
            pass_on(state, store, source, &one.notice).await?;
        }
    }
    Ok(())
}

/// Whatever a crash or an error broke off, whoever owns the work by now.
pub(super) async fn go_on(state: &AppState) {
    let Some(store) = &state.store else { return };
    let leaving = match store.leaving_notices().await {
        Ok(leaving) => leaving,
        Err(error) => {
            let error = format!("{error:#}");
            tracing::warn!(error, "notices of replaced sessions wait");
            return;
        }
    };
    for Leaving {
        session, notice, ..
    } in leaving
    {
        if let Err(error) = pass_on(state, store, &session, &notice).await {
            let error = format!("{error:#}");
            tracing::warn!(session, notice, error, "it goes to the next session later");
        }
    }
}

/// Every step may be repeated, and the row says which session gets the notice until it
/// has it.
async fn pass_on(state: &AppState, store: &Store, source: &str, id: &str) -> anyhow::Result<()> {
    let _alone = state.peer_watches.leased.relaying.lock().await;
    let noted = async || {
        let all = store.leaving_notices().await?.into_iter();
        let mut its = all.filter(|one| one.session == source && one.notice == id);
        anyhow::Ok(its.next().map(|one| one.over))
    };
    let Some(mut over) = noted().await? else {
        return Ok(());
    };
    if state.hub.work_owner(source) != WorkOwner::Actor {
        return Ok(());
    }
    let desk = desk(state);
    // The row stays open for now.
    let because = (NoticeDeliveryState::Unknown, "handed_off");
    if !take_back(&desk, store, source, id, because).await? {
        return stays(state, store, source, id, over.text).await;
    }
    if noted().await?.is_none() {
        // The agent has read the result meanwhile.
        return Ok(());
    }
    let owner = state.hub.session_info(source);
    let owner = owner.and_then(|info| info.meta.owner_user_id);
    loop {
        let relayed = handoff::relay_cmid(source, id, &over.to);
        let text = if over.to == source {
            over.text.clone()
        } else {
            handoff::relay_text(source, &over.text)
        };
        let to = (over.to.as_str(), owner.as_deref());
        let there = state.hub.session_info(&over.to).is_some()
            || store.peer_notice(&over.to, &relayed).await?.is_some();
        if there && handoff::copy(state, store, to, &relayed, &text).await? {
            break;
        }
        // It is gone, and has no copy. The next one gets it, or else this session
        // itself, which knows the old ID as taken back.
        anyhow::ensure!(over.to != source, "nobody can receive the notice");
        let next = state.hub.handoff_successor(source);
        let next = next.filter(|next| *next != over.to);
        over.to = next.unwrap_or_else(|| source.to_owned());
        store.hand_notice_over(source, id, &over, now_ms()).await?;
    }
    store.notice_was_handed_over(source, id, now_ms()).await?;
    tracing::info!(from = %source, to = over.to, id, "completion notice moved with its replaced session");
    Ok(())
}

/// The agent has it, or may have it. The row settles as usual.
async fn stays(
    state: &AppState,
    store: &Store,
    source: &str,
    id: &str,
    text: String,
) -> anyhow::Result<()> {
    flush_prompt_evidence(&state.hub, source).await?;
    store.notice_stays(source, id, now_ms()).await?;
    // Its turn may be over already. Nobody would look again who saw the end while the
    // row could not take it.
    let again = Command::Tell {
        notice: id.to_owned(),
        text,
        source: NoticeSource::SessionNotice,
        clear_generation: None,
        ends: None,
    };
    let _: Told = tell(&desk(state), store, source, again, now_ms()).await?;
    Ok(())
}

#[cfg(test)]
mod tests;

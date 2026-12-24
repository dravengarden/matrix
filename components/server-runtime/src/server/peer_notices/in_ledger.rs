//! The watches in the Home ledger. Whoever looks at a target goes on as before, but
//! changes no row and sends nothing itself: it tells the actor of the session that
//! waits what it saw. The actor holds results for each other and tells the session.
use super::*;
use crate::store::notices::watches::Command;

/// Whether the actors have the watches. `None` at a shutdown. As long as nobody knows,
/// nothing is settled.
pub(super) async fn moved(state: &AppState) -> Option<bool> {
    let Some(store) = &state.store else {
        return Some(false);
    };
    let mut delay = POLL;
    // A watch task ends at a shutdown, too. That says nothing about its watch.
    while !*state.shutdown.borrow() {
        match store.watches_have_moved().await {
            Ok(moved) => return Some(moved),
            Err(error) => {
                tracing::warn!(error = format!("{error:#}"), "peer watches are unavailable");
            }
        }
        recovery::backoff(&state.shutdown, &mut delay).await;
    }
    None
}

fn dropped(record: &PeerWatch) -> Command {
    Command::Drop {
        target: record.target.clone(),
        prompt: record.prompt.clone(),
    }
}

/// End the watch as its task or the recovery found out. A repeat changes nothing.
pub(super) async fn settle(
    state: &AppState,
    store: &Store,
    record: &PeerWatch,
    terminal: &Terminal,
    may_wait: bool,
) -> anyhow::Result<()> {
    let mut command = dropped(record);
    if let Terminal::Notice {
        text,
        startup_failure_seq,
        ..
    } = terminal
        && deliverable_title(&state.hub, record).is_some()
        && recovery::same_recovered_sessions(store, &state.hub, record).await?
    {
        let alone = (&*record.sender, &*record.target, &*record.prompt);
        let notice = super::super::notice_actor::wave::notice_id(&[alone]);
        recovery::arm_startup_cleanup(&state.hub, record, *startup_failure_seq, Some(&notice));
        command = Command::Settle {
            target: record.target.clone(),
            prompt: record.prompt.clone(),
            text: text.clone(),
            may_wait,
        };
    }
    store.say_to_watch(&record.sender, command).await
}

/// The end of a watch task.
pub(super) async fn finish(
    state: &AppState,
    registration: &registry::Registration,
    record: &PeerWatch,
    terminal: &Terminal,
    may_wait: bool,
) {
    registration.hide();
    let Some(store) = &state.store else {
        return;
    };
    let mut delay = POLL;
    while let Err(error) = settle(state, store, record, terminal, may_wait).await {
        let error = format!("{error:#}");
        tracing::warn!(sender = %record.sender, target = %record.target, error, "peer watch settlement will retry");
        if !recovery::backoff(&state.shutdown, &mut delay).await {
            return;
        }
    }
    if matches!(terminal, Terminal::Discard) {
        session_trash::reap_startup_failures(state, Some(&record.sender)).await;
    }
}

/// One of the two sessions is another one now, so nobody may hear of the watch.
pub(super) async fn retire(store: &Store, record: &PeerWatch) -> anyhow::Result<()> {
    if store.watches_have_moved().await? {
        return store.say_to_watch(&record.sender, dropped(record)).await;
    }
    store.delete_peer_watch(record).await
}

/// The call that still waits gets the result.
pub(super) async fn offer(store: &Store, record: &PeerWatch) -> anyhow::Result<()> {
    let command = Command::Offer {
        target: record.target.clone(),
        prompt: record.prompt.clone(),
    };
    store.say_to_watch(&record.sender, command).await
}

/// Without a text the owner was told, and only the count is kept.
pub(super) async fn remind(
    store: &Store,
    record: &PeerWatch,
    text: Option<String>,
) -> anyhow::Result<()> {
    let command = Command::Remind {
        target: record.target.clone(),
        prompt: record.prompt.clone(),
        text,
    };
    store.say_to_watch(&record.sender, command).await
}

/// Take back what was said about an idle target. `reminder` is the ID of its notice.
pub(super) async fn active(store: &Store, sender: &str, reminder: &str) -> anyhow::Result<()> {
    let key = reminder
        .strip_prefix(crate::agent_model::PEER_NOTICE_PREFIX)
        .and_then(|key| key.rsplit_once(":r")?.0.split_once(':'));
    let (target, prompt) = key.context("not a reminder")?;
    let command = Command::Active {
        target: target.into(),
        prompt: prompt.into(),
    };
    store.say_to_watch(sender, command).await
}

/// The watch goes to the session that took over. `None`: it cannot take one now.
pub(super) async fn hand_over(
    hub: &Hub,
    store: &Store,
    record: &PeerWatch,
    to: &str,
) -> anyhow::Result<Option<i64>> {
    let new = PeerWatch {
        sender: to.to_owned(),
        ..record.clone()
    };
    let trashed = hub.session_is_trashed(to);
    let (Some(born_ms), false) = (store.peer_watch_session_births(&new).await?.0, trashed) else {
        return Ok(None);
    };
    let command = Command::Move {
        target: record.target.clone(),
        prompt: record.prompt.clone(),
        to: to.to_owned(),
        born_ms,
    };
    store.say_to_watch(&record.sender, command).await?;
    Ok(Some(born_ms))
}

/// No result of this session waits for the others any longer. Best effort, as
/// each of them ends its wait by itself.
pub(in crate::server) fn flush_for_sender(state: &AppState, sender: &str) {
    state.peer_watches.flush_for_sender(sender);
    let Some(store) = state.store.clone() else {
        return;
    };
    let sender = sender.to_owned();
    tokio::spawn(async move {
        if !matches!(store.watches_have_moved().await, Ok(true)) {
            return;
        }
        if let Err(error) = store.say_to_watch(&sender, Command::Flush).await {
            tracing::warn!(
                sender,
                error = format!("{error:#}"),
                "held results go on waiting"
            );
        }
    });
}

#[cfg(test)]
pub(in crate::server) mod tests;

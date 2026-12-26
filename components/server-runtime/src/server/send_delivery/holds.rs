//! What a message for the running turn holds in the queue: the row that it is
//! made of, and the queue behind a message that ends the turn. The Hub or the
//! actor of the session keeps both, whichever has the queue.
use super::*;
use crate::{
    core::SteerSource,
    matrix_session_rules::session::{Command as Rule, Kind, New, Refusal, Text},
    prompt_origin::RequestCaller,
    server::actor_commands::{self, ActorCommand, Answer},
};

/// Before the operation of a message that ends the turn, in the name of the row
/// that it is made of.
pub(super) const CONSUMED: &str = "consumed-by:";
/// How long the end of a turn may take from the worker to the actor.
const HEARS_WITHIN: Duration = Duration::from_secs(10);
const NOT_HELD: &str = "could not reserve interrupt delivery";
const HELD: &str = "another interrupt is unresolved; inspect its receipt";
const EDITED: &str = "The source message was edited elsewhere.";

/// The ID of the item that a replacement becomes, the same for a repeat.
fn item(session: &str, operation: &str) -> String {
    let hash = crate::admin::hex_sha256(format!("{session}/replace/{operation}").as_bytes());
    format!("i{}", &hash[..24])
}

async fn tell(
    state: &AppState,
    session: &str,
    (verb, operation): (&str, &str),
    rule: Rule,
    text: Option<(String, Vec<serde_json::Value>)>,
) -> Answer {
    let command = ActorCommand {
        session: session.to_owned(),
        op: format!("client/{verb}/{operation}"),
        rule,
        text,
        request: None,
        again: false,
    };
    (state.session_maintenance.commands).give(command).await
}

fn refusal(answer: Answer) -> Result<(), &'static str> {
    match answer {
        Answer::Done { .. } | Answer::Repeated { .. } => Ok(()),
        Answer::Refused(refusal) => Err(actor_commands::reason(refusal)),
        Answer::NotStored => Err(actor_commands::NOT_STORED),
        Answer::Unknown => Err(actor_commands::UNKNOWN),
    }
}

/// How the Hub names the operation of this message. It keeps its reservations
/// over a restart.
fn reservation(message: &str) -> String {
    let message = message.strip_prefix(CONSUMED).unwrap_or(message);
    format!("send:{message}")
}

/// Before a message is offered to the turn: nothing else may take its row or its
/// message ID.
///
/// # Errors
/// Nothing may be sent then.
pub async fn take_message(
    state: &AppState,
    session: &str,
    operation: &str,
    source: Option<&SteerSource>,
    text: &str,
    content: &[serde_json::Value],
) -> Result<(), &'static str> {
    if !state.hub.is_actor_session(session) {
        let Some(source) = source else {
            return Ok(());
        };
        let operation = reservation(operation);
        return (state.hub).reserve_steer_source(session, &operation, source, text, content);
    }
    let rule = Rule::Steer {
        id: source.map(|source| state.hub.actor_item(session, &source.id)),
        operation: operation.to_owned(),
    };
    let taken = tell(state, session, ("steer", operation), rule, None).await;
    // A repeat may be of an attempt that reached the agent.
    let taken = match taken {
        Answer::Repeated { .. } => {
            return Err(actor_commands::reason(Refusal::IdInUse));
        }
        taken => refusal(taken),
    };
    let taken = taken.and_then(|()| match source {
        Some(source) if !says(state, session, source, text, content) => Err(EDITED),
        _ => Ok(()),
    });
    if taken.is_err() && source.is_some() {
        settle_message(state, session, operation, false).await;
    }
    taken
}

/// Whether the row still has this text. Nobody edits it once it is taken.
fn says(
    state: &AppState,
    session: &str,
    source: &SteerSource,
    text: &str,
    content: &[serde_json::Value],
) -> bool {
    let rows = state.hub.queue_and_drafts(session, |_| true);
    rows.is_some_and(|(queue, drafts)| {
        let rows = match source.kind {
            crate::core::SteerSourceKind::Queued => queue,
            crate::core::SteerSourceKind::Draft => drafts,
        };
        let is = |row: &&crate::model::QueuedMessage| row.id == source.id;
        rows.iter()
            .find(is)
            .is_some_and(|row| row.text.trim_end() == text.trim_end() && row.content == content)
    })
}

/// The agent has the text of the row, or certainly not. An unknown outcome is
/// neither, and leaves the row held.
pub async fn settle_message(state: &AppState, session: &str, operation: &str, delivered: bool) {
    let hub = &state.hub;
    if !hub.is_actor_session(session) {
        let operation = &reservation(operation);
        if delivered {
            hub.commit_steer_reservation(session, operation);
        } else {
            hub.release_steer_reservation(session, operation);
        }
        return;
    }
    let rule = Rule::Steered {
        operation: operation.to_owned(),
        delivered,
    };
    let settled = tell(state, session, ("steered", operation), rule, None).await;
    if matches!(settled, Answer::NotStored | Answer::Unknown) {
        hub.settle_actor_steer(session, operation.to_owned(), delivered);
    }
}

/// Hold the queue for the message that ends the turn, also over a restart: an
/// unresolved cancellation never becomes a replay.
///
/// # Errors
/// The turn must go on then.
pub(super) async fn hold(
    state: &AppState,
    session: &str,
    operation: &str,
) -> Result<(), &'static str> {
    let _guard = POLICY_WRITES.lock().await;
    // Also of this operation: whoever took it is gone, and nobody may end it here.
    if state.hub.delivery_hold(session).is_some() {
        return Err(HELD);
    }
    if state.hub.is_actor_session(session) {
        let rule = Rule::HoldDelivery {
            operation: operation.to_owned(),
        };
        let held = tell(state, session, ("hold", operation), rule, None).await;
        if held == Answer::Refused(Refusal::Steered) {
            return Err(HELD);
        }
        let held = refusal(held);
        if held.is_err() {
            release(state, session, operation).await;
        }
        return held;
    }
    let key = hold_key(session);
    let store = state.store.as_ref().ok_or(NOT_HELD)?;
    let expected = state.hub.setting(&key);
    let value = serde_json::json!(operation);
    if !matches!(
        store
            .compare_and_put_setting(&key, expected.as_ref(), &value)
            .await,
        Ok(true)
    ) {
        return Err(NOT_HELD);
    }
    state
        .hub
        .publish_delivery_hold(session, Some(operation.to_owned()));
    Ok(())
}

fn hold_key(session: &str) -> String {
    format!(
        "{}{session}",
        crate::core::settings_keys::SESSION_DELIVERY_HOLD_PREFIX
    )
}

/// To whoever sends into a running turn while the session is held after a restore.
pub const RESTORED: &str = "This session is held after a restore. Nothing is sent to it until a person has looked at it and released it. A message waits in its queue.";

/// The receipt of a message for a session that is held after a restore. The page of a
/// person queues the same message then, and it waits there.
pub(super) fn refused_after_restore(
    state: &AppState,
    session: &str,
    request: &SessionPromptRequest,
    caller: &RequestCaller,
) -> Option<serde_json::Value> {
    if !state.hub.held_after_restore(session) {
        return None;
    }
    let receipt = serde_json::json!({
        "status": "not_delivered",
        "delivery": request.delivery,
        "operation": request.operation,
        "error": RESTORED,
    });
    Some(if caller.is_person() {
        turn_unavailable(receipt)
    } else {
        receipt
    })
}

/// `by`, a person, has looked at a session that is held after a restore, and ends the
/// `hold` that they saw. Nothing leaves: the queue stays paused until a person resumes it.
///
/// # Errors
/// The session is still held then, and the same call may be repeated.
pub async fn release_restored(
    state: &AppState,
    session: &str,
    hold: &str,
    by: &serde_json::Value,
) -> anyhow::Result<()> {
    use anyhow::{Context as _, anyhow, ensure};
    let _guard = POLICY_WRITES.lock().await;
    let store = state.store.as_ref().context("there is no Store")?;
    let held = store.delivery_hold().await?;
    ensure!(
        held.is_some_and(
            |it| it.hold.as_deref() == Some(hold) && it.sessions.iter().any(|id| id == session)
        ),
        "this session is not held by this restore"
    );
    if state.hub.is_actor_session(session) {
        if state.hub.delivery_hold(session).as_deref() == Some(hold) {
            let rule = Rule::ReleaseDelivery {
                operation: hold.to_owned(),
                by_person: true,
            };
            let released = tell(state, session, ("person-release", hold), rule, None);
            refusal(released.await).map_err(|why| anyhow!("its actor still holds it: {why}"))?;
        }
        store.release_restored(session, hold, by).await?;
        return Ok(());
    }
    let before = store.release_restored(session, hold, by).await?;
    state.hub.end_restore_hold(session, before);
    Ok(())
}

/// Only for the send that took the hold, once it knows that its message did not
/// leave, or that it did. Nobody else gets here: see [`super::release`].
pub(super) async fn release(state: &AppState, session: &str, operation: &str) -> bool {
    release_by(state, session, operation, false).await
}

/// [`super::release`] lets only a person get here with `by_person`. The actor asks
/// for it as well, for the hold of a message that may have arrived.
pub(super) async fn release_by(
    state: &AppState,
    session: &str,
    operation: &str,
    by_person: bool,
) -> bool {
    // That one ends by [`release_restored`] alone, which keeps the queue paused.
    if crate::store::session_marks::delivery_hold::is_restore_hold(operation) {
        return false;
    }
    if state.hub.is_actor_session(session) {
        let rule = Rule::ReleaseDelivery {
            operation: operation.to_owned(),
            by_person,
        };
        // The answer to a program is no answer to a person.
        let verb = if by_person {
            "person-release"
        } else {
            "release"
        };
        let released = tell(state, session, (verb, operation), rule, None).await;
        return refusal(released).is_ok();
    }
    let Some(store) = state.store.as_ref() else {
        return false;
    };
    let expected = serde_json::json!(operation);
    if !matches!(
        store
            .compare_and_put_setting(
                &hold_key(session),
                Some(&expected),
                &serde_json::Value::Null
            )
            .await,
        Ok(true)
    ) {
        return false;
    }
    state.hub.publish_delivery_hold(session, None);
    true
}

/// The turn of an actor's session is over, and the message that ended it takes
/// the next one. `false` if that is not certain.
pub(super) async fn replace(
    state: &AppState,
    session: &str,
    operation: &str,
    caller: &RequestCaller,
    request: &SessionPromptRequest,
) -> bool {
    let new = New {
        id: item(session, operation),
        cmid: Some(operation.to_owned()),
        kind: Kind::Prompt,
        text: Text::Given,
    };
    let by = actor_commands::by(caller);
    let rule = Rule::ReplaceTurn { new, by };
    let text = Some((request.text.clone(), request.content.clone()));
    // The worker is idle; the actor hears the same from the Controller's reports.
    let deadline = tokio::time::Instant::now() + HEARS_WITHIN;
    let replaced = loop {
        let (rule, text) = (rule.clone(), text.clone());
        let replaced = tell(state, session, ("replace", operation), rule, text).await;
        let early = replaced == Answer::Refused(Refusal::NotIdle);
        if !early || tokio::time::Instant::now() >= deadline {
            break replaced;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let replaced = refusal(replaced).is_ok();
    if replaced {
        state.hub.promote_trigger_if_person(session, caller);
    }
    replaced
}

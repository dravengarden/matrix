//! A new agent goes on with the work of a session, and both are with their actors.
//! `chg-n24pzc-hub-sunset`, "Changing the context at an actor", has each step and
//! what a start does after a crash there.
use super::*;
use crate::{
    matrix_session_rules::{
        session::{self, Back, CHANGE},
        transfer::Reason,
    },
    server::actor_commands::{self, ActorCommand, Answer, Change, Changes, Moves, Way, Words},
};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

/// How long the caller waits until the first session goes on.
const PATIENCE: Duration = Duration::from_secs(10);

/// How often the rest of a change is tried, after waits that double each time. For
/// the hold of a session that takes minutes, and nobody waits for the end of it.
/// Tests go on after seconds.
const TRIES: u32 = if cfg!(test) { 7 } else { 14 };
/// The same for a receipt, which takes seconds. Whoever asked waits for it.
const RECEIPT_TRIES: u32 = 9;

fn wait(tried: u32) -> Duration {
    Duration::from_millis(20 << tried)
}

/// The least time between two looks at the same held session, however many messages
/// it refuses.
const SPACING: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 30 });
static LOOKS: std::sync::LazyLock<parking_lot::Mutex<HashMap<String, Instant>>> =
    std::sync::LazyLock::new(parking_lot::Mutex::default);

const UNFINISHED: &str = "The messages are back in the original session, but this could not be recorded yet. Try again to finish it.";
const INTERRUPTED: &str =
    "Matrix was interrupted before the new agent got this message. It was not sent.";
const BUSY: &str = "Another request changes one of the two sessions. Try again.";
const NOT_TAKEN: &str = "The new session did not take the message. It was not sent; try again.";

/// The step after `point` may never happen.
#[allow(clippy::unnecessary_wraps)]
pub(super) fn done(point: &str) -> Result<(), String> {
    #[cfg(any(test, feature = "test-support"))]
    crate::store::preferences::faults::hit(point).map_err(|error| error.to_string())?;
    let _ = point;
    Ok(())
}

fn there(operation: &str, to: &str) -> String {
    format!("{CHANGE}{operation}/{to}")
}

/// The same operation can be taken back again after an attempt that failed.
fn back(operation: &str, to: &str) -> String {
    let attempt = uuid::Uuid::new_v4().simple();
    format!("{CHANGE}{operation}/back/{attempt}/{to}")
}

/// The first session is held. Nothing leaves it, and nobody changes its messages.
pub struct Held {
    changes: Arc<dyn Changes>,
    change: Change,
}

/// Hold the session for `change`.
async fn hold(state: &AppState, change: Change, back: Option<Back>) -> Result<Held, String> {
    let actors = state.session_maintenance.commands.actors();
    let actors = actors.ok_or(crate::core::ACTOR_REFUSAL)?;
    let command = ActorCommand {
        session: change.from.clone(),
        op: format!("transfer/{}/hold", change.name),
        rule: session::Command::HandOver {
            change: change.name.clone(),
            back,
        },
        text: None,
        request: None,
        again: false,
    };
    let answer = actors.give(command).await;
    let changes = Arc::clone(actors).changes();
    let held = Held { changes, change };
    let refused = match answer {
        Answer::Done { .. } | Answer::Repeated { .. } => return Ok(held),
        Answer::Refused(refusal) => return Err(actor_commands::reason(refusal).to_owned()),
        Answer::NotStored => actor_commands::NOT_STORED,
        Answer::Unknown => {
            held.end(false).await;
            actor_commands::NOT_STORED
        }
    };
    Err(refused.to_owned())
}

/// Hold `id` until `to` has its messages.
pub async fn begin(
    state: &AppState,
    by: &crate::prompt_origin::RequestCaller,
    (id, to, operation): (&str, &str, &str),
    (cmid, message): (String, Words),
    made_of: Option<&crate::core::session_continuation::AdmittedQueuedConsume>,
) -> Result<Held, String> {
    let made_of = made_of.map(|row| {
        let words = (row.text.clone(), row.content.clone());
        (state.hub.actor_item(id, &row.id), words)
    });
    let change = Change {
        name: there(operation, to),
        from: id.to_owned(),
        to: to.to_owned(),
        by: actor_commands::by(by),
        way: Way::There {
            cmid,
            message,
            made_of,
        },
    };
    let held = hold(state, change, None).await?;
    if let Err(error) = done("after a session is held") {
        held.end(false).await;
        return Err(error);
    }
    Ok(held)
}

impl Held {
    /// The queued messages that the other session will have. They stay the same as
    /// long as this one is held.
    pub fn carried(&self) -> Result<Vec<String>, String> {
        self.changes.carried(&self.change).map_err(|error| {
            let (session, error) = (&self.change.from, format!("{error:#}"));
            tracing::error!(session, error, "a held session cannot be read");
            actor_commands::NOT_STORED.to_owned()
        })
    }

    /// The other session gets everything. An error is why it certainly never will,
    /// and None if nobody knows. This one stays held then.
    pub async fn go(self) -> Result<(), Option<String>> {
        let moves = Arc::clone(&self.changes).take(self.change.clone()).await;
        let moved = match moves {
            Moves::Moved => Ok(()),
            Moves::Unknown => return Err(None),
            Moves::Refused(reason) => Err(Some(refused(reason))),
        };
        let _ = done("after a session took over");
        self.end(moved.is_ok()).await;
        moved
    }

    /// Nobody waits longer than [`PATIENCE`] for this, but it goes on. What fails for
    /// good is finished by the next request for the session, or by the next start.
    pub async fn end(&self, moved: bool) {
        let (changes, change) = (Arc::clone(&self.changes), self.change.clone());
        let ended = tokio::spawn(async move {
            let session = &change.from;
            for tried in 0..TRIES {
                let Err(error) = changes.end(&change.name, session, moved).await else {
                    return;
                };
                let error = format!("{error:#}");
                tracing::warn!(session, error, "a session stays held for a change");
                tokio::time::sleep(wait(tried)).await;
            }
            tracing::error!(session, "a session is held until somebody uses it again");
        });
        let _ = tokio::time::timeout(PATIENCE, ended).await;
    }
}

/// Whether the new agent of an actor's session may begin at an actor too. If not,
/// the session is back in the Hub.
pub(super) async fn can_go(state: &AppState, id: &str, context: &Context) -> Result<bool, String> {
    let next = context.next_agent.as_ref().ok_or("There is no new agent")?;
    if session_births::offered(state, &next.provider).await {
        return Ok(true);
    }
    bring_back(state, id).await.map(|()| false)
}

/// Its queue goes to a new session of the Hub.
pub(super) async fn bring_back(state: &AppState, id: &str) -> Result<(), String> {
    let returns = state.session_maintenance.returns.get();
    let returns = returns.ok_or(crate::core::ACTOR_REFUSAL)?;
    returns.bring_back(state, id).await
}

/// A prompt with another agent for a session of an actor.
pub(super) struct Going<'a> {
    pub from: &'a crate::core::SessionMeta,
    pub to: &'a str,
    pub sources: &'a [Source],
    pub words: Words,
    pub made_of: Option<&'a crate::core::session_continuation::AdmittedQueuedConsume>,
}

/// Both sessions are with their actors. `delivery` says how it ended. If the new
/// agent can only begin in the Hub, the session is there again, and nothing else
/// has happened.
pub(super) async fn go_there(
    state: &Arc<AppState>,
    auth: &AuthenticatedProductRequest,
    going: Going<'_>,
    context: &mut Context,
    delivery: &mut Delivery,
) -> Result<Option<SessionInfo>, String> {
    let id = going.from.id.as_str();
    let cmid = format!("context-{}", delivery.operation);
    let way = (id, going.to, delivery.operation.as_str());
    let words = (cmid.clone(), going.words.clone());
    let held = match begin(state, &auth.caller, way, words, going.made_of).await {
        Ok(held) => held,
        Err(error) => {
            preparation_failed(state, id, context, delivery, error).await?;
            return Ok(None);
        }
    };
    let prepared = prepare_target(state, auth, id, context, delivery, true);
    let failed = match Box::pin(prepared).await {
        Ok(base) => {
            let over = go_over(state, auth, going, (held, base, cmid), context, delivery);
            return Box::pin(over).await.map(|()| None);
        }
        Err(Unprepared::OnlyInTheHub(reason)) => {
            tracing::info!(session = id, reason, "a new agent begins in the Hub");
            held.end(false).await;
            match bring_back(state, id).await {
                Ok(()) => return owned(state, &auth.principal, id).map(Some),
                Err(error) => error,
            }
        }
        Err(Unprepared::Failed(error)) => {
            held.end(false).await;
            error
        }
    };
    preparation_failed(state, id, context, delivery, failed).await?;
    Ok(None)
}

/// The new session is there, and the first one is held.
async fn go_over(
    state: &Arc<AppState>,
    auth: &AuthenticatedProductRequest,
    going: Going<'_>,
    (held, workspace_base, cmid): (Held, Option<String>, String),
    context: &mut Context,
    delivery: &mut Delivery,
) -> Result<(), String> {
    let (id, to) = (going.from.id.as_str(), going.to);
    let ready = async {
        let mut target = Context {
            revision: 1,
            sources: context.sources.clone(),
            delivery: Some(delivery.clone()),
            workspace_base,
            injection: Some(Injection {
                cmid,
                sources: going.sources.to_vec(),
                follows_first_prompt: true,
            }),
            carried_queue_ids: held.carried()?,
            ..Context::default()
        };
        advance_applied(&mut target)?;
        save(state, to, &target).await?;
        lineage::record_replace_edge(state, to, going.from, &target).await?;
        if let Some(refusal) = client_commands::actor::fence_refusal(state, to) {
            return Err(refusal.to_owned());
        }
        done("after the new session is prepared")?;
        Ok::<_, String>(target)
    };
    let target = match ready.await {
        Ok(target) => target,
        Err(error) => {
            held.end(false).await;
            return preparation_failed(state, id, context, delivery, error).await;
        }
    };
    match held.go().await {
        Ok(()) => state.hub.promote_trigger_if_person(to, &auth.caller),
        Err(Some(refused)) => {
            return preparation_failed(state, id, context, delivery, refused).await;
        }
        Err(None) => {
            // Only this message may leave, if it was stored. The next start knows.
            delivery.state = "unknown".into();
            delivery.error = Some(actor_commands::UNKNOWN.into());
            context.delivery = Some(delivery.clone());
            return save(state, id, context).await;
        }
    }
    done("after the change ended")?;
    let links = delivered_links(state, going.sources);
    accept(state, id, to, context, target, links, delivery).await?;
    retire_source(state, id, context, delivery).await;
    Ok(())
}

fn refused(reason: Reason) -> String {
    let text = match reason {
        Reason::Trashed | Reason::Reserved => {
            "The other session is in the Trash, or something else changes it. Nothing was sent."
        }
        _ => NOT_TAKEN,
    };
    text.to_owned()
}

/// Give everything back to the session that had it before the change. The first
/// message comes back as text, and is not in any queue then.
pub(super) async fn take_back(
    state: &AppState,
    by: &crate::prompt_origin::RequestCaller,
    (id, source, operation): (&str, &str, &str),
    cmid: &str,
    target: &crate::session_context::Context,
) -> Result<Words, String> {
    let change = Change {
        name: back(operation, source),
        from: id.to_owned(),
        to: source.to_owned(),
        by: actor_commands::by(by),
        way: Way::Back {
            cmid: cmid.to_owned(),
        },
    };
    let only = Back {
        message: cmid.to_owned(),
        carried: target.carried_queue_ids.clone(),
    };
    let held = hold(state, change, Some(only)).await?;
    if let Err(error) = done("after a session is held") {
        held.end(false).await;
        return Err(error);
    }
    let words = match held.changes.words(id, cmid) {
        Ok(Some(words)) => words,
        lost => {
            let error = lost.err().map(|error| format!("{error:#}"));
            tracing::error!(session = id, error, "a message cannot be read");
            held.end(false).await;
            return Err(actor_commands::NOT_STORED.to_owned());
        }
    };
    let moves = Arc::clone(&held.changes).take(held.change.clone()).await;
    match moves {
        Moves::Moved => {}
        Moves::Unknown => return Err(actor_commands::UNKNOWN.to_owned()),
        Moves::Refused(reason) => {
            held.end(false).await;
            return Err(refused(reason));
        }
    }
    let _ = done("after a session took over");
    // The messages are back, so only the receipt is left. The hold stays until then.
    let mut tried = 0;
    while let Err(error) = returned(state, id, source, &words).await {
        tracing::warn!(
            session = id,
            error,
            "the receipt of a change is not written"
        );
        tried += 1;
        if tried == RECEIPT_TRIES {
            return Err(UNFINISHED.to_owned());
        }
        tokio::time::sleep(wait(tried)).await;
    }
    let _ = done("after the first receipt");
    held.end(true).await;
    Ok(words)
}

/// A change that has not ended in both sessions: the source is held for it, or the
/// other session, which has answered, has not heard that it ended.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Left {
    /// None if the source is gone, or continues with something else.
    from: Option<String>,
    to: String,
    name: String,
}

impl Left {
    /// `session` is held for it.
    fn held(session: &str, name: String) -> Self {
        let to = name.rsplit('/').next().unwrap_or_default().to_owned();
        let from = Some(session.to_owned());
        Self { from, to, name }
    }

    /// `session` has answered it.
    fn answered(state: &AppState, session: &str, name: String) -> Self {
        let from = source_of(state, session, &name);
        let to = session.to_owned();
        Self { from, to, name }
    }

    fn parts(&self) -> impl Iterator<Item = &str> {
        self.from.as_deref().into_iter().chain([self.to.as_str()])
    }
}

/// What earlier changes left open that one of `ours` took part in.
fn left_in(state: &AppState, changes: &dyn Changes, ours: &[&str]) -> anyhow::Result<Vec<Left>> {
    // The other part of a change is the session before or the one after.
    let mut parts: Vec<String> = Vec::new();
    for &id in ours {
        parts.push(id.to_owned());
        let context = crate::session_context::read(&state.hub, id).map_err(anyhow::Error::msg)?;
        parts.extend(context.delivery.map(|delivery| delivery.session_id));
        let info = state.hub.session_info(id);
        parts.extend(info.and_then(|info| info.meta.continued_from));
    }
    parts.sort();
    parts.dedup();
    let mut left = Vec::new();
    for id in parts.iter().filter(|id| state.hub.is_actor_session(id)) {
        left.extend(changes.change_of(id)?.map(|name| Left::held(id, name)));
        let answered = changes.open_in(id)?.into_iter();
        left.extend(answered.map(|name| Left::answered(state, id, name)));
    }
    left.retain(|left| left.parts().any(|id| ours.contains(&id)));
    Ok(left)
}

fn changes_of(state: &AppState) -> Option<Arc<dyn Changes>> {
    let actors = state.session_maintenance.commands.actors()?;
    Some(Arc::clone(actors).changes())
}

/// Whether [`resume`] has something to do. If nobody can tell, it finds out.
pub(super) fn is_open(state: &AppState, ours: &[&str]) -> bool {
    let changes = changes_of(state);
    changes.is_some_and(|it| left_in(state, &*it, ours).map_or(true, |left| !left.is_empty()))
}

/// Finish what earlier requests could not finish, like the start does. The caller
/// has the write lock of each of `ours`, so no request works on a change of
/// theirs.
pub(super) async fn resume(state: &Arc<AppState>, ours: &[&str]) -> Result<(), String> {
    let Some(changes) = changes_of(state) else {
        return Ok(());
    };
    let not_stored = |error: &dyn std::fmt::Display| {
        tracing::error!(sessions = ?ours, %error, "a change of the agent stays open");
        actor_commands::NOT_STORED.to_owned()
    };
    let left = left_in(state, &*changes, ours).map_err(|error| not_stored(&error))?;
    let mut locks = Vec::new();
    for id in left.iter().flat_map(Left::parts) {
        if ours.contains(&id) || locks.iter().any(|(locked, _)| locked == id) {
            continue;
        }
        // Waiting could block both: the source is locked first, and this may be it.
        let Ok(lock) = write_lock(id).try_lock_owned() else {
            return Err(BUSY.to_owned());
        };
        locks.push((id.to_owned(), lock));
    }
    for left in left.iter().filter(|left| left.from.is_some()) {
        let decided = changes.decided(&left.name).await;
        decided.map_err(|error| not_stored(&error))?;
    }
    finish(state, &*changes, left)
        .await
        .map_err(|error| not_stored(&error))
}

/// The session refused a command because a change holds it. If nobody works on that
/// change any more, finish it in the background. The refused command is not repeated.
/// Says whether this looks now.
pub(in crate::server) fn look_again(state: &Arc<AppState>, id: &str) -> bool {
    let mut looks = LOOKS.lock();
    looks.retain(|_, at| at.elapsed() < SPACING);
    if looks.contains_key(id) {
        return false;
    }
    looks.insert(id.to_owned(), Instant::now());
    let (state, id) = (Arc::clone(state), id.to_owned());
    tokio::spawn(async move {
        // Whoever has the lock works on it.
        if let Ok(_guard) = write_lock(&id).try_lock_owned() {
            // The reason of a failure is in the log.
            let _ = resume(&state, &[&id]).await;
        }
    });
    true
}

/// Finish all of them, and say why one of them could not be. It is decided for each
/// whether the other session took it.
async fn finish(
    state: &Arc<AppState>,
    changes: &dyn Changes,
    mut left: Vec<Left>,
) -> Result<(), String> {
    left.sort();
    left.dedup();
    let mut failed = Ok(());
    for Left { from, to, name } in left {
        let finished = match &from {
            Some(from) => settle_one(state, changes, from, &name).await,
            None => (changes.end(&name, &to, false).await).map_err(|error| format!("{error:#}")),
        };
        if let Err(error) = finished {
            tracing::error!(from, to, name, error, "a change of the agent stays open");
            failed = Err(error);
        }
    }
    failed
}

/// The receipt of the new session keeps the message, before its actor lets it go.
/// It can be repeated, also when nobody knows whether it was written.
async fn returned(
    state: &AppState,
    id: &str,
    source: &str,
    (text, content): &Words,
) -> Result<(), String> {
    let mut target = crate::session_context::read(&state.hub, id)?;
    let delivery = target.delivery.as_mut().ok_or("There is no receipt")?;
    if delivery.state == cancel::CANCELLED {
        return Ok(());
    }
    delivery.state = cancel::CANCELLED.into();
    delivery.returned = Some(crate::session_context::Returned {
        source_session_id: source.to_owned(),
        text: text.clone(),
        content: content.clone(),
    });
    // The settlement retires the new session, also after a start.
    delivery.source_kept = Some(settlement::MOVING.to_owned());
    target.injection = None;
    target.carried_queue_ids.clear();
    advance_applied(&mut target)?;
    let store = state.store.as_ref().ok_or("Context storage unavailable")?;
    let key = crate::session_context::key(id);
    let known = state.hub.setting(&key).ok_or("There is no receipt")?;
    let receipt = serde_json::to_value(&target).map_err(|error| error.to_string())?;
    let written = store
        .take_back_continuation(id, &key, &known, &receipt)
        .await;
    let written = written.map_err(|error| {
        let error = format!("{error:#}");
        tracing::error!(session = id, error, "a receipt was not written");
        "Context storage unavailable"
    })?;
    if !written {
        return Err("Context changed; refresh before trying again".to_owned());
    }
    state.hub.take_back_continuation(id, key, receipt);
    state.hub.context_state_changed(id);
    crate::session_context::announce(&state.hub, id, &target);
    Ok(())
}

/// End the changes that an earlier process left open: a session that took one has
/// it, and any other change is given up. Nothing is given to anybody, and no session
/// of the actors is shown yet.
pub async fn settle(state: &Arc<AppState>, changes: &dyn Changes) {
    let known = changes.held().and_then(|held| Ok((held, changes.open()?)));
    let (held, answered) = match known {
        Ok(known) => known,
        Err(error) => {
            let error = format!("{error:#}");
            tracing::error!(error, "nobody knows which sessions are held");
            return;
        }
    };
    let mut left: Vec<_> = held
        .into_iter()
        .map(|(id, name)| Left::held(&id, name))
        .collect();
    let answered = answered.into_iter();
    left.extend(answered.map(|(id, name)| Left::answered(state, &id, name)));
    // One that has no hold, or whose hold has ended.
    for (id, _) in state.hub.awaited_actors() {
        if let Err(error) = original_hears(state, &id).await {
            tracing::error!(session = id, error, "a receipt says too little");
        }
        let context = crate::session_context::read(&state.hub, &id);
        let delivery = context.ok().and_then(|context| context.delivery);
        let delivery = delivery.filter(|it| is_undecided(it) && it.session_id != id);
        left.extend(delivery.map(|it| Left::held(&id, there(&it.operation, &it.session_id))));
    }
    // Each failure is in the log, and the next request finishes that one.
    let _ = finish(state, changes, left).await;
}

fn is_undecided(delivery: &Delivery) -> bool {
    matches!(delivery.state.as_str(), "preparing" | "unknown")
}

/// The session that `name` holds or has held.
fn source_of(state: &AppState, to: &str, name: &str) -> Option<String> {
    let operation = name.strip_prefix(CHANGE)?.split('/').next()?;
    let context = |id: &str| crate::session_context::read(&state.hub, id).ok();
    let is = |id: &str, other: &str| {
        let delivery = context(id).and_then(|context| context.delivery);
        delivery.is_some_and(|it| it.operation == operation && it.session_id == other)
    };
    if name.contains("/back/") {
        let delivery = context(to)?.delivery?;
        return (delivery.operation == operation).then_some(delivery.session_id);
    }
    let from = state.hub.session_info(to)?.meta.continued_from?;
    is(&from, to).then_some(from)
}

/// The new session has given everything back. The receipt of the original says so
/// too, or the original would go to the Trash again.
async fn original_hears(state: &AppState, id: &str) -> Result<(), String> {
    let mut context = crate::session_context::read(&state.hub, id)?;
    let accepted = |it: &&mut Delivery| it.state == "accepted" && it.session_id != id;
    let Some(delivery) = context.delivery.as_mut().filter(accepted) else {
        return Ok(());
    };
    let new = crate::session_context::read(&state.hub, &delivery.session_id)?;
    let gave = |it: &Delivery| {
        let to = it.returned.as_ref().map(|it| it.source_session_id.as_str());
        it.state == cancel::CANCELLED && it.operation == delivery.operation && to == Some(id)
    };
    if !new.delivery.as_ref().is_some_and(gave) {
        return Ok(());
    }
    delivery.state = cancel::CANCELLED.into();
    delivery.source_trashed = false;
    delivery.source_kept = None;
    advance_applied(&mut context)?;
    save(state, id, &context).await
}

async fn settle_one(
    state: &Arc<AppState>,
    changes: &dyn Changes,
    from: &str,
    name: &str,
) -> Result<(), String> {
    let failed = |error: anyhow::Error| format!("{error:#}");
    let parts: Vec<_> = name
        .strip_prefix(CHANGE)
        .unwrap_or_default()
        .split('/')
        .collect();
    let (operation, to, is_back) = match parts[..] {
        [operation, to] => (operation, to, false),
        [operation, "back", _, to] => (operation, to, true),
        _ => return Err("a change with an unknown name".to_owned()),
    };
    if is_back {
        let taken = changes.taken(name, None).map_err(failed)?;
        let target = crate::session_context::read(&state.hub, from)?;
        let accepted = |it: &Delivery| it.operation == operation && it.state == "accepted";
        if taken && target.delivery.as_ref().is_some_and(accepted) {
            let cmid = target.injection.as_ref().map(|it| it.cmid.clone());
            let cmid = cmid.ok_or("nobody knows the message")?;
            let words = changes.words(from, &cmid).map_err(failed)?;
            let words = words.ok_or("the message is gone")?;
            returned(state, from, to, &words).await?;
        }
        changes.end(name, from, taken).await.map_err(failed)?;
        return original_hears(state, to).await;
    }
    let cmid = format!("context-{operation}");
    let taken = changes.taken(name, Some(&cmid)).map_err(failed)?;
    changes.end(name, from, taken).await.map_err(failed)?;
    let mut context = crate::session_context::read(&state.hub, from)?;
    let this = |it: &Delivery| it.operation == operation && it.session_id == to && is_undecided(it);
    let Some(mut delivery) = context.delivery.clone().filter(this) else {
        return Ok(());
    };
    delivery.error = None;
    if !taken {
        let error = INTERRUPTED.to_owned();
        return preparation_failed(state, from, &mut context, &mut delivery, error).await;
    }
    let target = crate::session_context::read(&state.hub, to)?;
    let sources = target.injection.as_ref().map(|it| it.sources.clone());
    let links = delivered_links(state, &sources.unwrap_or_default());
    accept(state, from, to, &mut context, target, links, &mut delivery).await
}

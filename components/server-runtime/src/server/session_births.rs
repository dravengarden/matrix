//! The creation of a session that begins at its actor.
//!
//! [`plan`] is called right before the registration and [`finish`] right after the
//! last setting. In between the session is one whose actor is not there yet, so it
//! takes nothing and nobody sees it. What the owner chose is worked out on a Hub
//! that exists only for that, by the same functions as for any other session.
pub(crate) mod kind;
pub mod other;
#[cfg(test)]
mod tests;

use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock},
    time::Duration,
};

use anyhow::{Context as _, Result};
use axum::{Extension, Json, extract::State};

#[cfg(any(test, feature = "test-support"))]
use crate::store::preferences::faults;

use super::{
    AppState, AuthenticatedProductRequest, NewSessionRequest, agents::policy::CONTINUATION,
    folder_defaults, peer_notices::goal_creation, session_api,
    session_api::SessionCreationInheritance, session_context, session_context::inheritance,
    session_maintenance,
};
use crate::{
    core::{Hub, QueuedMessage, SessionMark, SessionMeta, SessionRegistration, wait_reason},
    prompt_origin::{DeliveryOrigin, RequestCaller},
    server::session_actor::{import::Stays, service::SessionActors},
    session_context::NextAgent,
    session_import::PROVIDERS,
    session_rows::Gate,
    store::session_marks::births::{Plan, REASON},
    transcript::import::Gate as TranscriptGate,
};

/// Between two tries. Each only writes to the ledger.
const AGAIN: Duration = Duration::from_secs(2);

/// How long a client waits. The session exists by then, so it hears its ID in any
/// case and does not create a second one.
const PATIENCE: Duration = Duration::from_secs(10);

const OFF: &str = "it is not switched on for this Provider";

const INTERRUPTED: &str = "The creation of this session was interrupted. Nothing was sent. If it had a first prompt, that is a draft now. Check the tools and options before you send it.";

/// What a creation knows of its session beyond the request of a client.
#[derive(Clone, Debug, Default)]
pub struct Seed {
    pub title: Option<String>,
    /// Whose compatible options it takes over.
    pub inherit: Option<Box<(SessionMeta, NextAgent)>>,
    /// Chosen by hand, so they count more than any default.
    pub preferences: serde_json::Map<String, serde_json::Value>,
    /// The person may choose what costs money.
    pub by_owner: bool,
    pub drafts: Vec<QueuedMessage>,
    pub place: Place,
}

/// Where a session may begin.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Place {
    /// At an actor if a person switched it on, otherwise in the Hub.
    #[default]
    Switch,
    /// Something that only the Hub can give it follows.
    Hub,
    /// Its predecessor is with an actor. If it cannot begin at one, there is none.
    Actor,
}

/// The only draft that a session begins with.
#[must_use]
pub fn draft(session: &str, text: &str, caller: &RequestCaller) -> QueuedMessage {
    QueuedMessage {
        id: format!("seed-{session}"),
        text: text.to_owned(),
        content: Vec::new(),
        cmid: None,
        schedule: None,
        origin: Some(DeliveryOrigin::from_caller(caller)),
        initiator: None,
        explicit: None,
    }
}

/// A session that is registered in a moment.
pub struct New<'a> {
    pub registration: &'a SessionRegistration,
    /// The values of the preset.
    pub configuration: &'a BTreeMap<String, String>,
    pub inheritance: Option<&'a SessionCreationInheritance>,
    pub caller: &'a RequestCaller,
    pub prompt: Option<&'a str>,
    /// The ID of the first prompt.
    pub message: String,
    pub seed: &'a Seed,
}

/// What a creation needs of the actors.
struct Births {
    actors: Arc<dyn SessionActors>,
    sessions: Gate,
    transcripts: TranscriptGate,
    /// False after [`Source::shutdown`]. Whoever writes to the ledger holds it.
    open: Arc<tokio::sync::RwLock<bool>>,
}

/// Empty in a Controller that does not run the actors of sessions.
#[derive(Default)]
pub struct Source(OnceLock<Arc<Births>>);

impl Source {
    /// Sessions may begin at these actors from now on, if a person switched it on.
    pub fn install(
        &self,
        actors: Arc<dyn SessionActors>,
        sessions: Gate,
        transcripts: TranscriptGate,
    ) {
        let births = Births {
            actors,
            sessions,
            transcripts,
            open: Arc::new(tokio::sync::RwLock::new(true)),
        };
        assert!(self.0.set(Arc::new(births)).is_ok(), "installed twice");
    }

    /// Whether this release and this host let a session begin at an actor.
    ///
    /// # Errors
    /// Why not.
    pub fn check(&self) -> Result<()> {
        let births = self.0.get();
        let births = births.context("this Controller does not run the actors of sessions")?;
        births.sessions.check()?;
        births.transcripts.check()
    }

    /// Until this is dropped the ledger answers no creation.
    #[cfg(test)]
    pub(super) async fn silence(&self) -> tokio::sync::OwnedRwLockWriteGuard<bool> {
        let births = self.0.get().expect("it is installed");
        Arc::clone(&births.open).write_owned().await
    }

    /// Returns when no creation uses the ledger any more. The next start finishes
    /// those that are open.
    pub async fn shutdown(&self) {
        if let Some(births) = self.0.get() {
            *births.open.write().await = false;
        }
    }
}

/// Whether a session of this Provider may begin at an actor now, as far as its
/// request does not matter.
pub async fn offered(state: &AppState, provider: &str) -> bool {
    let Some(store) = state
        .store
        .as_ref()
        .filter(|_| PROVIDERS.contains(&provider))
    else {
        return false;
    };
    let on = store.beginning_at_actors().await;
    on.is_ok_and(|on| on.contains(&provider)) && state.session_maintenance.births.check().is_ok()
}

/// Why this session begins in the Hub, or None.
async fn stays(state: &AppState, new: &New<'_>) -> Result<Option<&'static str>> {
    let registration = new.registration;
    let provider = registration.provider.as_str();
    let store = state.store.as_ref().context("there is no Store")?;
    // The usual case comes first, and says nothing.
    if !PROVIDERS.contains(&provider) || !store.beginning_at_actors().await?.contains(&provider) {
        return Ok(Some(OFF));
    }
    let managed = (registration.execution_binding.as_ref())
        .is_some_and(|binding| binding.managed().is_some());
    if new.seed.place == Place::Hub {
        return Ok(Some("it gets the queue of a session of the Hub"));
    }
    if registration.system || registration.machine_id == "local" || managed {
        return Ok(Some("sessions of this kind do not move yet"));
    }
    if state.hub.has_experiment_debug_pin(&registration.id) {
        return Ok(Some("workers of experiments do not move yet"));
    }
    if state.hub.every_session_held().is_some() {
        return Ok(Some("every session is held"));
    }
    if store.restored_work_waits() {
        return Ok(Some("restored sessions wait for a person"));
    }
    Ok(None)
}

/// Everything that its actor gets.
fn write_plan(state: &AppState, new: &New<'_>) -> Result<Plan, String> {
    let New {
        registration, seed, ..
    } = new;
    let id = registration.id.as_str();
    let hub = Hub::new();
    hub.create_session((*registration).clone());
    folder_defaults::configure(state, &hub, id, new.configuration.clone())?;
    if let Some(inheritance) = new.inheritance {
        session_api::choose_for_agent(state, &hub, id, inheritance)?;
    }
    if let Some((source, selection)) = seed.inherit.as_deref() {
        let target = hub.session_info(id).ok_or("it was created")?.meta;
        inheritance::choose(state, &hub, source, &target, selection)?;
    }
    session_context::choose(&hub, id, &seed.preferences, seed.by_owner)?;
    goal_creation::queue_initial_as(
        &hub,
        id,
        new.prompt.map(str::to_owned),
        new.message.clone(),
        new.caller,
        new.inheritance,
    );
    let title = seed.title.clone().or_else(session_api::spawn_title);
    let (queue, _) = hub.queue_and_drafts(id, |_| true).unwrap_or_default();
    Ok(Plan {
        title: title.unwrap_or_else(|| registration.title.clone()),
        preferences: hub.config_preferences(id).unwrap_or_default(),
        paused: false,
        prompt: queue.into_iter().next(),
        drafts: seed.drafts.clone(),
    })
}

/// Decide where the session begins. None: in the Hub, as always. Otherwise its plan
/// is stored, and from here on only [`finish`] or a start makes it a session that
/// works. If the creation ends earlier, what was registered gets its actor too, with
/// the first prompt as a draft.
///
/// # Errors
/// Nothing was created.
pub async fn plan(state: &Arc<AppState>, new: New<'_>) -> Result<Option<Birth>, String> {
    let id = &new.registration.id;
    let failed = |error: anyhow::Error| {
        let error = format!("{error:#}");
        tracing::error!(session = id, error, "a session cannot begin at an actor");
        format!("The session was not created: {error}")
    };
    let source = &state.session_maintenance.births;
    let stays = match stays(state, &new).await.map_err(failed)? {
        // The host was changed after somebody switched it on.
        None => source.check().err().map(|error| format!("{error:#}")),
        why => why.map(str::to_owned),
    };
    if let Some(why) = stays {
        if new.seed.place == Place::Actor {
            return Err(format!("no session can begin at an actor now: {why}"));
        }
        if why != OFF {
            tracing::info!(session = id, why, "a new session begins in the Hub");
        }
        return Ok(None);
    }
    let plan = write_plan(state, &new)?;
    let births = Arc::clone(source.0.get().expect("it was checked"));
    // Before anything says that a session is with an actor, older releases have to
    // stay out.
    let opened = births.actors.open_format(&births.sessions).await;
    opened.map_err(failed)?;
    let store = state.store.clone().expect("it was asked");
    let provider = &new.registration.provider;
    (store.plan_birth(id, provider, &plan).await).map_err(failed)?;
    state.hub.await_birth(id, REASON);
    let birth = Birth {
        state: Arc::clone(state),
        births,
        session: id.clone(),
        plan: Some(plan),
    };
    #[cfg(any(test, feature = "test-support"))]
    faults::hit("after the plan of a birth").map_err(failed)?;
    Ok(Some(birth))
}

/// A session whose plan is stored.
pub struct Birth {
    state: Arc<AppState>,
    births: Arc<Births>,
    session: String,
    /// None as soon as somebody finishes it.
    plan: Option<Plan>,
}

impl Birth {
    /// The ID of the first prompt, if there is one.
    #[must_use]
    pub fn message(&self) -> Option<String> {
        self.plan.as_ref()?.prompt.as_ref()?.cmid.clone()
    }

    fn take(&mut self) -> Option<Open> {
        Some(Open {
            state: Arc::clone(&self.state),
            births: Arc::clone(&self.births),
            session: std::mem::take(&mut self.session),
            plan: self.plan.take()?,
        })
    }
}

impl Drop for Birth {
    /// The creation failed, or its caller is gone.
    fn drop(&mut self) {
        if let Some(open) = self.take() {
            tokio::spawn(open.give_up());
        }
    }
}

/// `prepare` begins with the workspace. For a session of an actor that happens when
/// the actor has it, also if the caller does not wait so long.
pub async fn finish(birth: Option<Birth>, prepare: impl FnOnce() + Send + 'static) {
    let Some(open) = birth.and_then(|mut birth| birth.take()) else {
        return prepare();
    };
    #[cfg(any(test, feature = "test-support"))]
    faults::hit("after the settings of a birth").expect("only a kill");
    let session = open.session.clone();
    if open.plan.prompt.is_some() {
        let hub = &open.state.hub;
        session_maintenance::wait(hub, &session, wait_reason::WORKSPACE);
    }
    // Nobody ends it, also not a client that goes away.
    let done = tokio::spawn(async move {
        if open.begin().await {
            prepare();
        }
    });
    if tokio::time::timeout(PATIENCE, done).await.is_err() {
        tracing::warn!(session, "the actor of a new session takes long to begin");
    }
}

/// Tell the owner what is missing, and why a first prompt is a draft.
pub fn interrupted(hub: &Hub, session: &str) {
    hub.record_session_error(session, INTERRUPTED);
}

/// Wait for the actor of a session that was just created. The caller goes on with it.
///
/// # Errors
/// It takes long. The same operation can be repeated.
pub async fn begun(hub: &Hub, session: &str) -> Result<(), String> {
    let mut left = PATIENCE;
    while let Some(reason) = hub.left_out_reason(session) {
        if left.is_zero() {
            return Err(format!(
                "The new session {session} is not ready ({reason}); retry with the same operation to finish setup"
            ));
        }
        let pause = left.min(Duration::from_millis(50));
        tokio::time::sleep(pause).await;
        left -= pause;
    }
    Ok(())
}

/// What became of the successor of a session.
#[derive(Debug, PartialEq, Eq)]
pub enum Successor {
    /// It exists, and its actor takes commands.
    Begun,
    /// Nothing was written.
    NotBegun(String),
    /// It is not finished, or nobody can tell yet. Ask again with the same ID.
    Open,
}

/// Begin the session that goes on for `source` at an actor. It can be repeated with
/// the same request at any time, also after a restart and when it had begun long
/// ago. `request` has no first prompt: the source gives that later.
pub async fn successor(
    state: &Arc<AppState>,
    auth: &AuthenticatedProductRequest,
    source: &str,
    id: &str,
    mut request: NewSessionRequest,
) -> Successor {
    let hub = &state.hub;
    let found = || match (hub.is_left_out(id), hub.session_info(id)) {
        (true, _) => Some(Successor::Open),
        (false, Some(_)) => Some(Successor::Begun),
        (false, None) => None,
    };
    if let Some(found) = found() {
        return found;
    }
    request.reserved_id = Some(id.to_owned());
    request.seed.place = Place::Actor;
    let created = session_api::api_new_session(
        State(Arc::clone(state)),
        Extension(auth.clone()),
        Json(request),
    );
    let response = CONTINUATION.scope(source.to_owned(), created).await;
    if let Some(found) = found() {
        return found;
    }
    if response.status().is_success() {
        return Successor::Open;
    }
    Successor::NotBegun(session_context::creation_error(response).await)
}

struct Open {
    state: Arc<AppState>,
    births: Arc<Births>,
    session: String,
    plan: Plan,
}

impl Open {
    /// Try until the actor has the session. False: the next start goes on.
    async fn begin(&self) -> bool {
        let (state, session) = (&self.state, self.session.as_str());
        loop {
            let error = {
                let open = self.births.open.read().await;
                if !*open {
                    return false;
                }
                let actors = &self.births.actors;
                let given = actors.give_birth(state, session, &self.plan, &self.births.transcripts);
                match given.await {
                    Ok(()) => break,
                    Err(error) => error,
                }
            };
            let stays = error.is::<Stays>();
            let error = format!("{error:#}");
            tracing::error!(session, error, stays, "a new session has no actor yet");
            if stays {
                // The same again would not help.
                let reason = format!("its creation is not finished: {error}");
                state.hub.await_birth(session, &reason);
                return false;
            }
            if self.rest().await {
                return false;
            }
        }
        state.hub.mark_session(session, SessionMark::Moved);
        state.hub.admit_left_out([session]);
        true
    }

    /// Whether the Controller stops.
    async fn rest(&self) -> bool {
        let mut stopped = self.state.shutdown.clone();
        let stopped = stopped.wait_for(|stop| *stop);
        tokio::time::timeout(AGAIN, stopped).await.is_ok()
    }

    async fn give_up(mut self) {
        let store = self.state.store.as_ref().expect("the plan is in it");
        let registered = loop {
            let session = [self.session.clone()];
            // Its registration may be on the way.
            let stored = match self.state.hub.store_barrier_for(&session) {
                Some(stored) => matches!(stored.await, Ok(Ok(true))),
                None => true,
            };
            let dropped = match stored {
                true => store.drop_birth(&self.session).await,
                false => Err(anyhow::anyhow!("the Store takes nothing")),
            };
            match dropped {
                Ok(dropped) => break !dropped,
                Err(error) => {
                    let (session, error) = (&self.session, format!("{error:#}"));
                    tracing::error!(session, error, "a plan without a session stays");
                }
            }
            if self.rest().await {
                return;
            }
        };
        if registered {
            self.plan = self.plan.interrupted();
            if self.begin().await {
                interrupted(&self.state.hub, &self.session);
            }
        } else {
            self.state.hub.forget_birth(&self.session);
        }
    }
}

//! Title and options of a session that an actor has. The actor stores them
//! first; the worker and the clients hear of them after that.
use serde_json::{Map, Value};

use super::{
    AppState, CommandOutcome, ProductPrincipal,
    actor_commands::{self, ActorCommand, Answer},
};
use crate::{core::Hub, matrix_session_rules::session::Command};

const NOT_STORED: &str =
    "The settings of this session cannot be reached now. Nothing was changed; try again shortly.";
const UNKNOWN: &str =
    "It is not known whether this change was stored. Look at the setting before you try again.";

/// Why nothing goes on.
#[derive(Debug, PartialEq, Eq)]
pub enum Unstored {
    Refused(&'static str),
    Unknown,
}

impl Unstored {
    #[must_use]
    pub const fn reason(&self) -> &'static str {
        match self {
            Self::Refused(reason) => reason,
            Self::Unknown => UNKNOWN,
        }
    }
}

async fn give(state: &AppState, session: &str, op: String, rule: Command) -> Result<(), Unstored> {
    let command = ActorCommand {
        session: session.to_owned(),
        op,
        rule,
        text: None,
        request: None,
        again: false,
    };
    match state.session_maintenance.commands.give(command).await {
        Answer::Done { .. } | Answer::Repeated { .. } => Ok(()),
        Answer::Refused(refusal) => Err(Unstored::Refused(actor_commands::reason(refusal))),
        Answer::NotStored => Err(Unstored::Refused(NOT_STORED)),
        Answer::Unknown => Err(Unstored::Unknown),
    }
}

fn request() -> String {
    format!("request/{}", uuid::Uuid::new_v4().simple())
}

/// Give a choice to the actor of the session, and what it chose before. None:
/// the session has no actor, and nothing was stored.
///
/// # Errors
/// Why the choice cannot be stored, for a person.
pub async fn store(
    state: &AppState,
    session: &str,
    config_id: &str,
    value: &Value,
    by_owner: bool,
) -> Result<Option<Value>, String> {
    let hub = &state.hub;
    if !hub.is_actor_session(session) {
        return Ok(None);
    }
    let supervisor = &state.supervisor;
    let needs_idle = supervisor.check_managed_config_option(session, config_id, value)?;
    let mut marks = Map::new();
    if by_owner {
        crate::managed_config::record_owner_preference(&mut marks, config_id);
    }
    let rule = Command::Configure {
        selection: Hub::selection(config_id, value, by_owner),
        marks,
        needs_idle,
    };
    let before = hub.config_preferences(session).unwrap_or_default();
    let stored = give(state, session, request(), rule).await;
    stored.map_err(|why| why.reason().to_owned())?;
    Ok(Some(before))
}

/// Give a new title to the actor.
///
/// # Errors
/// Why it is not stored, for a person.
pub async fn rename(state: &AppState, session: &str, title: &str) -> Result<(), String> {
    let title = Hub::clean_title(title)?;
    let rule = Command::Rename { title, only: None };
    let stored = give(state, session, request(), rule).await;
    stored.map_err(|why| why.reason().to_owned())
}

/// The session of a rename that comes as a change of the synchronized titles.
pub fn renamed<'a>(sync: &str, name: &str, args: &'a Value) -> Option<&'a str> {
    let rename = sync == "title" && name == "rename";
    args.get("session_id").filter(|_| rename)?.as_str()
}

/// Such a rename. None: it is not allowed or not valid, which the way of the
/// Hub tells the client.
pub async fn sync_rename(
    state: &AppState,
    principal: &ProductPrincipal,
    session: &str,
    (id, args): (String, &Value),
) -> Option<bool> {
    let hub = &state.hub;
    let owner = hub.session_info(session)?.meta.owner_user_id;
    if !principal.can_mutate(owner.as_deref()) {
        return None;
    }
    let title = Hub::clean_title(args.get("title")?.as_str()?).ok()?;
    let rule = Command::Rename { title, only: None };
    // A repeat only confirms: another title may have come after it.
    let stored = give(state, session, format!("client/rename/{id}"), rule).await;
    let Err(why) = stored else {
        hub.confirm_rename(id);
        return Some(true);
    };
    let reason = why.reason();
    if why != Unstored::Unknown {
        hub.command_result("", &id, CommandOutcome::Rejected, reason);
    }
    hub.broadcast_error(None, reason.to_owned());
    Some(false)
}

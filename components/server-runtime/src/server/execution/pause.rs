//! The pause of maintenance for a session whose queue an actor has. It is set
//! before anything of the session changes, so that a session that cannot be
//! paused goes on working and the operator hears why.
use crate::{
    matrix_session_rules::session::Command as Rule,
    server::{
        AppState,
        actor_commands::{self, ActorCommand, Answer},
    },
};

/// Pause the queue at its actor. A session of the Hub is not asked here.
///
/// # Errors
/// When it is not certain that the queue is paused.
pub async fn pause_actor(state: &AppState, session: &str) -> Result<(), String> {
    if !state.hub.is_actor_session(session) {
        return Ok(());
    }
    let command = ActorCommand {
        session: session.to_owned(),
        // Never that of the maintenance: a repeat of it must pause again after
        // somebody let the queue go on.
        op: format!("maintenance/{}", uuid::Uuid::new_v4()),
        rule: Rule::Pause { on: true },
        text: None,
        request: None,
        again: false,
    };
    let why = match state.session_maintenance.commands.give(command).await {
        Answer::Done { .. } => return Ok(()),
        Answer::Refused(refusal) => actor_commands::reason(refusal),
        Answer::NotStored => "its queue cannot be reached now",
        Answer::Unknown | Answer::Repeated { .. } => {
            "it is not known whether its queue took the pause"
        }
    };
    Err(format!(
        "The session could not be paused for maintenance: {why}. Nothing else was changed; repeat the same request"
    ))
}

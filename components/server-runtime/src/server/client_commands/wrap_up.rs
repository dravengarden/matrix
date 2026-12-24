//! Wrap-up in a session whose queue an actor has: the message goes first, and the
//! agent is asked to end its turn. The hint is only sent for the turn that the
//! client saw, and only while that message is the first one. If it is lost, the
//! message waits for the end of the turn as any other.
use super::{
    actor::{Admission, Place, fence_refusal, submit},
    *,
};
use crate::{
    core::WrapUpFollowUp,
    matrix_session_rules::session::Command as Rule,
    prompt_origin::RequestCaller,
    send_delivery::DeliveryTarget,
    server::{
        actor_commands::{self, ActorCommand, Answer},
        send_delivery,
    },
};

#[derive(Debug, PartialEq, Eq)]
pub enum Wrapped {
    /// It waits as the first one. `hinted` says whether the agent was asked.
    Queued {
        hinted: bool,
    },
    Dispatched,
    /// Taken before. Nothing was done now.
    Repeated,
    Refused(&'static str),
    /// There is no such row any more.
    Missing,
    NotStored,
    Unknown,
}

/// The agent hears of it while the message still waits as the first one.
fn hint(
    state: &AppState,
    session: &str,
    follow_up: WrapUpFollowUp<'_>,
    target: Option<&DeliveryTarget>,
) -> Wrapped {
    if !state.hub.actor_offers_next(session, follow_up) {
        return Wrapped::Dispatched;
    }
    let follow_up = Some(follow_up);
    let hinted = send_delivery::try_wrap_up_hint_for_follow_up(state, session, target, follow_up);
    Wrapped::Queued { hinted }
}

/// A new message. The caller has checked who sends it and what it contains.
pub async fn new_message(
    state: &Arc<AppState>,
    caller: &RequestCaller,
    session: &str,
    text: (String, Vec<serde_json::Value>),
    cmid: String,
    target: Option<&DeliveryTarget>,
) -> Wrapped {
    match submit(
        state,
        caller,
        session,
        text,
        Some(cmid.clone()),
        Place::First,
    )
    .await
    {
        Admission::Accepted => {
            crate::server::colocated_preparation::retry_admitted(state, session);
            hint(state, session, WrapUpFollowUp::Cmid(&cmid), target)
        }
        Admission::Repeated => Wrapped::Repeated,
        Admission::Refused(reason) => Wrapped::Refused(reason),
        Admission::NotStored => Wrapped::NotStored,
        Admission::Unknown => Wrapped::Unknown,
    }
}

/// A row that waits already. `id` is what clients call it.
pub struct Row<'a> {
    pub id: &'a str,
    /// The message ID that the prompt of a draft gets.
    pub cmid: Option<&'a str>,
    pub token: Option<String>,
}

pub async fn row(
    state: &Arc<AppState>,
    caller: &RequestCaller,
    session: &str,
    row: Row<'_>,
    target: Option<&DeliveryTarget>,
) -> Wrapped {
    if let Some(refusal) = fence_refusal(state, session) {
        return Wrapped::Refused(refusal);
    }
    let item = state.hub.actor_item(session, row.id);
    let command = ActorCommand {
        session: session.to_owned(),
        op: match row.cmid {
            Some(cmid) => format!("client/wrap-up/{cmid}"),
            None => format!("request/{}", uuid::Uuid::new_v4().simple()),
        },
        rule: Rule::WrapUp {
            id: item.clone(),
            cmid: row.cmid.map(str::to_owned),
            by: actor_commands::by(caller),
            token: row.token,
        },
        text: None,
        request: None,
        again: false,
    };
    match state.session_maintenance.commands.give(command).await {
        Answer::Done { sent: true, .. } => Wrapped::Dispatched,
        Answer::Done { .. } => hint(state, session, WrapUpFollowUp::RowId(&item), target),
        Answer::Repeated { .. } => Wrapped::Repeated,
        Answer::Refused(crate::matrix_session_rules::session::Refusal::Missing) => Wrapped::Missing,
        Answer::Refused(refusal) => Wrapped::Refused(actor_commands::reason(refusal)),
        Answer::NotStored => Wrapped::NotStored,
        Answer::Unknown => Wrapped::Unknown,
    }
}

/// A queued row, for the HTTP route. The Hub refuses for the same reasons; the
/// rest of them are among the rules.
pub async fn queued(
    state: &Arc<AppState>,
    caller: &RequestCaller,
    session: &str,
    id: &str,
    asked: send_delivery::WrapUpQueuedRequest,
) -> Response {
    let refuse = |reason: &str| (StatusCode::CONFLICT, reason.to_owned()).into_response();
    if crate::session_context::pending(&state.hub, session) {
        return refuse("Context changes are pending; send from the Composer or cancel the switch.");
    }
    let Some(info) = state.hub.session_info(session) else {
        return (StatusCode::NOT_FOUND, "unknown session").into_response();
    };
    if let Some(reason) = provider_accounts::controls::parked_reason(&state.accounts, &info.meta) {
        return refuse(&reason);
    }
    if !session_maintenance::execution_target_connected(state, &info.meta) {
        return refuse(session_maintenance::TARGET_WAIT_REASON);
    }
    let row_asked = Row {
        id,
        cmid: None,
        token: asked.editing_token,
    };
    row(state, caller, session, row_asked, asked.target.as_ref())
        .await
        .into_response()
}

impl Wrapped {
    /// The answer of the HTTP routes, as for a session of the Hub.
    pub fn into_response(self) -> Response {
        let taken = |status: &str, hinted: bool| {
            let body =
                serde_json::json!({"status": status, "delivery": "wrap_up", "hinted": hinted});
            (StatusCode::ACCEPTED, Json(body)).into_response()
        };
        match self {
            Self::Queued { hinted } => taken("queued", hinted),
            Self::Dispatched => taken("dispatched", false),
            Self::Repeated => taken("already_accepted", false),
            Self::Refused(reason) => (StatusCode::CONFLICT, reason).into_response(),
            Self::Missing => {
                (StatusCode::NOT_FOUND, "queued message no longer exists").into_response()
            }
            Self::NotStored => {
                (StatusCode::SERVICE_UNAVAILABLE, actor_commands::NOT_STORED).into_response()
            }
            Self::Unknown => {
                (StatusCode::SERVICE_UNAVAILABLE, actor_commands::UNKNOWN).into_response()
            }
        }
    }
}

//! Notices that an earlier process handed over and that nobody answered. Their stored
//! record is the only place that says so. Once the Machine has told what it has, each is
//! in the transcript or becomes a draft. None is sent from here.
use std::future::Future;

use super::teardown::finish_parked_notice;
use super::{NoticeDeliveryState, is_runtime_ledger_notice_cmid, strip_prompt_preamble_and_text};
use crate::core::{HandoffOwner, Hub, SessionMeta, WorkOwner};
use crate::store::{
    CallNoticeDelivery, PersistedInFlightRow, Store, parse_persisted_in_flight_state,
    persisted_in_flight_key,
};

const REASON: &str =
    "Matrix stopped before it knew whether this notice was delivered; retained as draft";

/// The ends that put the text elsewhere: a draft, or what a person or its source did.
const PLACED: [&str; 4] = [
    "execution_recovery_parked",
    "owner_withdrawn",
    "withdrawn",
    "handed_off",
];

#[derive(serde::Deserialize)]
struct Handoff {
    cmid: Option<String>,
    content: Vec<serde_json::Value>,
    #[serde(default)]
    dispatch_boot_id: Option<String>,
}

pub(super) fn records(hub: &Hub, session: &str) -> Vec<PersistedInFlightRow> {
    let stored = hub.setting(&persisted_in_flight_key(session));
    parse_persisted_in_flight_state(stored.as_ref()).prompts
}

/// Settle what can be decided. True when nothing is left to look at again.
///
/// `owner`: what is known about the worker of a session. It has to answer
/// [`HandoffOwner::Unknown`] while the Machine is not connected. `echoed`: whether the
/// stored transcript shows a message ID.
pub async fn recover_unanswered_notices<F>(
    hub: &Hub,
    store: &Store,
    owner: impl Fn(&SessionMeta) -> HandoffOwner,
    echoed: impl Fn(String, String) -> F,
) -> bool
where
    F: Future<Output = anyhow::Result<bool>>,
{
    let mut done = true;
    for session in hub.session_list() {
        for row in records(hub, &session.id) {
            let Ok(handoff) = serde_json::from_value::<Handoff>(row.prompt.clone()) else {
                continue;
            };
            let ours = handoff.dispatch_boot_id.as_deref() == Some(hub.boot_id());
            let Some(cmid) = handoff.cmid.filter(|id| is_runtime_ledger_notice_cmid(id)) else {
                continue;
            };
            // An actor hears of its own.
            if ours || hub.work_owner(&session.id) == WorkOwner::Actor {
                continue;
            }
            let decided = || {
                hub.work_owner(&session.id) == WorkOwner::Hub
                    && !hub.is_left_out(&session.id)
                    && !hub.misses_output(&session.id)
                    && !owner(&session).may_have_any()
                    && records(hub, &session.id).contains(&row)
            };
            let notice = (row.command_id.clone(), cmid, handoff.content);
            done &= decided() && settle(hub, store, &session.id, notice, &echoed, decided).await;
        }
    }
    done
}

/// Whether the text of the notice is somewhere else than in the record of `command`. Any
/// end that does not say so leaves the question to the transcript.
fn has_its_place(delivery: &CallNoticeDelivery, command: &str) -> bool {
    let of_another = (delivery.dispatch_command_id.as_deref()).is_some_and(|id| id != command);
    let placed = match delivery.state {
        // Queued again, or about to be.
        NoticeDeliveryState::Enqueued => delivery.dispatch_started_at_ms.is_none(),
        NoticeDeliveryState::Unknown => {
            (delivery.reason.as_deref()).is_some_and(|reason| PLACED.contains(&reason))
        }
        NoticeDeliveryState::Consumed => true,
        _ => false,
    };
    of_another || placed || delivery.echo_seq.is_some()
}

async fn settle<F>(
    hub: &Hub,
    store: &Store,
    session: &str,
    (command, cmid, content): (String, String, Vec<serde_json::Value>),
    echoed: &impl Fn(String, String) -> F,
    decided: impl Fn() -> bool,
) -> bool
where
    F: Future<Output = anyhow::Result<bool>>,
{
    let open = store
        .call_notice_by_parent_completion_id(session, &cmid)
        .await
        .map(|delivery| {
            // Without its row nobody else can show the text either.
            delivery.is_none_or(|delivery| !has_its_place(&delivery, &command))
        });
    let lost = match open {
        Ok(false) => Ok(false),
        Ok(true) => echoed(session.to_owned(), cmid.clone())
            .await
            .map(|shown| !shown),
        Err(error) => Err(error),
    };
    match lost {
        Ok(true) => {}
        Ok(false) => {
            finish_parked_notice(hub, session, command, None);
            return true;
        }
        // Without an answer the notice is neither delivered nor lost.
        Err(error) => {
            tracing::warn!(session, %error, "a notice without an answer waits for the Store");
            return false;
        }
    }
    let (text, content) = strip_prompt_preamble_and_text(hub, session, Some(&cmid), content);
    let notice = (command.clone(), text, content, cmid);
    let Some(made) = hub.park_notice_durably(session, &notice, decided).await else {
        return false;
    };
    finish_parked_notice(hub, session, command, made.then(|| REASON.to_owned()));
    true
}

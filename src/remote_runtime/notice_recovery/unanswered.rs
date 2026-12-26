//! Notices that an earlier process handed over and that nobody answered. Their stored
//! record is the only place that says so. Once the Machine has told what it has, each is
//! in the transcript or becomes a draft. None is sent from here.
use std::future::Future;
use std::time::Duration;

use super::teardown::finish_parked_notice;
use super::{NoticeDeliveryState, is_runtime_ledger_notice_cmid, strip_prompt_preamble_and_text};
use crate::core::{HandoffOwner, Hub, SessionMeta, WorkOwner};
use crate::remote_runtime::RemoteRuntime;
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
    /// Set for one that an actor sent, also in a session that is not its own any more.
    #[serde(default)]
    actor_attempt: Option<String>,
}

/// The actor of a session has the text of its notice in its ledger. Its wait ends when the
/// Machine answers, after the patience of its lane (four minutes, see `session_actor::dispatch`)
/// or after a restart. Then `session_actor::evidence` finds the notice in the transcript,
/// or the actor's own list of drafts gets it. While the session still moves to its actor,
/// nobody may change it, and the notice waits for the end of that. The Hub has a session
/// with such a record only after its actor gave it back. That refuses while a prompt is on
/// its way, and makes a draft of one that nobody can confirm. So the text has its place,
/// and only the record is left over.
const OF_ACTOR: &str = "an actor sent it, and settled it before the Hub had the session";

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
            if ours || hub.work_owner(&session.id) == WorkOwner::Actor {
                continue;
            }
            if handoff.actor_attempt.is_some() {
                ask_again(hub, &session.id, &row.command_id, OF_ACTOR);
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

/// The wait is in the log once, and each look at it comes later than the one before.
fn ask_again(hub: &Hub, session: &str, command: &str, why: &str) -> Duration {
    let waited = hub.has_waited(session, command);
    if waited.is_none() {
        tracing::warn!(session, command, why, "a notice without an answer waits");
    }
    let wait = waited.unwrap_or_default() / 2;
    wait.clamp(Duration::from_secs(1), Duration::from_secs(60))
}

/// What is left of the notices of one connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Left {
    Nothing,
    /// The round was full. The next one can begin at once.
    More,
    /// Somebody may still answer, or the Store did not. Look again after this time.
    Waits(Duration),
}

/// One round decides about so many. The rest is for the next.
const ROUND: usize = 16;

/// The same after a Machine came back, for the notices that went out on an earlier
/// connection, of this process or another. What this connection carries itself is not
/// among them, unless the worker that accepted it has ended: [`Hub::notice_left`] says
/// when to look again.
///
/// The transcript is searched without a lock. The last look and the write of the draft
/// hold the commit lock of the session, as every other change of its queue does until its
/// write is stored. Without it, a return that is being stored could put the same notice
/// into the queue between the two.
pub async fn recover_notices_of_connection<F>(
    hub: &Hub,
    store: &Store,
    runtime: &RemoteRuntime,
    machine: &str,
    echoed: impl Fn(String, String) -> F,
) -> Left
where
    F: Future<Output = anyhow::Result<bool>>,
{
    let mut sessions = hub.session_list();
    sessions.retain(|session| session.machine_id == machine);
    let (mut asked, mut more) = (0_usize, 0_usize);
    let mut waits: Option<Duration> = None;
    for SessionMeta { id: session, .. } in sessions {
        for row in records(hub, &session) {
            let Ok(handoff) = serde_json::from_value::<Handoff>(row.prompt.clone()) else {
                continue;
            };
            let Some(cmid) = handoff.cmid.filter(|id| is_runtime_ledger_notice_cmid(id)) else {
                continue;
            };
            let command = row.command_id.clone();
            if hub.work_owner(&session) == WorkOwner::Actor || runtime.carries(&session, &command) {
                continue;
            }
            let decided = || {
                if hub.work_owner(&session) != WorkOwner::Hub || hub.is_left_out(&session) {
                    return Err("the session takes no change now");
                }
                if handoff.actor_attempt.is_some() {
                    return Err(OF_ACTOR);
                }
                if runtime.carries(&session, &command) || !records(hub, &session).contains(&row) {
                    return Err("its record has changed");
                }
                let may_have = match runtime.owner_after_repeats(&session)? {
                    // Another worker may be there by now, and never had it.
                    HandoffOwner::Reported(worker) if hub.is_left(&session, &command) => {
                        worker.crashed_drain_active
                    }
                    owner => owner.may_have_any(),
                };
                if may_have {
                    return Err("its worker may still have it");
                }
                Ok(())
            };
            if let Err(why) = decided() {
                let wait = ask_again(hub, &session, &command, why);
                waits = Some(waits.map_or(wait, |other| other.min(wait)));
                continue;
            }
            if asked == ROUND {
                more += 1;
                continue;
            }
            asked += 1;
            let notice = (command.clone(), cmid, handoff.content.clone());
            let decided = || decided().is_ok();
            if !settle(hub, store, &session, notice, &echoed, decided).await {
                let why = "the Store did not answer, or somebody else has it now";
                let wait = ask_again(hub, &session, &command, why);
                waits = Some(waits.map_or(wait, |other| other.min(wait)));
            }
        }
    }
    if more > 0 {
        tracing::warn!(
            machine,
            more,
            "notices without an answer are left for the next round"
        );
        return Left::More;
    }
    waits.map_or(Left::Nothing, Left::Waits)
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

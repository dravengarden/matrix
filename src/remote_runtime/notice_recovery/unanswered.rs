//! Notices that were handed over on an earlier connection, of this process or another, and
//! that nobody answered. Their stored record is the only place that says so. Once the
//! Machine has told what it has, each is in the transcript or becomes a draft. None is sent
//! from here.
use std::collections::HashMap;
use std::future::Future;
use std::time::Duration;

use tokio::time::Instant;

use super::teardown::finish_parked_notice;
use super::{NoticeDeliveryState, is_runtime_ledger_notice_cmid, strip_prompt_preamble_and_text};
use crate::core::{HandoffOwner, Hub, WorkOwner};
use crate::remote_runtime::RemoteRuntime;
use crate::store::{CallNoticeDelivery, PersistedInFlightRow, Store};

const REASON: &str = "The agent may already have a notice that nobody confirmed; it is retained as draft. Look in the conversation before you send it.";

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

/// What is left of the notices of one connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Left {
    Nothing,
    /// The round was full. The next one can begin at once.
    More,
    /// Somebody may still answer, or the Store did not. Look again after this time.
    Waits(Duration),
}

/// One round looks at so many records, however many sessions there are.
pub(super) const LOOKS: usize = 64;
/// And asks the Store about so many of them.
pub(super) const TRIES: usize = 16;

/// Where the looks at the notices of one connection stand. A new connection, and a worker
/// that has ended, begin a new one.
#[derive(Default)]
pub struct Look {
    /// The last record that stays, or a session that is done.
    after: Option<(String, Option<String>)>,
    /// When the next notice is due, of those that this sweep has seen.
    next: Option<Instant>,
    /// Notices that wait. Until then they leave their place to others.
    due: HashMap<(String, String), Instant>,
    /// The records that the last round looked at.
    pub(super) looked: usize,
}

impl Look {
    fn waits_until(&mut self, at: Instant) {
        self.next = Some(self.next.map_or(at, |next| next.min(at)));
    }

    /// The reason is in the log once, and each look at the notice comes later than the one
    /// before.
    fn ask_again(&mut self, hub: &Hub, key: (String, String), why: &Why) {
        let (waited, known) = hub.has_waited(&key.0, &key.1, why.0);
        if !known {
            let Why(why, error) = why;
            let (session, command) = &key;
            tracing::warn!(
                session,
                command,
                why,
                ?error,
                "a notice without an answer waits"
            );
        }
        let wait = waited.unwrap_or_default() / 2;
        let at = Instant::now() + wait.clamp(Duration::from_secs(1), Duration::from_secs(60));
        self.waits_until(at);
        self.due.insert(key, at);
    }
}

/// Settle what can be decided about the notices of this Machine that this connection does
/// not carry itself. It carries those that it sent, unless the worker that accepted one has
/// ended: [`Hub::notice_left`] says when to look again. Nobody can decide before the worker
/// of the session has repeated its events, also after a start.
///
/// A round has a fixed limit. The next one goes on behind it, and a notice that waits is
/// passed over until it is due, so that none keeps the others from their turn.
///
/// `shown`: whether the stored transcript shows a message ID, None if that is not clear. It
/// is searched without a lock. The last look and the write of the draft hold the commit
/// lock of the session, as every other change of its queue does until its write is stored.
/// Without it, a return that is being stored could put the same notice into the queue
/// between the two.
pub async fn recover_notices_of_connection<F>(
    hub: &Hub,
    store: &Store,
    runtime: &RemoteRuntime,
    machine: &str,
    look: &mut Look,
    shown: impl Fn(String, String) -> F,
) -> Left
where
    F: Future<Output = anyhow::Result<Option<bool>>>,
{
    let mut tried = 0;
    look.looked = 0;
    loop {
        // A session that was begun goes on, unless its last record is gone by now.
        let (session, last) = match &look.after {
            Some((session, Some(last))) => (Some(session.clone()), Some(last.clone())),
            Some((session, None)) => (hub.next_open_handoff(Some(session)), None),
            None => (hub.next_open_handoff(None), None),
        };
        let Some(session) = session else {
            let now = Instant::now();
            look.after = None;
            look.due.retain(|_, at| *at > now);
            let next = look.next.take();
            return next.map_or(Left::Nothing, |at| Left::Waits(at - now));
        };
        let rows = hub.handoffs_on(&session, machine);
        let begin = last.and_then(|last| rows.iter().position(|row| row.command_id == last));
        if rows.is_empty() {
            look.looked += 1;
        }
        for row in rows.into_iter().skip(begin.map_or(0, |last| last + 1)) {
            if look.looked >= LOOKS {
                return Left::More;
            }
            look.looked += 1;
            let command = row.command_id.clone();
            let key = (session.clone(), command.clone());
            let stays = Some((session.clone(), Some(command)));
            let Some(notice) = notice_of(hub, runtime, &session, &row) else {
                look.after = stays;
                continue;
            };
            if let Some(at) = look.due.get(&key).copied()
                && at > Instant::now()
            {
                look.waits_until(at);
                look.after = stays;
                continue;
            }
            let decided = || nobody_has(hub, runtime, machine, &session, &row, &notice);
            let end = match decided() {
                Err(why) => Err(Why(why, None)),
                // The next round begins with it.
                Ok(()) if tried == TRIES => return Left::More,
                Ok(()) => {
                    tried += 1;
                    let decided = || decided().is_ok();
                    settle(hub, store, &key, notice.clone(), &shown, decided).await
                }
            };
            if let Err(why) = end {
                look.ask_again(hub, key, &why);
                look.after = stays;
            } else {
                look.due.remove(&key);
            }
        }
        look.after = Some((session, None));
        if look.looked >= LOOKS {
            return Left::More;
        }
    }
}

/// Why a notice waits, and the error if there was one.
struct Why(&'static str, Option<String>);

/// The notice of a record, if somebody has to look what became of it.
fn notice_of(
    hub: &Hub,
    runtime: &RemoteRuntime,
    session: &str,
    row: &PersistedInFlightRow,
) -> Option<Notice> {
    let handoff = serde_json::from_value::<Handoff>(row.prompt.clone()).ok()?;
    let cmid = (handoff.cmid).filter(|id| is_runtime_ledger_notice_cmid(id))?;
    let elsewhere =
        hub.work_owner(session) == WorkOwner::Actor || runtime.carries(session, &row.command_id);
    (!elsewhere).then_some(Notice {
        cmid,
        content: handoff.content,
        of_actor: handoff.actor_attempt.is_some(),
    })
}

#[derive(Clone)]
struct Notice {
    cmid: String,
    content: Vec<serde_json::Value>,
    of_actor: bool,
}

/// Whether nobody can answer for the notice any more, or why that is not known.
fn nobody_has(
    hub: &Hub,
    runtime: &RemoteRuntime,
    machine: &str,
    session: &str,
    row: &PersistedInFlightRow,
    notice: &Notice,
) -> Result<(), &'static str> {
    if hub.work_owner(session) != WorkOwner::Hub || hub.is_left_out(session) {
        return Err("the session takes no change now");
    }
    if notice.of_actor {
        return Err(OF_ACTOR);
    }
    let command = &row.command_id;
    if runtime.carries(session, command) || !hub.handoffs_on(session, machine).contains(row) {
        return Err("its record has changed");
    }
    let may_have = match runtime.owner_after_repeats(session)? {
        // Another worker may be there by now, and never had it.
        HandoffOwner::Reported(worker) if hub.is_left(session, command) => {
            worker.crashed_drain_active
        }
        owner => owner.may_have_any(),
    };
    if may_have {
        return Err("its worker may still have it");
    }
    Ok(())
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
    (session, command): &(String, String),
    Notice { cmid, content, .. }: Notice,
    shown: &impl Fn(String, String) -> F,
    decided: impl Fn() -> bool,
) -> Result<(), Why>
where
    F: Future<Output = anyhow::Result<Option<bool>>>,
{
    // Without an answer the notice is neither delivered nor lost.
    let unread = |error: anyhow::Error| Why("the Store did not answer", Some(format!("{error:#}")));
    let row = store.call_notice_by_parent_completion_id(session, &cmid);
    let row = row.await.map_err(unread)?;
    // Without its row nobody else can show the text either.
    let has_its_place = row.is_some_and(|row| has_its_place(&row, command));
    if !has_its_place {
        let found = shown(session.clone(), cmid.clone()).await.map_err(unread)?;
        let found = found.ok_or(Why("the transcript does not say clearly", None))?;
        if !found {
            let (text, content) =
                strip_prompt_preamble_and_text(hub, session, Some(&cmid), content);
            let notice = (command.clone(), text, content, cmid);
            let made = hub.park_notice_durably(session, &notice, decided).await;
            let made = made.ok_or(Why("no draft could be stored, or it has changed", None))?;
            let reason = made.then(|| REASON.to_owned());
            finish_parked_notice(hub, session, command.clone(), reason);
            return Ok(());
        }
    }
    finish_parked_notice(hub, session, command.clone(), None);
    Ok(())
}

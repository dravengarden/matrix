//! Prompts that the actor of a session sends (Stage 7 of
//! `chg-n24pzc-hub-sunset`). They take the dispatcher's own way to the Machine,
//! so every gate on it holds for them as well. What becomes of one goes back to
//! the actor through here and never into the Hub's queue or drafts.
use tokio::sync::oneshot;

use super::*;
use crate::{
    matrix_session_rules::{
        queue,
        session::{Command as Rule, Stage},
    },
    prompt_origin::DeliveryOrigin,
};

/// Follows [`hub_dispatch_origin::DISPATCH_CMID_PREFIX`] in the message ID of
/// one attempt.
const ATTEMPT: &str = "actor/";

/// The reason when the message ID of an attempt is taken. What it belongs to may
/// have reached the agent, so the prompt neither leaves nor gets another ID.
pub const ATTEMPT_TAKEN: &str = "this attempt to send the prompt was made before";

/// The message ID of one attempt to send a prompt of an actor, when it has none
/// or its own belongs to something else. It is not random, so that a search
/// after a crash finds the prompt under it without a stored note.
#[must_use]
pub fn attempt_cmid(session: &str, generation: u64, epoch: u64) -> String {
    let prefix = hub_dispatch_origin::DISPATCH_CMID_PREFIX;
    format!("{prefix}{ATTEMPT}{session}/{generation}/{epoch}")
}

/// Whether a message ID has the form of [`attempt_cmid`], which no client may
/// give to a message.
#[must_use]
pub fn is_attempt_cmid(cmid: &str) -> bool {
    let rest = cmid.strip_prefix(hub_dispatch_origin::DISPATCH_CMID_PREFIX);
    rest.is_some_and(|rest| rest.starts_with(ATTEMPT))
}

/// Session, generation and epoch of an [`attempt_cmid`].
#[must_use]
pub fn attempt_parts(attempt: &str) -> Option<(&str, u64, u64)> {
    let rest = attempt.strip_prefix(hub_dispatch_origin::DISPATCH_CMID_PREFIX)?;
    let (rest, epoch) = rest.strip_prefix(ATTEMPT)?.rsplit_once('/')?;
    let (session, generation) = rest.rsplit_once('/')?;
    Some((session, generation.parse().ok()?, epoch.parse().ok()?))
}

/// What became of a prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActorPromptEnd {
    /// The Machine took it.
    Delivered,
    /// It certainly did not reach the agent. `keeps_request` as in the Hub: a
    /// person's request survives a condition that clears by itself, and no
    /// other refusal. `passes` when the Hub would keep a wait for it, or puts it
    /// back for a condition that clears by itself.
    Returned {
        reason: String,
        keeps_request: bool,
        passes: bool,
    },
    /// It certainly did not reach the agent and never will: it has nothing to
    /// say, or somebody else has settled it.
    Dropped,
    /// The same, because its message ID was retired. Its text may be nowhere else.
    Retired,
    /// Nothing was written for this attempt, because the agent showed an earlier one of
    /// the same prompt first.
    Shown,
    /// It may have reached the agent.
    Unconfirmed { reason: String },
}

pub struct ActorPrompt {
    pub text: String,
    pub content: Vec<serde_json::Value>,
    pub cmid: Option<String>,
    /// See [`attempt_cmid`].
    pub attempt: String,
    /// The actor's own number of this send.
    pub epoch: u64,
    /// A prompt of the superagent, and what must still hold when it leaves.
    pub supervision: Option<crate::superagent::DispatchContext>,
    /// A person asked for this send.
    pub requested: bool,
    pub origin: Option<DeliveryOrigin>,
    pub trigger: DeliveryOrigin,
}

/// A prompt on its way, until its end is known.
pub(super) struct Travelling {
    pub(super) epoch: u64,
    /// Every return names it, so that another prompt of the session is never
    /// taken for this one.
    pub(super) cmid: String,
    pub(super) attempt: String,
    /// The command that carries it, once the Machine's connection has it.
    pub(super) command: Option<String>,
    /// Who the prompt is from, as the dispatcher notes it.
    origin: DeliveryOrigin,
    end: oneshot::Sender<ActorPromptEnd>,
}

/// Waits for the end of a prompt. When it is dropped, the Hub forgets it.
pub struct ActorPromptWait {
    hub: Hub,
    session: String,
    epoch: u64,
    pub end: oneshot::Receiver<ActorPromptEnd>,
}

impl ActorPromptWait {
    /// The command that carries the prompt. Without one it was certainly not
    /// sent.
    #[must_use]
    pub fn command(&self) -> Option<String> {
        let travelling = self.hub.inner.actor_prompts.lock();
        let prompt = travelling.get(&self.session)?;
        (prompt.epoch == self.epoch)
            .then(|| prompt.command.clone())
            .flatten()
    }
}

impl Drop for ActorPromptWait {
    fn drop(&mut self) {
        let reason = "nobody waits for this prompt any more".to_owned();
        let end = ActorPromptEnd::Unconfirmed { reason };
        let of = Of::Epoch(self.epoch);
        self.hub.end_actor_prompt(&self.session, of, end);
    }
}

/// Which prompt ended.
#[derive(Clone, Copy, Debug)]
pub enum Of<'a> {
    Epoch(u64),
    /// By its message ID, and by the epoch if the sender knows it.
    Message(&'a str, Option<u64>),
    Command(&'a str),
    /// One that nothing carries yet: the dispatcher let go of it.
    Uncarried,
}

impl Of<'_> {
    fn is(self, prompt: &Travelling) -> bool {
        match self {
            Self::Epoch(epoch) => prompt.epoch == epoch,
            Self::Message(cmid, epoch) => {
                prompt.cmid == cmid && epoch.is_none_or(|epoch| prompt.epoch == epoch)
            }
            Self::Command(command) => prompt.command.as_deref() == Some(command),
            Self::Uncarried => prompt.command.is_none(),
        }
    }
}

impl Hub {
    fn ready_for_actor(&self, s: &Session, cmid: Option<&str>) -> bool {
        let gate = queue::Gate {
            fork_staging: self.native_fork_staging(&s.meta.id),
            ..Self::gate(s)
        };
        gate.ready(true) && self.context_allows_dispatch(&s.meta.id, cmid)
    }

    /// Whether [`Self::begin_actor_prompt`] would take this prompt now.
    #[must_use]
    pub fn takes_actor_prompt(&self, session_id: &str, cmid: Option<&str>) -> bool {
        self.inspect_session(session_id, |s| self.ready_for_actor(s, cmid)) == Some(true)
    }

    /// Take the session's slot for a prompt of its actor. The request is for
    /// the dispatcher's own path.
    ///
    /// # Errors
    /// When the Hub sees a reason to send nothing now. Nothing has changed then.
    /// [`ATTEMPT_TAKEN`] when this very attempt is on its way already.
    pub fn begin_actor_prompt(
        &self,
        session_id: &str,
        prompt: ActorPrompt,
    ) -> Result<(DispatchReq, ActorPromptWait), &'static str> {
        let ActorPrompt {
            text,
            content,
            cmid,
            attempt,
            epoch: own,
            supervision,
            requested,
            origin,
            trigger,
        } = prompt;
        let cmid = cmid.filter(|cmid| !cmid.is_empty());
        let cmid = cmid.unwrap_or_else(|| attempt.clone());
        let dispatch_origin =
            crate::prompt_origin::compute_dispatch_origin(origin.as_ref(), Some(&trigger));
        let mut sessions = self.inner.sessions.lock();
        let s = (sessions.get_mut(session_id)).ok_or("the session is not known")?;
        let on_its_way = |prompt: &Travelling| prompt.attempt == attempt;
        let travelling = self
            .inner
            .actor_prompts
            .lock()
            .get(session_id)
            .is_some_and(on_its_way);
        if travelling {
            return Err(ATTEMPT_TAKEN);
        }
        // The superagent starts no worker.
        let runs = supervision.is_none() || Self::ready(s, false);
        if !runs || !self.ready_for_actor(s, Some(&cmid)) {
            return Err("the session takes no prompt now");
        }
        Self::settle_flight(s, flight::Command::Dispatch);
        Self::note_dispatched(s, Some(&cmid));
        let epoch = s.in_flight_epoch;
        let (sender, end) = oneshot::channel();
        let travelling = Travelling {
            epoch,
            cmid: cmid.clone(),
            attempt,
            command: None,
            origin: dispatch_origin.clone(),
            end: sender,
        };
        self.note_attempt(session_id, &travelling);
        // An earlier one ended for the Hub when the slot came free.
        (self.inner.actor_prompts.lock()).insert(session_id.to_owned(), travelling);
        self.actor_takes_slot(session_id, epoch, Some(own));
        drop(sessions);
        let request = DispatchReq {
            ownership: DispatchOwnership::supervised(self, session_id, epoch, supervision),
            session_id: session_id.to_owned(),
            text,
            content,
            cmid: Some(cmid),
            explicit: requested,
            origin,
            initiator: Some(trigger.clone()),
            dispatch_origin,
            trigger,
        };
        let wait = ActorPromptWait {
            hub: self.clone(),
            session: session_id.to_owned(),
            epoch,
            end,
        };
        Ok((request, wait))
    }

    /// Whether an actor sends the prompt `cmid`, which is on its way.
    pub(in crate::core) fn actor_carries(&self, session_id: &str, cmid: &str) -> bool {
        let travelling = self.inner.actor_prompts.lock();
        (travelling.get(session_id)).is_some_and(|prompt| prompt.cmid == cmid)
    }

    /// The Machine is back. As [`Self::wake_queued_call_notice`] for the Hub's own: a
    /// notice at the head of an actor's queue may start the worker again that ended as it
    /// should, or go to the one that runs, also when it was refused before. The actor
    /// decides.
    pub fn wake_notice_of_actor(&self, session_id: &str) {
        let view = self.actor_view(session_id);
        let head = view.and_then(|view| view.queue.into_iter().next().flatten());
        let Some(notice) = head.filter(|id| crate::agent_model::is_runtime_ledger_notice_cmid(id))
        else {
            return;
        };
        if matches!(
            self.status(session_id),
            Some(Status::Exited | Status::Running)
        ) {
            let (by, row, revive) = (queue::Drain::WorkerBack, Some(notice), true);
            self.tell_actor(session_id, Rule::Drain { by, row, revive });
        }
    }

    /// The session is prepared. As [`Self::retry_resource_wait`] for the Hub's own: what
    /// its actor got while it was still starting may start the worker. The actor hears of
    /// the new status first, and decides.
    pub(crate) fn wake_prepared_actor(&self, session_id: &str) {
        let (by, row, revive) = (queue::Drain::Automatic, None, true);
        self.tell_actor(session_id, Rule::Drain { by, row, revive });
    }

    /// Whether a prompt of the session's actor is on its way.
    #[must_use]
    pub fn sends_actor_prompt(&self, session_id: &str) -> bool {
        self.inner.actor_prompts.lock().contains_key(session_id)
    }

    /// The attempt behind a prompt that is on its way under this message ID.
    pub(crate) fn actor_attempt(&self, session_id: &str, cmid: &str) -> Option<String> {
        let travelling = self.inner.actor_prompts.lock();
        let prompt = travelling.get(session_id)?;
        (prompt.cmid == cmid).then(|| prompt.attempt.clone())
    }

    /// Whether the Machine's connection may take the prompt `cmid` under this command.
    /// Not when the agent has shown an earlier attempt of it: then this one ends here.
    /// From a yes on, the command has it, and an echo between here and its bytes does
    /// not hold it back any more. Every prompt of the Hub's own may go.
    pub(crate) fn may_be_carried(&self, session_id: &str, cmid: &str, command_id: &str) -> bool {
        if !self.is_actor_session(session_id) {
            return true;
        }
        let arrived = self.actor_view(session_id).and_then(|view| view.way);
        let arrived = arrived.filter(|way| way.stage == Stage::Delivered);
        let mut sessions = self.inner.sessions.lock();
        let mut travelling = self.inner.actor_prompts.lock();
        let Some(prompt) = travelling.get_mut(session_id) else {
            drop(travelling);
            return !self.was_shown(session_id, cmid);
        };
        if prompt.cmid != cmid || prompt.command.is_some() {
            return true;
        }
        let shown = arrived.is_some_and(|way| way.sought.contains(&prompt.attempt))
            || (sessions.get(session_id)).is_some_and(|s| Self::echoed(s, cmid));
        if !shown {
            prompt.command = Some(command_id.to_owned());
            return true;
        }
        let ended = travelling.remove(session_id);
        drop(travelling);
        if let Some(prompt) = ended {
            self.let_go(&mut sessions, session_id, prompt, ActorPromptEnd::Shown);
        }
        false
    }

    /// The Machine's connection takes the prompt under this command.
    pub(crate) fn carry_actor_prompt(&self, session_id: &str, cmid: &str, command_id: &str) {
        let mut travelling = self.inner.actor_prompts.lock();
        if let Some(prompt) = travelling.get_mut(session_id)
            && prompt.cmid == cmid
        {
            prompt.command = Some(command_id.to_owned());
        }
    }

    /// The message ID that the prompt `old` gets because its own is taken: `new`,
    /// or that of the attempt for a prompt of an actor.
    ///
    /// # Errors
    /// [`ATTEMPT_TAKEN`] when the ID of the attempt is the one that is taken.
    pub fn rename_dispatch(
        &self,
        session_id: &str,
        old: &str,
        new: String,
    ) -> Result<String, &'static str> {
        let mut travelling = self.inner.actor_prompts.lock();
        let prompt = travelling.get_mut(session_id);
        let Some(prompt) = prompt.filter(|prompt| prompt.cmid == old) else {
            return Ok(new);
        };
        if prompt.attempt == old {
            return Err(ATTEMPT_TAKEN);
        }
        prompt.cmid.clone_from(&prompt.attempt);
        let renamed = prompt.cmid.clone();
        drop(travelling);
        self.rename_attempt(session_id, &renamed);
        Ok(renamed)
    }

    /// Drop a dispatch whose message ID was retired. As [`Self::clear_in_flight`], but
    /// the actor of the session hears why, so that it can keep the text.
    pub fn drop_retired_dispatch(&self, session_id: &str) {
        if !self.end_actor_prompt(session_id, Of::Uncarried, ActorPromptEnd::Retired) {
            self.clear_in_flight(session_id);
        }
    }

    /// Tell the actor what became of its prompt. False when it is not one that
    /// the actor sent: then the Hub decides, as for its own. The Hub decides
    /// about no prompt by its message ID in an actor's session.
    pub fn end_actor_prompt(&self, session_id: &str, of: Of<'_>, end: ActorPromptEnd) -> bool {
        let mut sessions = self.inner.sessions.lock();
        let ended = (self.inner.actor_prompts.lock())
            .extract_if(|session, prompt| {
                session == session_id && of.is(prompt) && {
                    // What nothing carries was not written, so the agent shows something
                    // else under this message ID: an earlier attempt, or another prompt
                    // if that is known.
                    let echo = end == ActorPromptEnd::Delivered && prompt.command.is_none();
                    let s = sessions.get(session_id);
                    let sent = s.and_then(|s| s.dispatched_origins.get(&prompt.cmid));
                    !echo || sent.is_none_or(|sent| sent.origin == prompt.origin)
                }
            })
            .next();
        let Some((_, prompt)) = ended else {
            return self.end_late(&mut sessions, session_id, of, &end);
        };
        let end = match end {
            ActorPromptEnd::Delivered if prompt.command.is_none() => ActorPromptEnd::Shown,
            end => end,
        };
        self.let_go(&mut sessions, session_id, prompt, end);
        true
    }

    /// The prompt is not on its way any more. Its actor hears why, unless nobody listens.
    fn let_go(
        &self,
        sessions: &mut HashMap<String, Session>,
        session_id: &str,
        prompt: Travelling,
        end: ActorPromptEnd,
    ) {
        if end == ActorPromptEnd::Shown {
            self.note_shown(session_id);
        }
        if end != ActorPromptEnd::Delivered
            && let Some(s) = sessions.get_mut(session_id)
        {
            let owner = flight::Owner::Epoch(prompt.epoch);
            Self::settle_flight(s, flight::Command::Return { owner });
            self.actor_leaves_slot(session_id, prompt.epoch);
            // The echo of one that may have arrived is still expected, and one that came
            // is remembered.
            let echo = matches!(
                end,
                ActorPromptEnd::Unconfirmed { .. } | ActorPromptEnd::Shown
            );
            if !echo {
                flight::forget(&mut s.dispatched_cmids, &prompt.cmid, None);
                hub_dispatch_origin::remove_pending_echo(s, &prompt.cmid);
            }
        }
        // Nobody listens any more when the wait was dropped.
        let _ = prompt.end.send(end);
    }
}

#[cfg(test)]
#[path = "hub_actor_prompt_tests.rs"]
mod tests;

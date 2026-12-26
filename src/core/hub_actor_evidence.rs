//! What becomes known late about the prompts of an actor (Stage 7 of
//! `chg-n24pzc-hub-sunset`): a return after the Machine accepted one, the echo
//! of an uncertain one, and what a process that ended has left open. All of it
//! is a report to the actor. None makes a row or a draft of the Hub, and none
//! sends a prompt by itself.
use std::time::Duration;

use tokio::sync::oneshot;

pub use super::hub_actor_prompt::attempt_parts;
use super::{hub_actor_prompt::Travelling, *};
use crate::{
    matrix_session_rules::session::{Command, Kind, New, Origin, Stage, Text},
    prompt_origin::DeliveryOrigin,
};

/// For the ledger to store a returned prompt.
const RETURN_PATIENCE: Duration = Duration::from_millis(250);

/// An attempt that ended for the Hub, as far as a late word needs it.
pub(super) struct Attempt {
    epoch: u64,
    cmid: String,
    name: String,
    /// See [`ActorPromptEnd::Shown`].
    shown: bool,
}

/// A prompt of an actor, as its in-flight record has it.
pub struct ActorEvidence {
    /// See [`super::attempt_cmid`].
    pub attempt: String,
    pub cmid: Option<String>,
    pub content: Vec<serde_json::Value>,
    pub origin: Option<DeliveryOrigin>,
    pub initiator: Option<DeliveryOrigin>,
}

fn origin(from: &DeliveryOrigin) -> Origin {
    match from {
        DeliveryOrigin::Owner => Origin::Owner,
        DeliveryOrigin::Automation => Origin::Automation,
        DeliveryOrigin::Peer { from_session } => Origin::Peer {
            from_session: from_session.clone(),
        },
        controller => {
            let value = serde_json::to_value(controller).unwrap_or_default();
            Origin::controller(value["source"].as_str().unwrap_or("legacy_queue"))
        }
    }
}

/// What a prompt with this message ID is.
#[must_use]
pub fn prompt_kind(cmid: Option<&str>) -> Kind {
    let Some(cmid) = cmid else {
        return Kind::Prompt;
    };
    if cmid.starts_with(crate::superagent::PROMPT_PREFIX) {
        Kind::Supervised
    } else if super::hub_queue::is_timer(cmid) {
        Kind::Timer
    } else if crate::agent_model::is_runtime_reserved_notice_cmid(cmid) {
        Kind::Notice
    } else {
        Kind::Prompt
    }
}

impl Hub {
    /// Remember the attempt that takes the slot, for a word that comes late.
    pub(super) fn note_attempt(&self, session_id: &str, prompt: &Travelling) {
        let attempt = Attempt {
            epoch: prompt.epoch,
            cmid: prompt.cmid.clone(),
            name: prompt.attempt.clone(),
            shown: false,
        };
        let mut actors = self.inner.actor_sessions.lock();
        actors.last.insert(session_id.to_owned(), attempt);
    }

    /// See [`ActorPromptEnd::Shown`].
    pub(super) fn note_shown(&self, session_id: &str) {
        let mut actors = self.inner.actor_sessions.lock();
        if let Some(attempt) = actors.last.get_mut(session_id) {
            attempt.shown = true;
        }
    }

    /// Whether the last attempt had this message ID and ended as [`ActorPromptEnd::Shown`].
    pub(super) fn was_shown(&self, session_id: &str, cmid: &str) -> bool {
        let actors = self.inner.actor_sessions.lock();
        let last = actors.last.get(session_id);
        last.is_some_and(|last| last.shown && last.cmid == cmid)
    }

    /// See [`Hub::rename_dispatch`].
    pub(super) fn rename_attempt(&self, session_id: &str, cmid: &str) {
        let mut actors = self.inner.actor_sessions.lock();
        if let Some(attempt) = actors.last.get_mut(session_id) {
            cmid.clone_into(&mut attempt.cmid);
        }
    }

    /// The slot is free again after a return, whoever tells the actor.
    fn free_after_return(&self, s: &mut Session, epoch: u64, cmid: &str) {
        let owner = flight::Owner::Epoch(epoch);
        Self::settle_flight(s, flight::Command::Return { owner });
        self.actor_leaves_slot(&s.meta.id, epoch);
        if !flight::forget(&mut s.dispatched_cmids, cmid, Some(epoch)) {
            hub_dispatch_origin::remove_pending_echo(s, cmid);
        }
    }

    /// The same as [`Hub::end_actor_prompt`] once nobody waits for the prompt
    /// any more. True when it concerns the actor alone. A late report that is
    /// lost with the process leaves the prompt open for the search after the
    /// next start.
    pub(super) fn end_late(
        &self,
        sessions: &mut HashMap<String, Session>,
        session_id: &str,
        of: Of<'_>,
        end: &ActorPromptEnd,
    ) -> bool {
        let Of::Message(cmid, epoch) = of else {
            return false;
        };
        if !self.is_actor_session(session_id)
            || !matches!(end, ActorPromptEnd::Delivered) && self.is_the_hubs(session_id, cmid)
        {
            return false;
        }
        match end {
            // It may have arrived, and the actor thinks so already.
            ActorPromptEnd::Unconfirmed { .. }
            | ActorPromptEnd::Dropped
            | ActorPromptEnd::Retired
            | ActorPromptEnd::Shown => {}
            // The dispatcher lets go of an attempt that ended before.
            ActorPromptEnd::Returned { .. } if self.was_shown(session_id, cmid) => {}
            ActorPromptEnd::Delivered => {
                let s = sessions.get(session_id);
                let sent = s.and_then(|s| s.dispatched_origins.get(cmid));
                self.heard_late(session_id, cmid, sent.map(|sent| &sent.origin));
            }
            ActorPromptEnd::Returned {
                reason,
                keeps_request,
                passes,
            } => {
                let name = {
                    let actors = self.inner.actor_sessions.lock();
                    let last = actors.last.get(session_id);
                    let this = |last: &&Attempt| last.cmid == cmid && Some(last.epoch) == epoch;
                    last.filter(this).map(|last| last.name.clone())
                };
                let attempt = name.as_deref().and_then(attempt_parts);
                let (Some((_, generation, own)), Some(epoch)) = (attempt, epoch) else {
                    // Then it stays open until somebody has looked for it.
                    tracing::error!(session_id, cmid, "a returned prompt of an unknown attempt");
                    return true;
                };
                if let Some(s) = sessions.get_mut(session_id) {
                    self.free_after_return(s, epoch, cmid);
                }
                self.report_to_actor(ActorReport {
                    session: session_id.to_owned(),
                    rule: Command::Returned {
                        epoch: own,
                        keeps_request: *keeps_request,
                        passes: *passes,
                        reason: Some(reason.clone()),
                    },
                    generation: Some(generation),
                    quiet: true,
                    late: None,
                    stored: None,
                });
            }
        }
        true
    }

    /// Neither this process nor the actor knows of a prompt that it sent. Then
    /// this one is from before the actor had the session.
    fn is_the_hubs(&self, session_id: &str, cmid: &str) -> bool {
        let actors = self.inner.actor_sessions.lock();
        let view = actors.views.get(session_id).and_then(Option::as_ref);
        !is_attempt_cmid(cmid)
            && !actors.last.contains_key(session_id)
            && view.is_some_and(|view| view.way.is_none())
    }

    /// The agent shows an uncertain prompt after all.
    fn heard_late(&self, session_id: &str, cmid: &str, sent: Option<&DeliveryOrigin>) {
        let Some(way) = self.actor_view(session_id).and_then(|view| view.way) else {
            return;
        };
        let its = is_attempt_cmid(cmid) || sent == Some(&way.origin);
        if its && way.stage == Stage::Unconfirmed && way.sought.iter().any(|id| id == cmid) {
            self.own_slot(session_id, way.epoch);
            self.report_to_actor(ActorReport {
                session: session_id.to_owned(),
                rule: Command::Delivered {
                    epoch: way.epoch,
                    from_seq: None,
                },
                generation: Some(way.generation),
                quiet: true,
                late: None,
                stored: None,
            });
        }
    }

    /// The transcript shows the prompt that left under this message ID. If the
    /// actor made a draft of it, that goes, unless somebody changed it.
    pub(super) fn withdraw_shown_draft(&self, session_id: &str, cmid: &str) {
        let Some(view) = self.actor_view(session_id) else {
            return;
        };
        let way = view.way.as_ref();
        let sought = |way: &&ActorWay| way.sought.iter().any(|id| id == cmid);
        let unsent = way.is_some_and(|way| self.follows_another(session_id, way));
        if let Some(way) = way.filter(|way| way.stage != Stage::Leaving)
            && !unsent
            && self.left_as(session_id, way).iter().any(|id| id == cmid)
        {
            self.tell_shown(session_id, way);
        }
        let sent = self.prompt_dispatch_record(session_id, cmid);
        // One that came back waits to leave again, or is about to.
        let own = || sent.is_some() && view.queue.iter().flatten().any(|id| id == cmid);
        let again = || {
            let again = way.filter(|way| way.stage == Stage::Leaving && unsent);
            sent.is_some() && again.as_ref().is_some_and(sought)
        };
        let earlier = || is_attempt_cmid(cmid) && !way.as_ref().is_some_and(sought);
        let drafted = view.untouched.iter().any(|id| id == cmid);
        if !(drafted || own() || again() || earlier()) {
            return;
        }
        self.report_to_actor(ActorReport {
            session: session_id.to_owned(),
            rule: Command::Shown {
                cmid: cmid.to_owned(),
                origin: sent.map(|sent| origin(&sent.origin)),
            },
            generation: None,
            quiet: false,
            late: None,
            stored: None,
        });
    }

    /// Whether this attempt is not with the Machine's connection, although this process
    /// has sent another one. An echo is that of an earlier one then.
    fn follows_another(&self, session_id: &str, way: &ActorWay) -> bool {
        let prepared = {
            let travelling = self.inner.actor_prompts.lock();
            let prompt = travelling.get(session_id);
            let prompt = prompt.filter(|prompt| way.sought.contains(&prompt.attempt));
            prompt.map(|prompt| prompt.command.is_none())
        };
        prepared.unwrap_or_else(|| {
            let actors = self.inner.actor_sessions.lock();
            let last = actors.last.get(session_id);
            last.is_some_and(|last| last.shown || !way.sought.contains(&last.name))
        })
    }

    /// The message ID under which this very attempt left, if this process or its
    /// in-flight record knows.
    #[must_use]
    pub fn left_exactly_as(&self, session_id: &str, way: &ActorWay) -> Option<String> {
        let last = {
            let actors = self.inner.actor_sessions.lock();
            let last = actors.last.get(session_id);
            let this = |last: &&Attempt| way.sought.contains(&last.name);
            last.filter(this).map(|last| last.cmid.clone())
        };
        last.or_else(|| {
            let lost = self.lost_actor_handoffs(session_id);
            let lost = lost.iter().find(|lost| lost.is_attempt(&way.sought))?;
            Some(lost.cmid().to_owned())
        })
    }

    /// Those under which it can have left. Its own may belong to another prompt.
    fn left_as(&self, session_id: &str, way: &ActorWay) -> Vec<String> {
        if let Some(cmid) = self.left_exactly_as(session_id, way) {
            return vec![cmid];
        }
        let its = |cmid: &&String| {
            is_attempt_cmid(cmid)
                || (self.prompt_dispatch_record(session_id, cmid))
                    .is_some_and(|sent| sent.origin == way.origin)
        };
        way.sought.iter().filter(its).cloned().collect()
    }

    /// The agent shows the prompt on its way, so the actor needs its text no more. One
    /// word is enough: if it gets lost, the search after the turn finds the echo.
    fn tell_shown(&self, session_id: &str, way: &ActorWay) {
        let this = (way.generation, way.epoch);
        let told = {
            let mut actors = self.inner.actor_sessions.lock();
            actors.told_shown.insert(session_id.to_owned(), this)
        };
        if told == Some(this) {
            return;
        }
        self.report_to_actor(ActorReport {
            session: session_id.to_owned(),
            rule: Command::Shown {
                cmid: way.item.clone(),
                origin: None,
            },
            generation: Some(way.generation),
            // The next prompt may wait for this alone.
            quiet: false,
            late: None,
            stored: None,
        });
    }

    /// As in the Hub, the queue may go on once nothing is in doubt.
    fn go_on(&self, session_id: &str) {
        self.tell_actor(
            session_id,
            Command::Drain {
                by: crate::matrix_session_rules::queue::Drain::Automatic,
                row: None,
                revive: false,
            },
        );
    }

    /// After a commit: an echo that came before the actor knew that the prompt had
    /// arrived is said once more.
    pub fn repeat_echo(&self, session_id: &str) {
        let Some(view) = self.actor_view(session_id) else {
            return;
        };
        let Some(way) = view.way.filter(|way| way.stage == Stage::Delivered) else {
            return;
        };
        // It arrived before, and this attempt ends without a turn.
        if self.follows_another(session_id, &way) {
            return;
        }
        let shows = |cmid: &String| self.is_cmid_already_echoed(session_id, cmid);
        if self.left_as(session_id, &way).iter().any(shows) {
            self.tell_shown(session_id, &way);
        }
    }

    /// What the worker had is this prompt of the actor, so that the end of its
    /// turn frees the actor as well.
    fn own_slot(&self, session_id: &str, own: u64) {
        let mut actors = self.inner.actor_sessions.lock();
        if let Some((_, held)) = actors.slots.get_mut(session_id) {
            held.get_or_insert(own);
        }
    }

    /// The worker returns a prompt that its Machine had accepted. The receiver
    /// hears when the actor has stored it, or fails when nobody will.
    pub(crate) fn return_to_actor(
        &self,
        session_id: &str,
        returned: ActorEvidence,
        epoch: Option<u64>,
        reason: &str,
    ) -> oneshot::Receiver<()> {
        let (stored, heard) = oneshot::channel();
        let Some((owner, generation, own)) = attempt_parts(&returned.attempt) else {
            return heard;
        };
        if owner != session_id {
            return heard;
        }
        let late = self.late(session_id, &returned, own, false);
        // Its acceptance may not have been heard yet.
        if let Some(cmid) = &returned.cmid
            && self.actor_attempt(session_id, cmid).as_ref() == Some(&returned.attempt)
        {
            let end = ActorPromptEnd::Returned {
                reason: reason.to_owned(),
                keeps_request: false,
                passes: false,
            };
            self.end_actor_prompt(session_id, Of::Message(cmid, epoch), end);
        }
        let mut sessions = self.inner.sessions.lock();
        if let (Some(s), Some(epoch), Some(cmid)) =
            (sessions.get_mut(session_id), epoch, &returned.cmid)
        {
            self.free_after_return(s, epoch, cmid);
        }
        self.report_to_actor(ActorReport {
            session: session_id.to_owned(),
            rule: Command::Returned {
                epoch: own,
                keeps_request: false,
                passes: false,
                reason: Some(reason.to_owned()),
            },
            generation: Some(generation),
            quiet: true,
            late: Some(Box::new(late)),
            stored: Some(stored),
        });
        // As in the Hub, the queue may go on with it at once.
        self.go_on(session_id);
        heard
    }

    /// A prompt that the Hub sent before the actor had the session came back, or
    /// left no trace. Its text becomes a draft of the actor and is not sent. The
    /// receiver hears when the actor has stored it, or has it already. `sought`:
    /// the transcript did not have it.
    pub(crate) fn leave_to_actor(
        &self,
        session_id: &str,
        command_id: &str,
        prompt: &ActorEvidence,
        epoch: Option<u64>,
        sought: bool,
    ) -> oneshot::Receiver<()> {
        let (stored, heard) = oneshot::channel();
        let mut late = self.late(session_id, prompt, 0, true);
        if let Command::CameBack {
            mut new, origin, ..
        } = late.rule.clone()
        {
            new.id = format!("hub/{command_id}");
            late.rule = Command::Inherited {
                new,
                origin,
                sought,
            };
        }
        let mut sessions = self.inner.sessions.lock();
        if let (Some(s), Some(epoch), Some(cmid)) =
            (sessions.get_mut(session_id), epoch, &prompt.cmid)
        {
            self.free_after_return(s, epoch, cmid);
        }
        self.report_to_actor(ActorReport {
            session: session_id.to_owned(),
            rule: late.rule.clone(),
            generation: None,
            quiet: true,
            late: Some(Box::new(late)),
            stored: Some(stored),
        });
        heard
    }

    /// Whether the actor has stored what `give` tells it about a returned
    /// prompt. The Machine's connection waits for the answer, with every session
    /// on it, so it waits for a moment only, and not at all when the worker
    /// repeats a return that the actor still has to store.
    pub(crate) async fn is_return_stored(
        &self,
        session_id: &str,
        command_id: &str,
        give: impl FnOnce() -> oneshot::Receiver<()>,
    ) -> bool {
        let key = (session_id.to_owned(), command_id.to_owned());
        let open = self.inner.actor_sessions.lock().returns.remove(&key);
        let (mut heard, patience) = match open {
            Some(heard) => (heard, Duration::ZERO),
            None => (give(), RETURN_PATIENCE),
        };
        match tokio::time::timeout(patience, &mut heard).await {
            // Without an answer nobody will store it, so it is given again.
            Ok(answer) => answer.is_ok(),
            Err(_) => {
                let mut actors = self.inner.actor_sessions.lock();
                if actors.views.contains_key(session_id) {
                    actors.returns.insert(key, heard);
                }
                false
            }
        }
    }

    fn late(&self, session_id: &str, prompt: &ActorEvidence, epoch: u64, parked: bool) -> Late {
        let cmid = prompt.cmid.as_deref();
        let content = prompt.content.clone();
        let content = crate::session_context::without_preamble(self, session_id, cmid, content);
        let text = content.iter().filter_map(|part| part.get("text")?.as_str());
        let text = text.collect::<Vec<_>>().join("\n");
        let own = cmid.filter(|cmid| !is_attempt_cmid(cmid));
        let empty = text.is_empty() && content.is_empty();
        Late {
            rule: Command::CameBack {
                epoch,
                new: New {
                    id: prompt.attempt.clone(),
                    cmid: own.map(str::to_owned),
                    kind: prompt_kind(own),
                    text: if empty { Text::Empty } else { Text::Given },
                },
                origin: prompt.origin.as_ref().map(origin),
                by: prompt.initiator.as_ref().map(origin),
                parked,
                stored: None,
            },
            text,
            content,
        }
    }

    /// The transcript has nothing of a prompt that the actor has forgotten: it
    /// becomes a draft that only a person can send.
    pub(super) fn park_with_actor(
        &self,
        session_id: &str,
        prompt: &ActorEvidence,
    ) -> oneshot::Receiver<()> {
        let (stored, heard) = oneshot::channel();
        if let Some((_, generation, own)) = attempt_parts(&prompt.attempt) {
            let late = self.late(session_id, prompt, own, true);
            // The prompt that is on its way has its own search.
            self.report_to_actor(ActorReport {
                session: session_id.to_owned(),
                rule: late.rule.clone(),
                generation: Some(generation),
                quiet: true,
                late: Some(Box::new(late)),
                stored: Some(stored),
            });
        }
        heard
    }

    /// Every session of an actor.
    #[must_use]
    pub fn actor_sessions(&self) -> Vec<String> {
        let actors = self.inner.actor_sessions.lock();
        actors.views.keys().cloned().collect()
    }

    /// Whether the Hub sees a turn, or a prompt on its way.
    #[must_use]
    pub fn holds_slot(&self, session_id: &str) -> bool {
        let held = |s: &Session| s.in_flight || s.dispatch_pending.is_some();
        self.inspect_session(session_id, held) == Some(true) || self.sends_actor_prompt(session_id)
    }

    /// Bring an actor to what the Hub sees of its worker, after reports were
    /// lost with the process before. Call it once the Machine has said all it
    /// has. It neither sends a prompt nor confirms one: for the prompt that is
    /// open, see [`Hub::settle_actor_prompt`], which comes first: a new status can
    /// end the turn of that prompt, and its text goes with it. False while nobody has read the
    /// actor.
    #[must_use]
    pub fn compare_actor(&self, session_id: &str) -> bool {
        let sessions = self.inner.sessions.lock();
        let Some(s) = sessions.get(session_id) else {
            return true;
        };
        let Some(view) = self.actor_view(session_id) else {
            return false;
        };
        let quiet = |rule| {
            self.report_to_actor(ActorReport {
                session: session_id.to_owned(),
                rule,
                generation: None,
                quiet: true,
                late: None,
                stored: None,
            });
        };
        let status = s.meta.status;
        if view.status != Some(rule_status(status)) {
            let newest = s.log.iter().rev().find_map(|entry| match &entry.event {
                Event::Lifecycle { status, detail } => Some((*status, detail.as_deref())),
                _ => None,
            });
            let detail = newest.filter(|(seen, _)| *seen == status);
            let detail = detail.and_then(|(_, detail)| detail);
            quiet(Self::status_report(s, status, status, detail));
        }
        if self.is_stop_asked(session_id) && !view.stop_asked {
            quiet(Command::AskStop {
                by: Origin::controller("stop"),
            });
        }
        let arrived = view
            .way
            .as_ref()
            .filter(|way| way.stage == Stage::Delivered && view.taken);
        if s.in_flight {
            self.inner
                .actor_sessions
                .lock()
                .slots
                .entry(session_id.to_owned())
                .or_insert((s.in_flight_epoch, None));
            if let Some(way) = arrived {
                self.own_slot(session_id, way.epoch);
            }
            quiet(Command::WorkerHoldsPrompt);
            quiet(Command::TurnObserved {
                turn: s.active_turn_id.clone(),
            });
        } else if view.taken && view.way.is_none() {
            quiet(Command::Over { epoch: None });
        }
        true
    }

    /// Somebody has looked for the open prompt of an actor under every message
    /// ID it may have, after its worker had nothing more to say. The receiver
    /// hears when the actor has stored it.
    pub fn settle_actor_prompt(
        &self,
        session_id: &str,
        way: &ActorWay,
        ids: &[String],
        found: bool,
    ) -> oneshot::Receiver<()> {
        let (stored, heard) = oneshot::channel();
        let report = |rule, stored| {
            self.report_to_actor(ActorReport {
                session: session_id.to_owned(),
                rule,
                generation: Some(way.generation),
                quiet: true,
                late: None,
                stored,
            });
        };
        let epoch = way.epoch;
        if found {
            // It arrived, and its turn is over.
            report(
                Command::Delivered {
                    epoch,
                    from_seq: None,
                },
                None,
            );
            report(Command::Over { epoch: Some(epoch) }, None);
            let shown = Command::Shown {
                cmid: way.item.clone(),
                origin: None,
            };
            report(shown, Some(stored));
        } else {
            let absent = way.sought.clone();
            report(
                Command::NoTrace {
                    epoch,
                    absent,
                    own: ids.to_vec(),
                },
                Some(stored),
            );
        }
        self.go_on(session_id);
        heard
    }
}

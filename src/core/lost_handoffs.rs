//! Prompts an earlier Controller process handed to a Machine without learning
//! what became of them. Their in-flight record is the only place that has the
//! text, and nobody sees it. Once the Machine has told what it knows, each is
//! in the transcript or becomes a recovery draft. None is sent from here.
use super::{Hub, SessionMeta};
use crate::runtime_wire::{WorkerSnapshot, WorkerState};
use crate::store::{
    InFlightPromptMutation, parse_persisted_in_flight_state, persisted_in_flight_key,
};

/// What is known about the worker of a session.
pub enum HandoffOwner {
    /// Its Machine may still report one.
    Unknown,
    /// Its Machine reported none, or did not come back in time.
    Gone,
    Reported(Box<WorkerSnapshot>),
}

impl HandoffOwner {
    /// Whether the worker can still show that it has a prompt of whatever turn.
    #[must_use]
    pub fn may_have_any(&self) -> bool {
        match self {
            Self::Reported(worker) if worker.current_turn_id.is_some() => {
                !matches!(worker.state, WorkerState::Exited | WorkerState::Crashed)
                    || worker.crashed_drain_active
            }
            _ => self.may_have(""),
        }
    }

    /// Whether the worker can still show that it has the prompt of `turn`.
    fn may_have(&self, turn: &str) -> bool {
        match self {
            Self::Unknown => true,
            Self::Gone => false,
            Self::Reported(worker) => {
                worker.crashed_drain_active
                    || (!matches!(worker.state, WorkerState::Exited | WorkerState::Crashed)
                        && (worker.state == WorkerState::Starting
                            || worker.pending_prompt_count > 0
                            || worker.current_turn_id.as_deref() == Some(turn)))
            }
        }
    }
}

/// A draft as it was made here.
pub(super) struct Draft {
    id: String,
    text: String,
    content: Vec<serde_json::Value>,
}

/// By session and the client message ID of the prompt.
pub(super) type Drafts = parking_lot::Mutex<std::collections::HashMap<(String, String), Draft>>;

#[derive(serde::Deserialize)]
struct Handoff {
    turn_id: String,
    cmid: String,
    content: Vec<serde_json::Value>,
    #[serde(default)]
    dispatch_boot_id: Option<String>,
    #[serde(default)]
    origin: Option<crate::prompt_origin::DeliveryOrigin>,
    #[serde(default)]
    initiator: Option<crate::prompt_origin::DeliveryOrigin>,
    /// Set for a prompt that the actor of the session sent.
    #[serde(default)]
    actor_attempt: Option<String>,
}

/// A prompt of the Controller itself is recovered by the ledger that made it.
fn has_ledger(cmid: &str) -> bool {
    crate::agent_model::is_runtime_reserved_notice_cmid(cmid)
        || cmid.starts_with(super::MANAGED_CALL_CMID_PREFIX)
        || cmid.starts_with(crate::agent_model::PEER_NOTICE_PREFIX)
        || crate::agent_model::is_peer_reminder_cmid(cmid)
        // The prompt of a superagent.
        || (Hub::tracks_delivery(cmid) && !Hub::is_client_cmid(cmid))
}

/// Such a prompt, as its in-flight record has it.
pub struct LostHandoff {
    pub session: SessionMeta,
    command_id: String,
    handoff: Handoff,
}

impl LostHandoff {
    #[must_use]
    pub fn cmid(&self) -> &str {
        &self.handoff.cmid
    }

    /// Whether it is one of these attempts of an actor.
    #[must_use]
    pub fn is_attempt(&self, sought: &[String]) -> bool {
        let attempt = self.handoff.actor_attempt.as_ref();
        attempt.is_some_and(|attempt| sought.contains(attempt))
    }
}

impl Hub {
    /// Every such prompt whose fate is still open here. A cold session does
    /// not know what its transcript has: ask that before giving one up.
    ///
    /// Those of an actor's session are not among them: see
    /// [`Self::lost_actor_handoffs`].
    pub fn lost_handoffs(&self) -> Vec<LostHandoff> {
        let mut sessions = self.session_list();
        sessions.retain(|session| !self.is_actor_session(&session.id));
        self.lost_in(sessions)
    }

    /// The same for the session of an actor. What becomes of them is up to it.
    #[must_use]
    pub fn lost_actor_handoffs(&self, session_id: &str) -> Vec<LostHandoff> {
        let session = self.session_info(session_id).map(|info| info.meta);
        self.lost_in(session.into_iter().collect())
    }

    /// The transcript has nothing of this prompt of an actor. The receiver
    /// hears when the actor has stored it as a draft, or knows better. It may
    /// also be one that the Hub sent before the actor had the session.
    pub fn park_actor_handoff(&self, lost: &LostHandoff) -> tokio::sync::oneshot::Receiver<()> {
        let handoff = &lost.handoff;
        let sent_by_hub = handoff.actor_attempt.is_none();
        let prompt = super::ActorEvidence {
            attempt: handoff.actor_attempt.clone().unwrap_or_default(),
            cmid: Some(handoff.cmid.clone()),
            content: handoff.content.clone(),
            origin: handoff.origin.clone(),
            initiator: handoff.initiator.clone(),
        };
        if sent_by_hub {
            return self.leave_to_actor(&lost.session.id, &lost.command_id, &prompt, None);
        }
        self.park_with_actor(&lost.session.id, &prompt)
    }

    fn lost_in(&self, sessions: Vec<SessionMeta>) -> Vec<LostHandoff> {
        let mut lost = Vec::new();
        for session in sessions {
            let stored = self.setting(&persisted_in_flight_key(&session.id));
            for row in parse_persisted_in_flight_state(stored.as_ref()).prompts {
                let Ok(handoff) = serde_json::from_value::<Handoff>(row.prompt) else {
                    continue;
                };
                if handoff.dispatch_boot_id.as_deref() == Some(self.boot_id())
                    || has_ledger(&handoff.cmid)
                {
                    continue;
                }
                let one = LostHandoff {
                    session: session.clone(),
                    command_id: row.command_id,
                    handoff,
                };
                if self.is_cmid_already_echoed(&session.id, one.cmid())
                    || self.recovery_draft_stored(&session.id, one.cmid())
                {
                    self.retire_lost_handoff(&one);
                } else {
                    lost.push(one);
                }
            }
        }
        lost
    }

    /// Whether its worker, output that the Machine keeps, or the draft on its way
    /// to the store decides.
    #[must_use]
    pub fn lost_handoff_waits(&self, lost: &LostHandoff, owner: &HandoffOwner) -> bool {
        self.misses_output(&lost.session.id)
            || self.is_cmid_parked_or_fenced(&lost.session.id, lost.cmid())
            || owner.may_have(&lost.handoff.turn_id)
    }

    /// The prompt is in the transcript or in a stored draft.
    pub fn retire_lost_handoff(&self, lost: &LostHandoff) {
        // The echo or the draft answers a cancel that came too late.
        self.forget_cancel(&lost.session.id, lost.cmid());
        self.mutate_in_flight_prompts(
            &lost.session.id,
            InFlightPromptMutation::RetireCommand {
                command_id: lost.command_id.clone(),
            },
        );
    }

    /// The transcript does not have it. The prompt keeps its record until the
    /// draft is stored. The draft answers a cancel.
    pub fn park_lost_handoff(&self, lost: LostHandoff) {
        let LostHandoff {
            session, handoff, ..
        } = lost;
        let session = session.id.as_str();
        // The worker may have spoken while the transcript was read.
        if !self.handed_over(session, &handoff.cmid)
            || self.is_cmid_already_echoed(session, &handoff.cmid)
        {
            return;
        }
        let cmid = Some(handoff.cmid);
        let content = crate::session_context::without_preamble(
            self,
            session,
            cmid.as_deref(),
            handoff.content,
        );
        let text = content
            .iter()
            .filter_map(|part| part.get("text")?.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        self.park_recovery_draft(session, text.clone(), content.clone(), cmid.clone());
        let draft = self.inspect_session(session, |s| {
            let mut newest = s.drafts.iter().rev();
            newest
                .find(|row| row.id.starts_with("recovery-") && row.content == content)
                .map(|row| row.id.clone())
        });
        if let (Some(cmid), Some(id)) = (cmid, draft.flatten()) {
            let draft = Draft { id, text, content };
            let key = (session.to_owned(), cmid);
            self.inner.lost_drafts.lock().insert(key, draft);
        }
        self.broadcast_error(
            Some(session.to_owned()),
            "Matrix stopped before it knew whether this prompt was delivered; retained as draft"
                .to_owned(),
        );
    }

    /// The worker shows late that it has the prompt: its draft is a duplicate,
    /// unless the owner changed it. Only the process that made it knows it.
    pub(crate) fn withdraw_echoed_draft(&self, session: &str, cmid: &str) {
        let key = (session.to_owned(), cmid.to_owned());
        let made = self.inner.lost_drafts.lock().remove(&key);
        if let Some(draft) = made {
            self.remove_draft_if_unchanged(session, &draft.id, &draft.text, &draft.content);
        }
    }

    /// Unlike [`Self::is_cmid_parked_or_fenced`], not before the store has it.
    fn recovery_draft_stored(&self, session: &str, cmid: &str) -> bool {
        self.inspect_session(session, |s| {
            s.drafts.iter().any(|row| row.cmid.as_deref() == Some(cmid))
                || s.committed_parked_cmids.iter().any(|parked| parked == cmid)
                || s.dispatched_origins
                    .get(cmid)
                    .is_some_and(|record| record.undelivered_retired)
        })
        .unwrap_or(false)
    }
}

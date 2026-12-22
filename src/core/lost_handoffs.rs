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

impl Hub {
    /// Settle every such prompt whose fate is decided. Whether some are left.
    pub fn settle_lost_handoffs(&self, owner: impl Fn(&SessionMeta) -> HandoffOwner) -> bool {
        let mut left = false;
        for meta in self.session_list() {
            let stored = self.setting(&persisted_in_flight_key(&meta.id));
            for row in parse_persisted_in_flight_state(stored.as_ref()).prompts {
                let Ok(handoff) = serde_json::from_value::<Handoff>(row.prompt) else {
                    continue;
                };
                if handoff.dispatch_boot_id.as_deref() == Some(self.boot_id())
                    || has_ledger(&handoff.cmid)
                {
                    continue;
                }
                if self.is_cmid_already_echoed(&meta.id, &handoff.cmid)
                    || self.recovery_draft_stored(&meta.id, &handoff.cmid)
                {
                    self.mutate_in_flight_prompts(
                        &meta.id,
                        InFlightPromptMutation::RetireCommand {
                            command_id: row.command_id,
                        },
                    );
                    continue;
                }
                left = true;
                // A parked prompt keeps its record until the draft is stored.
                if !self.is_cmid_parked_or_fenced(&meta.id, &handoff.cmid)
                    && !owner(&meta).may_have(&handoff.turn_id)
                {
                    self.park_lost_handoff(&meta.id, handoff);
                }
            }
        }
        left
    }

    fn park_lost_handoff(&self, session: &str, handoff: Handoff) {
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

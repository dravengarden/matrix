//! CommandAck carries no worker epoch. A bare refusal needs the first reply
//! to a complete write on this link, in addition to the durable binding.
use crate::{Action, Session};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Writes {
    // One outstanding prompt and one addition per session at most.
    prompts: BTreeMap<String, String>,
    steers: BTreeMap<String, String>,
}

impl Writes {
    pub(super) fn sent(
        &mut self,
        request: &crate::Request,
        workers: &BTreeMap<String, machine_wire::WorkerSnapshot>,
    ) {
        let slot = match request.action {
            Action::Prompt(_) => &mut self.prompts,
            Action::Steer { .. } => &mut self.steers,
            _ => return,
        };
        // Bound lost replies across churn. Keep a just-exited worker's
        // in-flight refusal until space is needed for a new worker.
        if slot.len() >= super::MAX_WORKERS {
            slot.retain(|session, _| workers.contains_key(session));
        }
        let a = &request.attempt;
        slot.insert(a.session.clone(), a.attempt_id.clone());
    }

    pub(super) fn answered(&mut self, session: &str, id: &str) -> bool {
        for slot in [&mut self.prompts, &mut self.steers] {
            if slot.get(session).is_some_and(|sent| sent == id) {
                slot.remove(session);
                return true;
            }
        }
        false
    }
}

// Both admission checks format the method and a positive sequence this way.
// This refuses the new prompt; it says nothing about the earlier effect.
fn uncertain(reason: &str) -> bool {
    let Some((method, number)) = reason
        .strip_prefix("Target ")
        .and_then(|s| s.strip_suffix("); review and acknowledge before continuing"))
        .and_then(|s| s.split_once(" outcome is uncertain (sequence "))
    else {
        return false;
    };
    !method.is_empty()
        && method.len() <= 64
        && method.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
        && number
            .parse::<u64>()
            .is_ok_and(|n| n > 0 && n.to_string() == number)
}

pub(super) fn proved(action: &Action, binding: &Session, reason: &str, first: bool) -> bool {
    match action {
        Action::Prompt(_) => {
            // The broker marks possible prior handoffs delivery_ambiguous.
            // Its explicit no-handoff proof can also arrive after reconnect.
            if let Some(message) = reason.strip_prefix("unhanded: ") {
                return matches!(
                    message,
                    "Machine is busy; retry shortly"
                        | "broker prompt replay history at capacity; retry"
                        | "worker epoch changed before prompt admission"
                        | "worker disconnected before prompt handoff"
                        | "worker disconnected before queued prompt handoff"
                        | "machine floor refused"
                        | "crashed worker is draining; retry on replacement"
                        | "crashed worker is draining for rollout; retry on replacement"
                        | "crashed worker drained; retry on replacement"
                ) || uncertain(message);
            }
            first
                && (matches!(
                    reason,
                    "worker is shutting down"
                        | "prompt has no valid content blocks"
                        | "worker epoch changed before prompt admission"
                        | "ACP command loop is closed"
                ) || uncertain(reason)
                    || (!binding.launch.cwd.is_empty()
                        && reason
                            .strip_prefix("session workspace was replaced or removed: ")
                            .and_then(|s| {
                                s.strip_suffix("; retry after Cowboy recycles this worker")
                            })
                            == Some(binding.launch.cwd.as_str())))
        }
        Action::Steer { worker, .. } => {
            first
                && binding.worker.as_ref() == Some(worker)
                && matches!(
                    reason,
                    "Machine is busy; retry shortly"
                        | "current turn is unavailable"
                        | "empty steering content"
                        | "invalid steering content"
                        | "ACP command loop is closed"
                )
        }
        // Other command families retain their own admission contract.
        _ => reason.starts_with("unhanded:"),
    }
}

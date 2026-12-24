//! Authoritative turn retry: re-dispatches the last prompt using its proven
//! original dispatch origin and the retrying caller as trigger.

use std::borrow::Cow;

use super::*;
use crate::prompt_origin::{DeliveryOrigin, RequestCaller, compute_dispatch_origin};

const PREFIX: &str = "cowboy-retry:";
/// Ends the ID of a retry of a prompt that nobody asked for.
pub(super) const BY_PROGRAM: &str = ":automatic";
pub(super) const BY_PERSON: &str = ":of-automatic";

fn marked(cmid: &str, mark: &str) -> bool {
    cmid.starts_with(PREFIX) && cmid.split(':').any(|part| part == &mark[1..])
}

pub(super) fn by_program(cmid: &str) -> bool {
    marked(cmid, BY_PROGRAM)
}

pub(super) fn of_unasked(cmid: &str) -> bool {
    by_program(cmid) || marked(cmid, BY_PERSON)
}

/// What a retry of the last turn has to do.
pub enum Retry {
    Nothing,
    /// The first prompt never reached the agent, so it still waits.
    SendHead,
    /// The prompt came back and waits under this ID.
    SendQueued(String),
    /// Send the last prompt again, under a message ID that the same retry
    /// always gets.
    Again {
        text: String,
        content: Vec<serde_json::Value>,
        cmid: String,
        origin: Option<DeliveryOrigin>,
    },
}

impl Hub {
    /// Overlay "Retry" for an errored/crashed turn: re-run the last user prompt
    /// (reviving the session). No-op if there's no prior prompt.
    ///
    /// `resolved_original` is the `(cmid, origin)` pair looked up
    /// asynchronously from durable `prompt_dispatches` before acquiring the
    /// Hub lock. It is used only if it still matches the session's current
    /// last echoed prompt `cmid`. If no dispatch record exists, original
    /// provenance is treated as non-owner.
    pub fn retry_turn(
        &self,
        session_id: &str,
        caller: &RequestCaller,
        resolved_original: Option<(String, DeliveryOrigin)>,
    ) {
        if self.refuses_actor(session_id, None) {
            return;
        }
        match self.plan_retry(session_id, caller, resolved_original) {
            Retry::Nothing => {}
            Retry::SendHead => self.drain_head(session_id, true, true, Some(caller)),
            Retry::SendQueued(id) => self.request_send_queued(session_id, &id, caller),
            Retry::Again {
                text,
                content,
                cmid,
                origin,
            } => {
                let trigger = DeliveryOrigin::from_caller(caller);
                let admission = self.force_submit_with_provenance(
                    session_id,
                    text,
                    content,
                    Some(cmid),
                    true,
                    origin,
                    trigger,
                );
                if admission == PromptAdmission::Rejected {
                    return;
                }
                self.drain_head(session_id, true, true, Some(caller));
            }
        }
    }

    /// Find the prompt to retry, for whoever has the queue of the session.
    pub fn plan_retry(
        &self,
        session_id: &str,
        caller: &RequestCaller,
        resolved_original: Option<(String, DeliveryOrigin)>,
    ) -> Retry {
        if self.is_managed_child(session_id) || self.is_automation_run(session_id) {
            return Retry::Nothing;
        }
        let trigger = DeliveryOrigin::from_caller(caller);
        let (prompt, mut content, status, retry_cmid, already_queued, original_origin) = {
            let sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get(session_id) else {
                tracing::warn!(session = %session_id, "retry_turn: unknown session — no-op");
                return Retry::Nothing;
            };
            let Some(last_user_seq) = s.log.iter().rev().find_map(|envelope| {
                let Event::Update { update } = &envelope.event else {
                    return None;
                };
                (update
                    .get("sessionUpdate")
                    .and_then(serde_json::Value::as_str)
                    == Some("user_message_chunk"))
                .then_some(envelope.seq)
            }) else {
                // Startup can fail before the first prompt reaches the native
                // agent. That prompt is still queued, with its original origin.
                return Retry::SendHead;
            };
            // Before text-only echoes collapse to a string, strip a pending
            // delegation carrier by its original cmid. Retry uses a new
            // dispatch cmid and would otherwise carry the old text as well.
            let delivery = self
                .setting(&crate::sol_delegation_delivery::key(session_id))
                .and_then(|value| serde_json::from_value(value).ok());
            let LastUserPrompt {
                text: prompt,
                content,
                cmid: echoed_cmid,
            } = last_user_prompt(&s.log, delivery.as_ref());
            let original_origin = echoed_cmid.as_deref().and_then(|c| {
                s.dispatched_origins
                    .get(c)
                    .map(|record| record.origin.clone())
                    .or_else(|| {
                        resolved_original
                            .as_ref()
                            .filter(|(resolved_cmid, _)| resolved_cmid == c)
                            .map(|(_, origin)| origin.clone())
                    })
            });
            let dispatch_origin = compute_dispatch_origin(original_origin.as_ref(), Some(&trigger));
            let base_cmid = {
                let mark = self.retry_mark(s, echoed_cmid.as_deref(), caller);
                format!("{PREFIX}{session_id}:{last_user_seq}{mark}")
            };
            let retry_cmid = if s
                .dispatched_origins
                .get(&base_cmid)
                .is_some_and(|existing| existing.origin != dispatch_origin)
            {
                format!("{base_cmid}:{}", uuid::Uuid::new_v4().simple())
            } else {
                base_cmid
            };
            let queue = if self.actor_has_rows(session_id) {
                let Some((queue, _)) = self.actor_rows(session_id) else {
                    return Retry::Nothing;
                };
                Cow::Owned(queue)
            } else {
                Cow::Borrowed(&s.queue)
            };
            if self.waiting(s).in_flight
                || queue
                    .iter()
                    .any(|message| message.cmid.as_deref() == Some(retry_cmid.as_str()))
            {
                tracing::info!(session = %session_id, "retry_turn: identical retry already pending — no-op");
                return Retry::Nothing;
            }
            let already_queued = queue
                .iter()
                .find(|message| {
                    if echoed_cmid.is_some() && message.cmid == echoed_cmid {
                        return true;
                    }
                    if prompt.trim().is_empty() {
                        attachment_signature(&message.content) == attachment_signature(&content)
                    } else {
                        message.text == prompt
                    }
                })
                .map(|message| message.id.clone());
            (
                prompt,
                content,
                s.meta.status,
                retry_cmid,
                already_queued,
                original_origin,
            )
        };
        if prompt.trim().is_empty() && content.is_empty() {
            tracing::warn!(session = %session_id, ?status, "retry_turn: no prior prompt to retry — no-op");
            return Retry::Nothing;
        }
        if let Some(id) = already_queued {
            tracing::info!(session = %session_id, "retry_turn: rejected prompt already queued — sending it without duplication");
            return Retry::SendQueued(id);
        }
        if let Err(reference) = self.restore_externalized_images(&mut content) {
            tracing::warn!(session = %session_id, ?status, %reference, "retry_turn: attachment no longer stored — not retrying");
            if matches!(
                status,
                Status::Crashed | Status::Exited | Status::Interrupted
            ) {
                self.set_status(
                    session_id,
                    status,
                    Some(
                        "Retry needs an attachment that is no longer stored; send the prompt again with the file."
                            .to_owned(),
                    ),
                );
            }
            return Retry::Nothing;
        }
        tracing::info!(session = %session_id, ?status, prompt_len = prompt.len(), blocks = content.len(), "retry_turn: re-submitting last prompt");
        Retry::Again {
            text: prompt,
            content,
            cmid: retry_cmid,
            origin: original_origin,
        }
    }
}

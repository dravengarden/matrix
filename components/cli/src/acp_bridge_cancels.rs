//! What the daemon answers to the cancel of a prompt this bridge submitted.

use std::collections::VecDeque;

use tokio::sync::oneshot;

use super::PromptOutcome;
use crate::core::{PROMPT_CANCEL_UNCERTAIN, PROMPT_CANCELLED};

pub(super) struct PendingPrompt {
    pub(super) cmid: String,
    pub(super) started: bool,
    pub(super) cancel_requested: bool,
    /// The daemon answered the cancellation with "too late to be certain".
    pub(super) uncertain: bool,
    pub(super) completion: oneshot::Sender<PromptOutcome>,
}

/// The message id `update` answers with `answer`.
fn answered<'a>(update: &'a serde_json::Value, answer: &str) -> Option<&'a str> {
    let text = |key| update.get(key).and_then(serde_json::Value::as_str);
    (text("sessionUpdate") == Some(answer)).then(|| text("cmid"))?
}

/// The prompt the daemon withdrew before it could run.
pub(super) fn take_cancelled(
    prompts: &mut VecDeque<PendingPrompt>,
    update: &serde_json::Value,
) -> Option<PendingPrompt> {
    let cmid = answered(update, PROMPT_CANCELLED)?;
    let index = prompts.iter().position(|prompt| prompt.cmid == cmid)?;
    prompts.remove(index)
}

/// The daemon could not take a cancelled prompt back, and cannot tell whether
/// the agent has it. The prompt still waits for its echo, which routes the
/// cancellation, but no longer than the session stays busy.
pub(super) fn mark_uncertain(
    prompts: &mut VecDeque<PendingPrompt>,
    update: &serde_json::Value,
) -> bool {
    let Some(cmid) = answered(update, PROMPT_CANCEL_UNCERTAIN) else {
        return false;
    };
    let prompt = prompts.iter_mut().find(|prompt| prompt.cmid == cmid);
    prompt.is_some_and(|prompt| {
        prompt.uncertain = true;
        true
    })
}

pub(super) fn take_uncertain(
    prompts: &mut VecDeque<PendingPrompt>,
) -> Option<(oneshot::Sender<PromptOutcome>, PromptOutcome)> {
    let index = prompts
        .iter()
        .position(|prompt| prompt.uncertain && !prompt.started)?;
    let pending = prompts.remove(index)?;
    let outcome = "too late to withdraw: the message may have reached the agent";
    Some((
        pending.completion,
        PromptOutcome::Failed(outcome.to_owned()),
    ))
}

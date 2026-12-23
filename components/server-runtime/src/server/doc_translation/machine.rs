//! The Codex route: one batch runs on a Machine in the owner's named Codex
//! account's vault replica scope (`provider_accounts::translation`), with at
//! most one automatic failover, only when the first Machine certainly did not
//! start the turn. The reply is untrusted input: the caller's validator checks
//! every block.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::Value;

use super::super::provider_accounts::translation::{
    self, Account, Batch, degraded, degraded_reason, fails_over, failure_text,
};
use super::route::{PROMPT_VER, RouteIdentity};
use super::service::{
    BlockInput, CodexDispatch, TranslateError, UpstreamBatchResult, UpstreamBoxFuture,
};
use crate::machine_protocol::portable_usage::PortableTranslationBlock;
use crate::usage::portable::TranslationFailure;
use matrix_server_accounts::server::AccountsState;

pub struct MachineDispatch {
    pub state: Arc<AccountsState>,
    pub owner: String,
    pub account: Account,
    /// The owner's pinned Machine; `None` places automatically.
    pub pinned: Option<String>,
}

/// The closed error of a final refusal code.
pub fn error_for(code: &str, label: &str) -> TranslateError {
    match degraded_reason(code) {
        Some(reason) => degraded_error(reason, label),
        None => TranslateError::Upstream(failure_text(code).to_owned()),
    }
}

/// The error of a closed degraded reason.
pub fn degraded_error(reason: &str, label: &str) -> TranslateError {
    match reason {
        degraded::SIGN_IN_REQUIRED => TranslateError::SignInRequired(label.to_owned()),
        degraded::MACHINE_UPDATE_REQUIRED => TranslateError::MachineUpdateRequired,
        degraded::MACHINE_UNAVAILABLE => TranslateError::MachineUnavailable,
        degraded::MACHINE_NOT_ALLOWED => TranslateError::MachineNotAllowed,
        _ => TranslateError::AccountUnavailable,
    }
}

/// The batch result of a bounded Machine reply.
pub fn batch_result(reply: &Value, machine: &str) -> Result<UpstreamBatchResult, TranslateError> {
    let translations: HashMap<String, String> = reply
        .get("translations")
        .and_then(Value::as_object)
        .ok_or_else(|| TranslateError::Upstream(failure_text("").to_owned()))?
        .iter()
        .filter_map(|(id, md)| md.as_str().map(|md| (id.clone(), md.to_owned())))
        .collect();
    Ok(UpstreamBatchResult {
        translations,
        tokens_used: reply
            .get("tokens_used")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0),
        machine_id: Some(machine.to_owned()),
    })
}

/// Run `attempt` on each placed Machine: a pinned Machine once, automatic
/// placement at most twice, moving on only after a local retryable refusal
/// of a turn that did not start. Every other failure is final here: the
/// reader retries it explicitly.
pub async fn with_failover<T, F, Fut>(
    machines: &[String],
    pinned: bool,
    mut attempt: F,
) -> Result<(String, T), &'static str>
where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = Result<T, TranslationFailure>>,
{
    let mut last = "portable_usage_machine_unavailable";
    for machine in machines.iter().take(if pinned { 1 } else { 2 }) {
        match attempt(machine.clone()).await {
            Ok(value) => return Ok((machine.clone(), value)),
            Err(failure) => {
                last = failure.code;
                if pinned || !fails_over(failure) {
                    break;
                }
            }
        }
    }
    Err(last)
}

impl CodexDispatch for MachineDispatch {
    fn translate(
        &self,
        route: &RouteIdentity,
        target_lang: &str,
        blocks: Vec<BlockInput>,
    ) -> UpstreamBoxFuture {
        let state = Arc::clone(&self.state);
        let owner = self.owner.clone();
        let account = self.account.clone();
        let pinned = self.pinned.clone();
        let (model, effort) = (route.model.clone(), route.reasoning_effort.clone());
        let target_lang = target_lang.to_owned();
        Box::pin(async move {
            let placed = translation::placement(&state, &account, pinned.as_deref())
                .map_err(|reason| degraded_error(reason, &account.label))?;
            let batch = Batch {
                model: &model,
                effort: &effort,
                target_lang: &target_lang,
                prompt_version: PROMPT_VER,
                blocks: blocks
                    .iter()
                    .map(|block| PortableTranslationBlock {
                        id: block.id.clone(),
                        en_markdown: block.en_markdown.clone(),
                    })
                    .collect(),
            };
            let machines: Vec<String> = placed.iter().map(|(machine, _)| machine.clone()).collect();
            let (machine, reply) = with_failover(&machines, pinned.is_some(), |machine| {
                let plugin = placed
                    .iter()
                    .find(|(candidate, _)| *candidate == machine)
                    .map(|(_, plugin)| plugin.clone());
                let (state, owner, account, batch) = (&state, &owner, &account, &batch);
                async move {
                    let plugin = plugin.ok_or(TranslationFailure::unsent(
                        "portable_usage_machine_unavailable",
                    ))?;
                    translation::translate_on(state, owner, account, (&machine, &plugin), batch)
                        .await
                }
            })
            .await
            .map_err(|code| error_for(code, &account.label))?;
            batch_result(&reply, &machine)
        })
    }
}

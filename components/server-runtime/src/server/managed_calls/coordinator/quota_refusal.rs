//! A call for one preset does not wait for hours: when the quota of that preset
//! is used up for longer than an hour, the caller hears it at once. Nothing is
//! recorded, and no other model takes its place.

use serde_json::{Value, json};

use super::error;
use crate::core::SessionMeta;
use crate::provider_account::ProviderAccountId;
use crate::server::AppState;
use crate::server::provider_accounts::controls::{QuotaHoldCheck, inspect_new_session_hold};

const LONGEST_WAIT_MS: i64 = 60 * 60 * 1000;
const HINT: &str = "nothing was sent: the quota of the chosen preset is used up until until_ms; \
start the call again after that time, or choose another preset yourself";

/// Refuse the `preset` a caller chose if a new child of `parent` that uses it
/// would wait too long.
pub(super) fn refuse(
    state: &AppState,
    parent: &SessionMeta,
    agent: &str,
    account: &ProviderAccountId,
    preset: &str,
    version: &str,
    digest: &str,
) -> Result<(), Value> {
    let generation = (version, digest);
    // What does not resolve is refused by the checks that own it.
    let Ok(values) = super::super::implicit::values(state, agent, preset, generation, false) else {
        return Ok(());
    };
    let mut child = parent.clone();
    agent.clone_into(&mut child.provider);
    version.clone_into(&mut child.provider_version);
    child.provider_account_id = account.clone();
    let now = chrono::Utc::now().timestamp_millis();
    let model = values.get("model").and_then(Value::as_str);
    refusal(
        &inspect_new_session_hold(&state.accounts, &child, model, now),
        now,
    )
    .map_or(Ok(()), Err)
}

fn refusal(check: &QuotaHoldCheck, now_ms: i64) -> Option<Value> {
    let QuotaHoldCheck::Confirmed(hold) = check else {
        return None;
    };
    let until = hold.reset_at_ms?;
    if until.saturating_sub(now_ms) <= LONGEST_WAIT_MS {
        return None;
    }
    let mut refusal = error("quota_held", "not_submitted");
    refusal["error"]["quota_group"] = json!(hold.quota_group);
    refusal["error"]["until_ms"] = json!(until);
    refusal["error"]["hint"] = json!(HINT);
    Some(refusal)
}

#[cfg(test)]
mod tests;

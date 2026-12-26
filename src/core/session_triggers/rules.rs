//! Trigger lifecycle for both in-memory and committed session views.
use crate::core::{SessionMeta, Status, TriggerSessionMeta};

const SETTLED_TRIGGER_TTL_MS: i64 = 3 * 86_400_000;
const ATTENTION_TRIGGER_TTL_MS: i64 = 14 * 86_400_000;

fn live(meta: &SessionMeta) -> bool {
    !meta.closing && meta.trashed_at_ms.is_none() && !meta.system
}

#[must_use]
pub fn active(meta: &SessionMeta, key: &str) -> bool {
    let key = key.trim();
    !key.is_empty()
        && live(meta)
        && meta.trigger.as_ref().is_some_and(|trigger| {
            trigger.correlation_key.as_deref() == Some(key)
                && !matches!(trigger.outcome.as_str(), "resolved" | "suppressed")
        })
}

#[must_use]
pub fn expired(
    meta: &SessionMeta,
    in_flight: bool,
    queued: usize,
    pins: Option<u32>,
    now_ms: i64,
) -> bool {
    live(meta)
        && !in_flight
        && queued == 0
        && meta.status != Status::Busy
        && (meta.status == Status::Exited || pins == Some(0))
        && meta
            .trigger
            .as_ref()
            .and_then(|t| t.auto_trash_at_ms)
            .is_some_and(|due| due <= now_ms)
}

fn normalize_trigger_outcome(status: &str, verdict: &str) -> (&'static str, i64) {
    if status != "completed" {
        return ("failed", ATTENTION_TRIGGER_TTL_MS);
    }
    match verdict {
        "resolved_by_ai" | "resolved" => ("resolved", SETTLED_TRIGGER_TTL_MS),
        "suppress_noise" | "suppressed" => ("suppressed", SETTLED_TRIGGER_TTL_MS),
        "needs_approval" => ("needs_approval", ATTENTION_TRIGGER_TTL_MS),
        _ => ("escalated", ATTENTION_TRIGGER_TTL_MS),
    }
}

pub fn settle(trigger: &mut TriggerSessionMeta, status: &str, verdict: &str, now_ms: i64) {
    let (outcome, ttl_ms) = normalize_trigger_outcome(status, verdict);
    trigger.outcome = outcome.to_owned();
    trigger.settled_at_ms = Some(now_ms);
    trigger.auto_trash_at_ms = Some(now_ms.saturating_add(ttl_ms));
}

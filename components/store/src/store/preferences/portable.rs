//! Comparison against the persisted owner document, repeated under its CAS
//! lock. Unresolved defaults and indirect routing effects stay closed.
use super::{DOC_TRANSLATION_SCOPE, Preferences, SKILLS_SCOPE};
use serde_json::Value;

fn group(before: &Value, after: &Value, limit: &str) -> bool {
    let Some(previous) = before.pointer(limit).and_then(Value::as_u64) else {
        return false;
    };
    let Some(proposed) = after.pointer(limit).and_then(Value::as_u64) else {
        return false;
    };
    let mut expected = before.clone();
    let Some(slot) = expected.pointer_mut(limit) else {
        return false;
    };
    *slot = Value::from(proposed);
    proposed <= previous && expected == *after
}
pub fn narrowing(current: &Preferences, changes: &Value) -> bool {
    let Some(fields) = changes.as_object() else {
        return false;
    };
    !fields.is_empty()
        && fields.iter().all(|(key, value)| {
            let prior = &current.values[key];
            match (current.scope.as_str(), key.as_str()) {
                ("about", "usage_order" | "usage_top_bar_hidden" | "machine_order") => true,
                ("trash", "retention_days") => value
                    .as_i64()
                    .is_some_and(|v| v >= super::trash_retention_days(Some(current))),
                (DOC_TRANSLATION_SCOPE | "context_rollover", "enabled") => {
                    value == prior || value == false
                }
                ("context_rollover", "min_context_tokens") => value
                    .as_u64()
                    .zip(prior.as_u64())
                    .is_some_and(|(next, old)| next >= old),
                ("context_rollover", "idle_minutes")
                | (
                    DOC_TRANSLATION_SCOPE,
                    "default_mode" | "target_lang" | "provider" | "model" | "reasoning_effort",
                ) => value == prior,
                (SKILLS_SCOPE, "review") => group(prior, value, "/rounds/high_max"),
                (SKILLS_SCOPE, "delegation") => {
                    let defaults = super::skills::defaults();
                    let builtin = &defaults["delegation"];
                    group(
                        if prior.is_null() { builtin } else { prior },
                        if value.is_null() { builtin } else { value },
                        "/default_max_parallel",
                    )
                }
                _ => false,
            }
        })
}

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
                (
                    "about",
                    "usage_order" | "usage_top_bar_hidden" | "usage_windows" | "machine_order",
                ) => true,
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

type Limits = std::collections::BTreeMap<String, u64>;
pub struct BlueprintLimits {
    pub before: Limits,
    pub after: Limits,
    pub ceiling: Limits,
}

fn limits(scope: &str, values: &Value, changes: &Value) -> Option<Limits> {
    let mut out = Limits::new();
    match scope {
        "context_rollover" => {
            let tokens = values["min_context_tokens"].as_u64()?;
            if !crate::context_rollover::MIN_CONTEXT_TOKENS_RANGE.contains(&tokens) {
                return None;
            }
            // Earlier renewal is the larger effect. A per-session enable
            // override can still use this threshold when the default is off.
            out.insert(
                "renewal_earliness".into(),
                crate::context_rollover::MIN_CONTEXT_TOKENS_RANGE.end() - tokens,
            );
            out.insert("enabled".into(), u64::from(values["enabled"].as_bool()?));
        }
        DOC_TRANSLATION_SCOPE => {
            out.insert("enabled".into(), u64::from(values["enabled"].as_bool()?));
        }
        SKILLS_SCOPE => {
            for (group, limit) in [
                ("review", "/rounds/high_max"),
                ("delegation", "/default_max_parallel"),
            ] {
                if changes.get(group).is_some() {
                    let defaults = super::skills::defaults();
                    let effective = values.get(group).unwrap_or(&defaults[group]);
                    out.insert(group.into(), effective.pointer(limit)?.as_u64()?);
                }
            }
        }
        _ => return None,
    }
    Some(out)
}

/// The comparator proves unchanged routing and checks all effective limits.
/// Existing authority suffices only for narrowing. Changes to a provider,
/// account, model, skill route or idle map require independent admission
/// evidence that these preference documents cannot supply.
pub fn blueprint_limits(current: &Preferences, changes: &Value) -> Option<BlueprintLimits> {
    let scope = current.scope.as_str();
    let before = limits(scope, &current.values, changes)?;
    let ceiling = if narrowing(current, changes) {
        before.clone()
    } else {
        // Only local rollover thresholds have an independent inherited
        // policy. Restoration must preserve the inherited provider map.
        let inherited = crate::context_rollover::default_preferences();
        if scope != "context_rollover"
            || current.values["idle_minutes"] != inherited["idle_minutes"]
            || changes
                .get("idle_minutes")
                .is_some_and(|map| map != &inherited["idle_minutes"])
        {
            return None;
        }
        limits(scope, &inherited, changes)?
    };
    let proposed = if scope == SKILLS_SCOPE {
        super::skills::patch(current, changes).ok()?
    } else {
        let mut proposed = current.values.clone();
        proposed
            .as_object_mut()?
            .extend(changes.as_object()?.clone());
        proposed
    };
    let after = limits(scope, &proposed, changes)?;
    if after
        .iter()
        .any(|(key, n)| ceiling.get(key).is_none_or(|max| n > max))
    {
        return None;
    }
    Some(BlueprintLimits {
        before,
        after,
        ceiling,
    })
}

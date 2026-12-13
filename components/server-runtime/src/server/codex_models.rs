//! Codex model policy for new work (chg-vr90x2): new Codex calls and spawns
//! run only `gpt-6.3-astra`; 6.2 models are retired for new work, and Astra
//! efforts above `high` need explicit human request or approval.
//!
//! Continuations and running sessions are outside this policy: they resolve
//! their recorded preset on their own pinned generation.

use serde_json::{Value, json};

/// Refusal for a fresh call or spawn naming a retired model or preset.
pub const RETIRED_CODE: &str = "model_retired";

/// The replacement every retired Codex choice points to.
pub const DEFAULT_PRESET: &str = "astra-6-3-medium";

/// Preset IDs earlier Codex generations signed for models now retired.
const RETIRED_PRESET_IDS: &[&str] = &["astra-medium", "astra-max", "luna-6-max"];

/// Astra efforts that never need approval. Unset (`default`) runs the native
/// default, which is `low` for 6.3.
const OPEN_EFFORTS: &[&str] = &["low", "medium", "high", "default", "none", "minimal"];

fn base(model: &str) -> &str {
    model.split_once('[').map_or(model, |(base, _)| base)
}

/// Whether `model` is a GPT 6.2 model, retired for new work.
pub fn retired_model(model: &str) -> bool {
    base(model).starts_with("gpt-6.2-")
}

/// Whether a signed Codex preset ID names a retired model by identity alone,
/// so a stale pin is refused even where no generation resolves it.
pub fn retired_preset_id(id: &str) -> bool {
    let id = id.strip_prefix("codex/").unwrap_or(id);
    id.starts_with("sol-6-2-") || id.contains("-6-2-") || RETIRED_PRESET_IDS.contains(&id)
}

fn astra(model: &str) -> bool {
    let model = base(model);
    model.starts_with("gpt-") && model.ends_with("-astra")
}

/// Whether running `model` at `effort` needs explicit human request or
/// approval: any Astra effort other than low, medium, high or unset,
/// including `xhigh`, `max`, `ultra`, `persistent` and unknown efforts.
pub fn restricted_effort(model: &str, effort: &str) -> bool {
    astra(model) && !OPEN_EFFORTS.contains(&effort)
}

/// The effort a preset value map selects, `default` when unset.
pub fn effort(values: &Value) -> &str {
    values["reasoning_effort"]
        .as_str()
        .or(values["effort"].as_str())
        .or(values["thought_level"].as_str())
        .unwrap_or("default")
}

/// The value map `choice` selects on a generation: a signed preset ID found
/// in `presets`, or a `custom:` option map.
pub fn values_of(presets: &Value, choice: &str) -> Option<Value> {
    if let Some(custom) = super::agent_tools::custom_values(choice) {
        return Some(json!(custom));
    }
    let id = choice.strip_prefix("codex/").unwrap_or(choice);
    presets
        .as_array()?
        .iter()
        .find(|preset| preset["id"].as_str() == Some(id))
        .map(|preset| preset["values"].clone())
}

/// The values an agent-chosen Codex session would start with: the named
/// preset's values overlaid by explicit `config` options. An effort without a
/// model inherits the generation default's model.
pub fn effective_values(presets: &Value, preset: Option<&str>, config: Option<&Value>) -> Value {
    let mut values = preset
        .and_then(|choice| values_of(presets, choice))
        .unwrap_or_else(|| json!({}));
    if let (Some(target), Some(config)) =
        (values.as_object_mut(), config.and_then(Value::as_object))
    {
        for (key, value) in config {
            target.insert(key.clone(), value.clone());
        }
    }
    if values.get("model").is_none()
        && let Some(model) = presets.as_array().and_then(|all| {
            all.iter()
                .find(|preset| preset["is_default"] == true)
                .and_then(|preset| preset["values"].get("model"))
        })
    {
        values["model"] = model.clone();
    }
    values
}

/// Whether a fresh choice (preset ID, `custom:` map or resolved values) is
/// retired for new work.
pub fn retired_choice(choice: &str, values: Option<&Value>) -> bool {
    retired_preset_id(choice)
        || values
            .and_then(|values| values["model"].as_str())
            .is_some_and(retired_model)
}

/// Whether resolved preset values select a restricted Astra effort.
pub fn restricted_values(values: &Value) -> bool {
    values["model"]
        .as_str()
        .is_some_and(|model| restricted_effort(model, effort(values)))
}

/// A signed generation without retired presets: automatic routing for fresh
/// Codex work never sees them.
pub fn without_retired(presets: &Value) -> Value {
    Value::Array(
        presets
            .as_array()
            .into_iter()
            .flatten()
            .filter(|preset| {
                !preset["id"].as_str().is_some_and(retired_preset_id)
                    && !preset["values"]["model"]
                        .as_str()
                        .is_some_and(retired_model)
            })
            .cloned()
            .collect(),
    )
}

pub fn retired_hint(choice: &str) -> String {
    format!(
        "{choice} names a GPT 6.2 model, which is retired for new work. Omit preset for automatic routing (Codex: GPT-6.3-Astra) or name an astra-6-3-* preset ({DEFAULT_PRESET} by default; astra-6-3-high only for the critical class). Existing 6.2 children can still be continued."
    )
}

pub const RESTRICTED_HINT: &str = "Astra efforts above high (xhigh, max, ultra, persistent) require an explicit human request or approval. Omit preset for automatic routing (astra-6-3-medium; astra-6-3-high for the critical class). Only when a stronger effort is genuinely warranted, ask the user in chat, or for calls resubmit with ask:true and notify:true to request one-time approval in Matrix.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retired_choices_cover_6_2_models_and_legacy_preset_ids() {
        for id in [
            "sol-6-2-medium",
            "sol-6-2-max",
            "codex/sol-6-2-high",
            "astra-medium",
            "astra-max",
            "luna-6-max",
        ] {
            assert!(retired_preset_id(id), "{id}");
        }
        for id in ["astra-6-3-medium", "codex/astra-6-3-max", "opus-max"] {
            assert!(!retired_preset_id(id), "{id}");
        }
        assert!(retired_model("gpt-6.2-sol"));
        assert!(retired_model("gpt-6.2-astra[1m]"));
        assert!(!retired_model("gpt-6.3-astra"));
        let custom = "custom:model=gpt-6.2-sol;reasoning_effort=medium";
        let values = values_of(&json!([]), custom).unwrap();
        assert!(retired_choice(custom, Some(&values)));
        let presets = json!([
            {"id":"astra-6-3-medium","values":{"model":"gpt-6.3-astra","reasoning_effort":"medium"}},
            {"id":"renamed","values":{"model":"gpt-6.2-sol","reasoning_effort":"medium"}},
            {"id":"sol-6-2-max","values":{"model":"gpt-6.2-sol","reasoning_effort":"max"}}
        ]);
        assert!(retired_choice(
            "renamed",
            values_of(&presets, "renamed").as_ref()
        ));
        assert_eq!(
            without_retired(&presets),
            json!([presets[0].clone()]),
            "automatic routing never sees a retired preset"
        );
    }

    #[test]
    fn agent_chosen_options_inherit_the_default_model() {
        let presets = json!([
            {"id":"astra-6-3-medium","is_default":true,"values":{"model":"gpt-6.3-astra","reasoning_effort":"medium"}},
            {"id":"astra-6-3-ultra","values":{"model":"gpt-6.3-astra","reasoning_effort":"ultra"}}
        ]);
        let effort_only = json!({"reasoning_effort":"persistent"});
        assert!(restricted_values(&effective_values(
            &presets,
            None,
            Some(&effort_only)
        )));
        assert!(restricted_values(&effective_values(
            &presets,
            Some("codex/astra-6-3-ultra"),
            None
        )));
        let downgrade = json!({"reasoning_effort":"medium"});
        assert!(!restricted_values(&effective_values(
            &presets,
            Some("astra-6-3-ultra"),
            Some(&downgrade)
        )));
        let retired = json!({"model":"gpt-6.2-sol"});
        let values = effective_values(&presets, Some("astra-6-3-medium"), Some(&retired));
        assert!(retired_model(values["model"].as_str().unwrap()));
    }

    #[test]
    fn only_astra_efforts_above_high_are_restricted() {
        for effort in ["xhigh", "max", "ultra", "persistent", "future-effort"] {
            assert!(restricted_effort("gpt-6.3-astra", effort), "{effort}");
        }
        for effort in ["low", "medium", "high", "default"] {
            assert!(!restricted_effort("gpt-6.3-astra", effort), "{effort}");
        }
        assert!(restricted_effort("gpt-6.2-astra", "max"));
        assert!(!restricted_effort("gpt-6.2-sol", "max"));
        assert!(!restricted_effort("claude-opus-5-5", "max"));
        assert!(restricted_values(
            &json!({"model":"gpt-6.3-astra","reasoning_effort":"ultra"})
        ));
        assert!(!restricted_values(&json!({"model":"gpt-6.3-astra"})));
    }
}

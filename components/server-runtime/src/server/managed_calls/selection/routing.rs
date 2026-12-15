//! Review and analysis routing from `models/routing.json` (docs/review-routing.md):
//! which reviewer preset a review gets automatically (with dynamic quota-pace
//! priority switching when configured on `high`), which explicit presets a
//! routine review may name, and which cheap preset an unnamed analysis or
//! context-ask call defaults to. Rows match resolved model values, never preset
//! IDs, because one signed ID can resolve to different models per generation.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Table {
    schema: u16,
    pub evidence: String,
    #[allow(dead_code, reason = "documentation for table editors")]
    note: String,
    providers: BTreeMap<String, Tiers>,
    costs: BTreeMap<String, Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tiers {
    #[serde(default)]
    high: Option<Tier>,
    #[serde(default)]
    routine: Option<Tier>,
    #[serde(default)]
    economy: Option<Tier>,
    #[serde(default)]
    elevated: Option<Tier>,
    #[serde(default)]
    critical: Option<Tier>,
    #[serde(default)]
    delegate: Option<DelegateTiers>,
    #[serde(default)]
    analysis: Option<AnalysisTiers>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DelegateTiers {
    routine: Tier,
    elevated: Tier,
    critical: Tier,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tier {
    auto: Vec<Row>,
    #[serde(default)]
    allow: Vec<Row>,
    #[serde(default)]
    quota_ample: Option<QuotaAmpleTier>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct QuotaAmpleTier {
    min_remaining_percent: f64,
    comfort_remaining_percent: f64,
    auto: Vec<Row>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnalysisTiers {
    auto: Vec<Row>,
    #[serde(default)]
    context_ask: Vec<Row>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    family: String,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    efforts: Vec<String>,
}

pub static TABLE: LazyLock<Option<Table>> = LazyLock::new(|| {
    let table: Table = serde_json::from_str(include_str!("../../../../../../models/routing.json"))
        .inspect_err(|error| tracing::error!(%error, "review routing table is invalid"))
        .ok()?;
    (table.schema == 1).then_some(table)
});

/// Outcome of evaluating cached quota headroom relative to reset time.
#[derive(Clone, Debug, PartialEq)]
pub struct QuotaAssessment {
    pub ample: bool,
    pub mode: &'static str,
    pub reason: &'static str,
    pub min_remaining_percent: Option<f64>,
    pub remaining_time_percent: Option<f64>,
}

impl QuotaAssessment {
    fn conserve(
        reason: &'static str,
        min_remaining_percent: Option<f64>,
        remaining_time_percent: Option<f64>,
    ) -> Self {
        Self {
            ample: false,
            mode: "conserve",
            reason,
            min_remaining_percent,
            remaining_time_percent,
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "mode": self.mode,
            "reason": self.reason,
            "min_remaining_percent": self.min_remaining_percent,
            "remaining_time_percent": self.remaining_time_percent,
        })
    }
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

fn collect_quota_windows(limits: &Value) -> Vec<&Value> {
    let mut windows = Vec::new();
    if let Some(by_id) = limits.get("rateLimitsByLimitId").and_then(Value::as_object) {
        let mut keys: Vec<&String> = by_id.keys().collect();
        keys.sort();
        for key in keys {
            let Some(detail) = by_id.get(key) else {
                continue;
            };
            for slot in ["primary", "secondary"] {
                if let Some(window) = detail.get(slot).filter(|v| v.is_object()) {
                    windows.push(window);
                }
            }
        }
    } else {
        for slot in ["primary", "secondary"] {
            if let Some(window) = limits.get(slot).filter(|v| v.is_object()) {
                windows.push(window);
            }
        }
    }
    windows
}

fn evaluate_quota(quota: Option<&Value>, now_ms: i64, policy: &QuotaAmpleTier) -> QuotaAssessment {
    let Some(quota) = quota else {
        return QuotaAssessment::conserve("quota_unavailable", None, None);
    };
    if quota["status"].as_str() != Some("available") {
        return QuotaAssessment::conserve("quota_unavailable", None, None);
    }
    if quota["stale"].as_bool().unwrap_or(true) {
        return QuotaAssessment::conserve("quota_stale", None, None);
    }
    let Some(limits) = quota.get("limits").filter(|v| v.is_object()) else {
        return QuotaAssessment::conserve("limits_missing", None, None);
    };
    let now_secs = (now_ms as f64) / 1000.0;
    let mut saw_window = false;
    let mut all_ample = true;
    let mut tightest_remaining: Option<f64> = None;
    let mut tightest_time: Option<f64> = None;
    let mut failure_reason = "behind_pace";

    for window in collect_quota_windows(limits) {
        let Some(used) = window.get("usedPercent").and_then(Value::as_f64) else {
            continue;
        };
        saw_window = true;
        let remaining = (100.0 - used).clamp(0.0, 100.0);
        let window_mins = window
            .get("windowDurationMins")
            .and_then(Value::as_f64)
            .filter(|&m| m > 0.0);
        let resets_at_secs = window
            .get("resetsAt")
            .and_then(Value::as_f64)
            .filter(|&t| t > 0.0)
            .map(|t| if t > 1e12 { t / 1000.0 } else { t });
        let remaining_time = match (window_mins, resets_at_secs) {
            (Some(mins), Some(reset)) if now_secs > 0.0 => {
                let left_secs = (reset - now_secs).max(0.0);
                Some((left_secs / (mins * 60.0) * 100.0).clamp(0.0, 100.0))
            }
            _ => None,
        };
        let meets_floor = remaining >= policy.min_remaining_percent;
        let meets_pace = remaining >= policy.comfort_remaining_percent
            || remaining_time.is_some_and(|time_left| remaining >= time_left);
        if !meets_floor || !meets_pace {
            if all_ample || !meets_floor {
                failure_reason = if !meets_floor {
                    "below_safety_floor"
                } else {
                    "behind_pace"
                };
            }
            all_ample = false;
        }
        if tightest_remaining.is_none_or(|prev| remaining < prev) {
            tightest_remaining = Some(round1(remaining));
            tightest_time = remaining_time.map(round1);
        }
    }

    if !saw_window {
        return QuotaAssessment::conserve("no_windows", None, None);
    }
    if all_ample {
        QuotaAssessment {
            ample: true,
            mode: "ample",
            reason: "headroom_ok",
            min_remaining_percent: tightest_remaining,
            remaining_time_percent: tightest_time,
        }
    } else {
        QuotaAssessment::conserve(failure_reason, tightest_remaining, tightest_time)
    }
}

/// Evaluate the `high` tier's dynamic quota headroom policy for `provider`,
/// when `models/routing.json` declares `quota_ample` for that provider.
pub fn high_quota_assessment(
    table: &Table,
    provider: &str,
    quota: Option<&Value>,
    now_ms: i64,
) -> Option<QuotaAssessment> {
    if super::relaxed_first_party_provider(provider) {
        return None;
    }
    let policy = table
        .providers
        .get(provider)?
        .high
        .as_ref()?
        .quota_ample
        .as_ref()?;
    Some(evaluate_quota(quota, now_ms, policy))
}

/// The model a preset resolves to, without a context suffix such as `[1m]`.
pub fn model(preset: &Value) -> Option<&str> {
    let model = preset["values"]["model"].as_str()?;
    Some(model.split_once('[').map_or(model, |(base, _)| base))
}

pub fn effort(preset: &Value) -> &str {
    preset["values"]["reasoning_effort"]
        .as_str()
        .or(preset["values"]["effort"].as_str())
        .or(preset["values"]["thought_level"].as_str())
        .unwrap_or("default")
}

/// Model family vocabulary for `analysis` / `context_ask` routing. Kept apart
/// from `selection::family` so non-reviewer models never enter reviewer pools.
pub(super) fn analysis_family(model: &str) -> Option<&'static str> {
    if let Some(reviewer) = super::family(model) {
        return Some(reviewer);
    }
    let base = model.split_once('[').map_or(model, |(base, _)| base);
    if base == "sonnet" || base.starts_with("claude-sonnet-") {
        Some("sonnet")
    } else if base.starts_with("gpt-") && base.ends_with("-luna") {
        Some("luna")
    } else if base.starts_with("deepseek-") {
        Some("deepseek")
    } else if base.starts_with("grok-") {
        Some("grok")
    } else {
        None
    }
}

impl Row {
    fn matches_with(&self, preset: &Value, family_of: fn(&str) -> Option<&'static str>) -> bool {
        let Some(model) = model(preset) else {
            return false;
        };
        if crate::account_controls::is_orchestrator_model(model) {
            return false;
        }
        family_of(model) == Some(self.family.as_str())
            && self
                .model
                .as_deref()
                .is_none_or(|expected| expected == model)
            && (self.efforts.is_empty() || self.efforts.iter().any(|e| e == effort(preset)))
    }

    fn matches(&self, preset: &Value) -> bool {
        self.matches_with(preset, super::family)
    }

    fn matches_analysis(&self, preset: &Value) -> bool {
        self.matches_with(preset, analysis_family)
    }
}

/// Which tier a fresh review resolves to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Level {
    High,
    Routine,
    Economy,
}

/// Coverage is by model identity over the whole runnable generation, so
/// excluding the caller's model, a family or an effort never turns a known
/// generation into an unknown one.
fn generation_covered(tiers: &Tiers, high: &Tier, routine: &Tier, coverage: &[Value]) -> bool {
    let rows = || {
        [high, routine]
            .into_iter()
            .chain(tiers.economy.as_ref())
            .flat_map(|tier| {
                tier.auto
                    .iter()
                    .chain(&tier.allow)
                    .chain(tier.quota_ample.iter().flat_map(|qa| qa.auto.iter()))
            })
    };
    !rows().any(|row| row.model.is_some())
        || rows().any(|row| {
            row.model.as_deref().is_some_and(|expected| {
                coverage
                    .iter()
                    .any(|preset| model(preset) == Some(expected))
            })
        })
}

/// The automatic preset first, then every other preset the tier admits, in
/// `pool` (strongest-first) order. `None` when the table has no review rows
/// for this Provider or generation; the caller then keeps the legacy order.
pub fn order(
    table: &Table,
    provider: &str,
    level: Level,
    pool: &[Value],
    coverage: &[Value],
    quota: Option<&Value>,
    now_ms: i64,
) -> Option<Ranked> {
    let tiers = table.providers.get(provider)?;
    let high = tiers.high.as_ref()?;
    let routine = tiers.routine.as_ref()?;
    let tier = match level {
        Level::High => high,
        Level::Routine => routine,
        Level::Economy => tiers.economy.as_ref().unwrap_or(routine),
    };
    let auto_rows: &[Row] = match (level, tier.quota_ample.as_ref()) {
        (Level::High, Some(qa))
            if !super::relaxed_first_party_provider(provider)
                && evaluate_quota(quota, now_ms, qa).ample =>
        {
            &qa.auto
        }
        _ => &tier.auto,
    };
    let bounds = if level == Level::High {
        None
    } else {
        Some(routine)
    };
    let admitted = |preset: &&Value| {
        bounds.is_none_or(|routine| {
            routine.allow.is_empty()
                || routine
                    .allow
                    .iter()
                    .chain(&routine.auto)
                    .chain(auto_rows.iter())
                    .any(|row| row.matches(preset))
        })
    };
    let known = generation_covered(tiers, high, routine, coverage);
    if !known {
        return None;
    }
    // The tier's automatic row, else (for example when the caller's own model
    // was excluded) the strongest preset the tier still admits.
    let automatic = auto_rows
        .iter()
        .find_map(|row| pool.iter().find(|preset| row.matches(preset)))
        // Never for the high tier: its explicit-only reviewers (Fable) need
        // the caller to name them. Codex Low is also explicit-only.
        .or_else(|| {
            (level != Level::High && provider != "codex")
                .then(|| pool.iter().find(|preset| admitted(preset)))
                .flatten()
        });
    let mut ordered: Vec<Value> = automatic.into_iter().cloned().collect();
    ordered.extend(
        pool.iter()
            .filter(admitted)
            .filter(|preset| automatic.is_none_or(|chosen| preset["id"] != chosen["id"]))
            .cloned(),
    );
    Some(Ranked {
        list: ordered,
        automatic: automatic.is_some(),
    })
}

/// First runnable preset matching `provider`'s `analysis` (or `context_ask`)
/// routing rows. Returns `None` when the table does not cover this Provider or
/// generation, leaving the Provider's own default untouched.
pub fn analysis_choice(
    table: &Table,
    provider: &str,
    runnable: &Value,
    context_ask: bool,
) -> Option<Value> {
    let analysis = table.providers.get(provider)?.analysis.as_ref()?;
    let pool = runnable.as_array()?;
    let rows = if context_ask && !analysis.context_ask.is_empty() {
        analysis.context_ask.iter().chain(&analysis.auto)
    } else {
        analysis.auto.iter().chain(&analysis.context_ask)
    };
    rows.clone()
        .find_map(|row| {
            if row.efforts.is_empty() {
                pool.iter().find(|preset| row.matches_analysis(preset))
            } else {
                row.efforts.iter().find_map(|wanted| {
                    pool.iter()
                        .find(|preset| effort(preset) == wanted && row.matches_analysis(preset))
                })
            }
        })
        .cloned()
}

/// Capabilities projection of `provider`'s automatic analysis / context-ask
/// choices with measured costs, or `null` when uncovered.
pub fn analysis_view(table: &Table, provider: &str, runnable: &Value) -> Value {
    if table
        .providers
        .get(provider)
        .and_then(|t| t.analysis.as_ref())
        .is_none()
    {
        return Value::Null;
    }
    let entry = |preset: Value| json!({"preset": preset["id"], "cost": cost(table, &preset)});
    json!({
        "evidence": table.evidence,
        "automatic": analysis_choice(table, provider, runnable, false).map(entry),
        "context_ask": analysis_choice(table, provider, runnable, true).map(entry),
    })
}

/// A tier's presets, the automatic choice first when one exists. Without
/// one, `list` holds only what a caller may name explicitly.
pub(in crate::server::managed_calls) struct Ranked {
    pub(in crate::server::managed_calls) list: Vec<Value>,
    pub(in crate::server::managed_calls) automatic: bool,
}

/// Measured cost of a preset's resolved model and effort, or `unknown`.
pub fn cost(table: &Table, preset: &Value) -> Value {
    model(preset)
        .and_then(|model| table.costs.get(&format!("{model}:{}", effort(preset))))
        .cloned()
        .unwrap_or_else(|| json!("unknown"))
}

/// Skill preferences are priorities, not strength grants. The routine bound
/// is separate from choosing a configured row (including a design row). Older
/// generations without an exact model row retain the known family/effort
/// ceiling, rather than allowing an unbounded legacy fallback.
pub(super) fn within_routine_ceiling(
    table: &Table,
    provider: &str,
    preset: &Value,
    coverage: &[Value],
) -> bool {
    let Some(tiers) = table.providers.get(provider) else {
        return false;
    };
    let (Some(high), Some(routine)) = (tiers.high.as_ref(), tiers.routine.as_ref()) else {
        return false;
    };
    let Some(resolved) = model(preset) else {
        return false;
    };
    let known = generation_covered(tiers, high, routine, coverage);
    routine
        .allow
        .iter()
        .chain(&routine.auto)
        .chain(tiers.economy.iter().flat_map(|tier| tier.auto.iter()))
        .any(|row| {
            if known {
                row.matches(preset)
            } else {
                // Unknown generation retains the established family/effort
                // bound, rather than widening to legacy strongest-first.
                super::family(resolved) == Some(row.family.as_str())
                    && (row.efforts.is_empty() || row.efforts.iter().any(|e| e == effort(preset)))
            }
        })
}

/// Tightest observed remaining quota for the actual target account. No
/// substitution is justified by stale, malformed, or already reset windows.
pub(super) fn fresh_remaining_percent(provider: &str, quota: Option<(&Value, i64)>) -> Option<f64> {
    if super::relaxed_first_party_provider(provider) {
        return None;
    }
    let (quota, now_ms) = quota?;
    if quota["status"] != "available" || quota["stale"] != false {
        return None;
    }
    let limits = quota.get("limits")?.as_object()?;
    let limits_value = &quota["limits"];
    let mut windows = collect_quota_windows(limits_value);
    if windows.is_empty()
        && let Some(legacy) = limits.get("rateLimits")
    {
        windows = collect_quota_windows(legacy);
    }
    windows
        .into_iter()
        .filter_map(|window| {
            if let Some(reset) = window.get("resetsAt").and_then(Value::as_f64) {
                let reset_ms = if reset > 1e12 { reset } else { reset * 1000.0 };
                if reset_ms <= now_ms as f64 {
                    return None;
                }
            }
            let used = window.get("usedPercent")?.as_f64()?;
            (0.0..=100.0).contains(&used).then_some(100.0 - used)
        })
        .reduce(f64::min)
}

/// Shadow-only class rows. Unlike legacy admission, absence never widens a ceiling.
pub(super) fn shadow_rows(
    provider: &str,
    role: &str,
    class: crate::machine_protocol::execution::Class,
    pool: &[Value],
    include_allow: bool,
) -> Vec<Value> {
    use crate::machine_protocol::execution::Class;
    let Some(tiers) = TABLE.as_ref().and_then(|t| t.providers.get(provider)) else {
        return vec![];
    };
    let delegation = matches!(role, "implementer" | "explorer" | "ui-designer");
    if matches!(role, "analyst" | "context-asker") {
        let Some(analysis) = &tiers.analysis else {
            return vec![];
        };
        let (first, second) = if role == "context-asker" && !analysis.context_ask.is_empty() {
            (&analysis.context_ask, &analysis.auto)
        } else {
            (&analysis.auto, &analysis.context_ask)
        };
        return first
            .iter()
            .chain(second)
            .flat_map(|row| {
                let mut matches: Vec<_> = pool
                    .iter()
                    .filter(|p| row.matches_analysis(p))
                    .cloned()
                    .collect();
                matches.sort_by_key(|p| {
                    row.efforts
                        .iter()
                        .position(|e| e == effort(p))
                        .unwrap_or(usize::MAX)
                });
                matches
            })
            .collect();
    }
    let tier = if delegation {
        tiers.delegate.as_ref().map(|d| match class {
            Class::Routine => &d.routine,
            Class::Elevated => &d.elevated,
            Class::Critical => &d.critical,
        })
    } else {
        None
    }
    .or_else(|| match class {
        Class::Routine => tiers.routine.as_ref(),
        Class::Elevated => tiers.elevated.as_ref().or(tiers.routine.as_ref()),
        Class::Critical => tiers.critical.as_ref().or(tiers.high.as_ref()),
    });
    let Some(tier) = tier else { return vec![] };
    tier.auto
        .iter()
        .chain(tier.allow.iter().filter(|_| include_allow))
        .flat_map(|row| pool.iter().filter(|p| row.matches_analysis(p)))
        .cloned()
        .collect()
}

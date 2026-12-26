//! Indexed turn-level prompt-cache telemetry projection (`turn_cache_facts`).
//!
//! Each completed `Event::TurnEnd` is projected into `turn_cache_facts`: on
//! PostgreSQL inside the event-batch transaction, on SQLite in `evals.sqlite`
//! right after its commit. It is preserved before `Clear` or session purge, and reconciled in bounded keyset batches on startup so
//! historical turns (including turns written during a Controller rollback) are
//! filled without ever overwriting live-captured turn-time attribution.
//!
//! Token accounting invariant: `TurnUsage.uncached_input_tokens` equals
//! `input_tokens - cached_input_tokens` and therefore already includes
//! `cache_write_tokens` (e.g. Claude Messages). Normalization stores disjoint
//! partitions (`cached_read_tokens`, `cache_write_tokens`,
//! `other_uncached_input_tokens`) and preserves `None` for unreported fields
//! instead of coercing unknown values to zero.

mod queries;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::agent_model::TurnUsage;

pub(in crate::store) use queries::place::with_facts;
pub(in crate::store) use queries::{
    BackfillState, ReadyFact, project_events_pg, project_missing_for_session_pg,
    ready_events_sqlite, upsert_event_row_pg, upsert_event_row_sqlite,
};

/// Default retention window for `turn_cache_facts` rows (days).
pub const DEFAULT_RETENTION_DAYS: i64 = 90;
/// Maximum safe integer (JS `Number.MAX_SAFE_INTEGER`) matching `TurnUsage`.
pub(super) const MAX_SAFE_TOKENS: u64 = 9_007_199_254_740_991;
const MAX_MODEL_BYTES: usize = 120;
const MAX_PROMPT_ORIGIN_BYTES: usize = 32;
const MAX_VERSION_BYTES: usize = 128;
const MAX_AGENT_SESSION_ID_BYTES: usize = 256;
const MAX_MODELS_IN_RESPONSE: i64 = 16;
const MAX_RECENT_TURNS: usize = 100;

/// Closed vocabulary classifying why a turn's prompt cache may have reset or
/// resumed across a lifecycle boundary, strictly derived from durable Cowboy
/// lifecycle receipts and native session ID correlation rather than guessing
/// from token counters alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResumeCause {
    /// Cowboy explicitly rolled over context (`context_rolled_over`).
    ContextRenewal,
    AgentSwitch,
    /// Durable `Lifecycle { Exited, detail: "hibernated" }` receipt between turns.
    HibernationResume,
    /// Non-hibernation native thread resume/switch correlated via `agent_session_id`.
    NativeResume,
    /// Worker generation/epoch rolled or exited without hibernation or proved same-thread resume.
    WorkerEpochChange,
    /// Continuous warm worker saw a zero-cached-read miss on substantial input
    /// with no Cowboy lifecycle, generation, or native-thread boundary.
    UnknownVendorRetention,
}

impl ResumeCause {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ContextRenewal => "context_renewal",
            Self::AgentSwitch => "agent_switch",
            Self::HibernationResume => "hibernation_resume",
            Self::NativeResume => "native_resume",
            Self::WorkerEpochChange => "worker_epoch_change",
            Self::UnknownVendorRetention => "unknown_vendor_retention",
        }
    }
}

/// Inputs for classifying a turn's cache-resume cause strictly from durable
/// receipts and native thread correlation.
#[derive(Debug, Clone, Copy)]
#[allow(clippy::struct_excessive_bools)]
pub struct ResumeCauseInput<'a> {
    pub has_prior_turn: bool,
    pub renewed: bool,
    pub agent_switched: bool,
    pub compacted: bool,
    pub prev_compacted: bool,
    pub hibernated_between: bool,
    pub worker_restarted_between: bool,
    pub live_correlation: bool,
    pub prev_agent_session_id: Option<&'a str>,
    pub curr_agent_session_id: Option<&'a str>,
    pub prev_generation_digest: Option<&'a str>,
    pub curr_generation_digest: Option<&'a str>,
    pub prev_model: Option<&'a str>,
    pub curr_model: Option<&'a str>,
    pub prev_usage_observed: bool,
    pub usage: Option<NormalizedTurnCacheUsage>,
}

/// Minimum inclusive input tokens before a zero-cached-read turn on an
/// unbroken warm worker is classified as `unknown_vendor_retention`.
const VENDOR_RETENTION_MIN_INPUT_TOKENS: i64 = 1024;

/// Classify a turn's cache-resume cause without mislabeling vendor-side misses
/// as Cowboy cold resumes or vice versa.
#[must_use]
pub fn classify_resume_cause(input: &ResumeCauseInput<'_>) -> Option<ResumeCause> {
    if !input.has_prior_turn {
        return None;
    }
    if input.renewed {
        return Some(ResumeCause::ContextRenewal);
    }
    if input.agent_switched {
        return Some(ResumeCause::AgentSwitch);
    }
    if input.hibernated_between {
        return Some(ResumeCause::HibernationResume);
    }
    if !input.live_correlation {
        // Historical backfill cannot observe the past turn's generation digest
        // or native conversation ID; avoid fabricating epoch/thread/vendor
        // attribution beyond durable event receipts above.
        return None;
    }
    let prev_gen = input.prev_generation_digest.filter(|s| !s.is_empty());
    let curr_gen = input.curr_generation_digest.filter(|s| !s.is_empty());
    let generation_changed =
        matches!((prev_gen, curr_gen), (Some(prev), Some(curr)) if prev != curr);
    let same_generation = matches!((prev_gen, curr_gen), (Some(prev), Some(curr)) if prev == curr);
    let prev_thread = input.prev_agent_session_id.filter(|s| !s.is_empty());
    let curr_thread = input.curr_agent_session_id.filter(|s| !s.is_empty());
    let same_native_thread =
        matches!((prev_thread, curr_thread), (Some(prev), Some(curr)) if prev == curr);
    let native_thread_changed =
        matches!((prev_thread, curr_thread), (Some(prev), Some(curr)) if prev != curr);
    let prev_model = input.prev_model.filter(|s| !s.is_empty());
    let curr_model = input.curr_model.filter(|s| !s.is_empty());
    let same_model = matches!((prev_model, curr_model), (Some(prev), Some(curr)) if prev == curr);
    if generation_changed {
        return Some(ResumeCause::WorkerEpochChange);
    }
    if input.worker_restarted_between {
        return if same_native_thread {
            Some(ResumeCause::NativeResume)
        } else {
            Some(ResumeCause::WorkerEpochChange)
        };
    }
    if native_thread_changed {
        return Some(ResumeCause::NativeResume);
    }
    // M25 + M27: Only attribute `unknown_vendor_retention` when continuity of
    // native thread, worker generation, and model is positively proved on BOTH
    // turns and neither this window nor the preceding compacting turn crossed a
    // compaction boundary.
    if !input.compacted
        && !input.prev_compacted
        && input.prev_usage_observed
        && same_native_thread
        && same_generation
        && same_model
        && let Some(usage) = input.usage
        && usage.inclusive_input_tokens >= VENDOR_RETENTION_MIN_INPUT_TOKENS
        && usage.cached_read_tokens == Some(0)
    {
        return Some(ResumeCause::UnknownVendorRetention);
    }
    None
}

/// Estimated prefix layer where reuse stopped; not a causal diagnosis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheBreakSegment {
    Tools,
    Instructions,
    History,
}

impl CacheBreakSegment {
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Tools => "tools",
            Self::Instructions => "instructions",
            Self::History => "history",
        }
    }
}

#[derive(Debug, Clone, Copy)]
#[allow(clippy::struct_excessive_bools)]
pub struct BreakSegmentInput {
    pub has_prior_turn: bool,
    pub renewed: bool,
    pub compacted: bool,
    pub prev_compacted: bool,
    pub usage: Option<NormalizedTurnCacheUsage>,
}

#[must_use]
pub fn classify_break_segment(input: &BreakSegmentInput) -> Option<CacheBreakSegment> {
    if !input.has_prior_turn || input.renewed || input.compacted || input.prev_compacted {
        return None;
    }
    // Turn usage sums all LLM requests, so adjacent turns can have very
    // different totals even when the cache remains warm.
    let usage = input.usage?;
    let current = i128::from(usage.inclusive_input_tokens);
    let cached = i128::from(usage.cached_read_tokens?);
    if current < 4096 || cached < 0 || cached * 10 >= current * 7 || current - cached < 2048 {
        return None;
    }
    Some(if cached < 512 {
        CacheBreakSegment::Tools
    } else if cached < 16_384 {
        CacheBreakSegment::Instructions
    } else {
        CacheBreakSegment::History
    })
}

/// Disjoint token breakdown for one turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NormalizedTurnCacheUsage {
    pub total_tokens: i64,
    pub inclusive_input_tokens: i64,
    pub cached_read_tokens: Option<i64>,
    pub cache_write_tokens: Option<i64>,
    pub other_uncached_input_tokens: Option<i64>,
    pub output_tokens: i64,
    pub reasoning_tokens: Option<i64>,
}

/// Provider-aware wrapper around [`normalize_turn_usage`] that normalizes
/// zero-defaulted `cache_write_tokens` to `None` on providers without separate
/// cache-write metering while preserving genuine `Some(0)` for `claude-code`
/// and any future positive write count on any provider.
#[must_use]
pub fn normalize_turn_usage_for_provider(
    provider: &str,
    usage: Option<&TurnUsage>,
) -> Option<NormalizedTurnCacheUsage> {
    let usage = usage?;
    if usage.cache_write_tokens == Some(0)
        && !crate::runtime_wire::provider_reports_zero_cache_write_meaningfully(provider)
    {
        let mut adjusted = *usage;
        adjusted.cache_write_tokens = None;
        return normalize_turn_usage(Some(&adjusted));
    }
    normalize_turn_usage(Some(usage))
}

/// Normalize one `TurnUsage` into disjoint, self-consistent token counters.
///
/// Returns `None` if input is absent or fails accounting invariants (e.g.
/// `cached_read > inclusive_input`, `cache_write > uncached_total`, or
/// inconsistent `uncached_input_tokens`). Missing cache fields stay `None`.
#[must_use]
pub fn normalize_turn_usage(usage: Option<&TurnUsage>) -> Option<NormalizedTurnCacheUsage> {
    let usage = usage?;
    if usage.total_tokens > MAX_SAFE_TOKENS
        || usage.input_tokens > MAX_SAFE_TOKENS
        || usage.output_tokens > MAX_SAFE_TOKENS
    {
        return None;
    }
    if usage.input_tokens.checked_add(usage.output_tokens) != Some(usage.total_tokens) {
        return None;
    }
    let inclusive_input = usage.input_tokens;
    let cached_read = usage.cached_input_tokens;
    if cached_read.is_some_and(|read| read > inclusive_input) {
        return None;
    }
    let derived_uncached = cached_read
        .map(|read| inclusive_input - read)
        .or(usage.uncached_input_tokens);
    if let (Some(derived), Some(raw)) = (derived_uncached, usage.uncached_input_tokens)
        && derived != raw
    {
        return None;
    }
    if derived_uncached.is_some_and(|uncached| uncached > inclusive_input) {
        return None;
    }
    let cache_write = usage.cache_write_tokens;
    if let (Some(write), Some(uncached)) = (cache_write, derived_uncached)
        && write > uncached
    {
        return None;
    }
    if cache_write.is_some_and(|write| write > inclusive_input) {
        return None;
    }
    if usage
        .reasoning_tokens
        .is_some_and(|reasoning| reasoning > usage.output_tokens)
    {
        return None;
    }
    let other_uncached = match (derived_uncached, cache_write) {
        (Some(uncached), Some(write)) => Some(uncached - write),
        _ => None,
    };

    Some(NormalizedTurnCacheUsage {
        total_tokens: i64::try_from(usage.total_tokens).ok()?,
        inclusive_input_tokens: i64::try_from(inclusive_input).ok()?,
        cached_read_tokens: cached_read.map(i64::try_from).transpose().ok()?,
        cache_write_tokens: cache_write.map(i64::try_from).transpose().ok()?,
        other_uncached_input_tokens: other_uncached.map(i64::try_from).transpose().ok()?,
        output_tokens: i64::try_from(usage.output_tokens).ok()?,
        reasoning_tokens: usage.reasoning_tokens.map(i64::try_from).transpose().ok()?,
    })
}

pub(super) fn sanitize_text(input: &str, max_bytes: usize) -> String {
    let cleaned = if input.contains('\0') {
        input.replace('\0', "")
    } else {
        input.to_owned()
    };
    let trimmed = cleaned.trim();
    if trimmed.len() <= max_bytes {
        return trimmed.to_owned();
    }
    let mut cut = max_bytes;
    while cut > 0 && !trimmed.is_char_boundary(cut) {
        cut -= 1;
    }
    trimmed[..cut].to_owned()
}

/// Normalize arbitrary stop-reason strings (including multi-line provider error
/// payloads or strings containing embedded NUL bytes) onto a closed, safe label
/// set so malformed runtime stop reasons can never abort PostgreSQL writes.
#[must_use]
pub fn normalize_stop_reason(raw: &str) -> &'static str {
    let cleaned = if raw.contains('\0') {
        raw.replace('\0', "")
    } else {
        raw.to_owned()
    };
    let trimmed = cleaned.trim();
    if trimmed.eq_ignore_ascii_case("endturn") || trimmed.eq_ignore_ascii_case("end_turn") {
        "end_turn"
    } else if trimmed.eq_ignore_ascii_case("cancelled") || trimmed.eq_ignore_ascii_case("canceled")
    {
        "cancelled"
    } else if trimmed.eq_ignore_ascii_case("maxtokens")
        || trimmed.eq_ignore_ascii_case("max_tokens")
    {
        "max_tokens"
    } else if trimmed.eq_ignore_ascii_case("maxturnrequests")
        || trimmed.eq_ignore_ascii_case("max_turn_requests")
    {
        "max_turn_requests"
    } else if trimmed.eq_ignore_ascii_case("refusal") {
        "refusal"
    } else if trimmed.eq_ignore_ascii_case("error") || trimmed.starts_with("error:") {
        "error"
    } else if trimmed.is_empty() {
        "unknown"
    } else {
        "other"
    }
}

fn active_model_option(config_options: Option<&Value>) -> Option<&Value> {
    config_options?
        .as_array()?
        .iter()
        .find(|option| option.get("id").and_then(Value::as_str) == Some("model"))
}

fn provider_declared_equivalences(option: &Value, expected: &str) -> Vec<String> {
    let Some(current) = option.get("currentValue").and_then(Value::as_str) else {
        return Vec::new();
    };
    let Some(equivalence) = option.pointer("/_meta/cowboy.dev~1configuration-equivalence") else {
        return Vec::new();
    };
    if equivalence["schema"] != 1
        || equivalence.get("value").and_then(Value::as_str) != Some(current)
    {
        return Vec::new();
    }
    let Some(values) = equivalence["equivalent_values"].as_array() else {
        return Vec::new();
    };
    if values.len() > 8 || !values.iter().all(Value::is_string) {
        return Vec::new();
    }
    let mut set = Vec::with_capacity(values.len() + 2);
    let current_norm = normalize_model_value(current);
    if !current_norm.is_empty() {
        set.push(current_norm);
    }
    let current_clean = sanitize_text(current, MAX_MODEL_BYTES);
    if !current_clean.is_empty() {
        set.push(current_clean);
    }
    for val in values {
        if let Some(s) = val.as_str() {
            let clean = sanitize_text(s, MAX_MODEL_BYTES);
            if !clean.is_empty() {
                set.push(clean);
            }
        }
    }
    if set
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(expected))
    {
        set
    } else {
        Vec::new()
    }
}

fn extract_worker_confirmed_model(config_options: Option<&Value>) -> Option<String> {
    let option = active_model_option(config_options)?;
    let current = option.get("currentValue").and_then(Value::as_str)?;
    let normalized = normalize_model_value(current);
    (!normalized.is_empty()).then_some(normalized)
}

fn extract_preference_model(config_preferences: Option<&Value>) -> Option<String> {
    config_preferences
        .and_then(|value| value.get("model"))
        .and_then(Value::as_str)
        .map(normalize_model_value)
        .filter(|value| !value.is_empty())
}

fn strip_context_suffix(model: &str) -> &str {
    model
        .strip_suffix("[1m]")
        .or_else(|| model.strip_suffix("[1M]"))
        .unwrap_or(model)
}

/// Match Claude Code's built-in non-versioned model aliases (`default`, `opus`,
/// `sonnet`, `haiku`, with optional `[1m]`) against concrete Claude billing
/// model IDs when the provider did not attach an explicit equivalence class.
/// Intentionally excludes `fable` so per-version Fable equivalence classes stay
/// strictly provider-declared.
fn matches_claude_builtin_alias(selected: &str, observed: &str) -> bool {
    let alias = strip_context_suffix(selected).to_ascii_lowercase();
    let concrete = strip_context_suffix(observed).to_ascii_lowercase();
    match alias.as_str() {
        "default" => concrete.starts_with("claude-"),
        "opus" => concrete.starts_with("claude-opus-"),
        "sonnet" => concrete.starts_with("claude-sonnet-"),
        "haiku" => concrete.starts_with("claude-haiku-"),
        _ => false,
    }
}

fn matches_selected_model(
    selected: &str,
    observed: &str,
    declared_equivalences: &[String],
) -> bool {
    selected.eq_ignore_ascii_case(observed)
        || declared_equivalences
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(observed))
}

fn matches_observed_usage_model(
    selected: &str,
    observed: &str,
    declared_equivalences: &[String],
) -> bool {
    matches_selected_model(selected, observed, declared_equivalences)
        || (declared_equivalences.is_empty() && matches_claude_builtin_alias(selected, observed))
}

fn extract_claude_meta_model(last_usage: Option<&Value>) -> Option<String> {
    last_usage?
        .pointer("/raw/_meta/_claude~1model")
        .and_then(Value::as_str)
        .map(|value| sanitize_text(value, MAX_MODEL_BYTES))
        .filter(|value| !value.is_empty())
}

/// Extract the best unambiguous worker-confirmed live turn-time model
/// identifier from session metadata.
///
/// Uses worker-confirmed `last_usage.raw._meta["_claude/model"]`,
/// `last_usage.raw._cowboy.modelUsage`, and `config_options` (`id == "model"`),
/// matching strictly by exact identifier, the active `"model"` option's
/// provider-declared `cowboy.dev/configuration-equivalence` metadata, or
/// built-in Claude family aliases (`default`/`opus`/`sonnet`/`haiku`) when no
/// explicit equivalence class is declared. Never falls back to unconfirmed user
/// `config_preferences` when worker model evidence is absent, and returns
/// `None` (`unknown`) whenever a pending user preference switch conflicts with
/// the worker-confirmed option or usage so a real model switch can never be
/// misclassified as vendor cache loss.
#[must_use]
pub fn extract_session_model(
    last_usage: Option<&Value>,
    config_preferences: Option<&Value>,
    config_options: Option<&Value>,
) -> Option<String> {
    let worker_model = extract_worker_confirmed_model(config_options);
    let pref_model = extract_preference_model(config_preferences);
    let equivalences = worker_model
        .as_deref()
        .and_then(|wm| active_model_option(config_options).map(|opt| (opt, wm)))
        .map_or_default(|(opt, wm)| provider_declared_equivalences(opt, wm));

    // R3-F12: Validate any pending user preference against the worker-confirmed
    // model and its declared equivalence set BEFORE inspecting usage rows so
    // `worker_model`'s alias list can never hide a conflicting preference.
    if let (Some(wm), Some(pm)) = (worker_model.as_deref(), pref_model.as_deref())
        && !matches_selected_model(wm, pm, &equivalences)
    {
        return None;
    }

    // Per-turn worker-confirmed concrete billing model emitted by claude-agent-acp
    // on `usage_update._meta["_claude/model"]`. Unlike cumulative `modelUsage`,
    // this reflects the current turn directly even when subagents ran on Haiku.
    if let Some(meta_model) = extract_claude_meta_model(last_usage) {
        if let Some(wm) = worker_model.as_deref() {
            if matches_observed_usage_model(wm, &meta_model, &equivalences) {
                return Some(meta_model);
            }
            return None;
        }
        if let Some(pm) = pref_model.as_deref()
            && !pm.eq_ignore_ascii_case(&meta_model)
            && !matches_claude_builtin_alias(pm, &meta_model)
        {
            return None;
        }
        return Some(meta_model);
    }

    let usage_models: Vec<String> = last_usage
        .and_then(|value| value.pointer("/raw/_cowboy/modelUsage"))
        .and_then(Value::as_array)
        .map_or_default(|rows| {
            rows.iter()
                .filter_map(|row| {
                    row.get("model")
                        .and_then(Value::as_str)
                        .map(|value| sanitize_text(value, MAX_MODEL_BYTES))
                        .filter(|value| !value.is_empty())
                })
                .collect()
        });

    match usage_models.as_slice() {
        [] => worker_model,
        [only] => {
            if let Some(wm) = worker_model.as_deref() {
                if !matches_observed_usage_model(wm, only, &equivalences) {
                    return None;
                }
            } else if let Some(pm) = pref_model.as_deref()
                && !pm.eq_ignore_ascii_case(only)
                && !matches_claude_builtin_alias(pm, only)
            {
                return None;
            }
            Some(only.clone())
        }
        many => {
            let wm = worker_model.as_deref()?;
            let mut matches = many
                .iter()
                .filter(|observed| matches_observed_usage_model(wm, observed, &equivalences));
            let first = matches.next()?;
            if matches.next().is_some() {
                return None;
            }
            Some(first.clone())
        }
    }
}

fn normalize_model_value(raw: &str) -> String {
    let cleaned = sanitize_text(raw, MAX_MODEL_BYTES * 2);
    if cleaned.starts_with('[')
        && let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&cleaned)
        && let Some(last) = items.last().and_then(Value::as_str)
    {
        return sanitize_text(last, MAX_MODEL_BYTES);
    }
    sanitize_text(&cleaned, MAX_MODEL_BYTES)
}

pub(super) fn classify_prompt_origin(payload: &Value) -> String {
    let Some(update) = payload.get("update") else {
        return "unknown".to_owned();
    };
    if let Some(actor) = update
        .pointer("/promptOrigin/actor")
        .and_then(Value::as_str)
        .map(|value| sanitize_text(&value.to_ascii_lowercase(), MAX_PROMPT_ORIGIN_BYTES))
        .filter(|value| !value.is_empty())
    {
        return actor;
    }
    if update.get("autoResumed").and_then(Value::as_bool) == Some(true) {
        return "auto_resume".to_owned();
    }
    if update
        .pointer("/content/text")
        .and_then(Value::as_str)
        .is_some_and(|text| text.starts_with("<system-reminder>"))
    {
        return "system_reminder".to_owned();
    }
    "human".to_owned()
}

/// Aggregated turn-level cache efficiency totals over a window or session.
///
/// Token sums accumulate in checked 128-bit arithmetic (split into 30-bit SQL
/// limbs so neither SQLite `SUM` nor PostgreSQL `BIGINT` can overflow) and
/// clamp to `MAX_SAFE_TOKENS` (`2^53 - 1`) for exact JavaScript JSON numbers;
/// `totals_saturated` is `true` if any token sum exceeded `2^53 - 1` (ratios
/// are always computed from full 128-bit sums before clamping).
///
/// Token sums stay `None` when no contributing turn reported valid usage/cache
/// counters, preserving `Some(0)` strictly for genuinely observed zero-token
/// turns. `observed_cache_write_turns` and `cache_write_tokens` track write
/// telemetry independently of `cached_read_tokens`, while
/// `other_uncached_input_tokens` is populated only when every observed-cache
/// turn has a complete disjoint `cached_read + cache_write + other_uncached`
/// breakdown and no unpaired write-only turn skews the cohort.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CacheMetricsTotals {
    pub total_turns: u64,
    pub eligible_turns: u64,
    pub observed_usage_turns: u64,
    pub observed_cache_turns: u64,
    pub observed_cache_write_turns: u64,
    pub renewed_turns: u64,
    pub compacted_turns: u64,
    pub inclusive_input_tokens: Option<u64>,
    pub observed_cache_input_tokens: Option<u64>,
    pub cached_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub uncached_input_tokens: Option<u64>,
    pub other_uncached_input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
    /// `sum(cached_read_tokens) / sum(observed_cache_input_tokens)` strictly
    /// over turns that reported both inclusive input and cached read counters.
    pub cached_input_share: Option<f64>,
    /// `sum(uncached_input_tokens) / sum(observed_cache_input_tokens)`.
    pub uncached_input_share: Option<f64>,
    /// `true` when at least one token sum exceeded JS `Number.MAX_SAFE_INTEGER`
    /// (`2^53 - 1`) and was clamped for exact JSON serialization.
    #[serde(default)]
    pub totals_saturated: bool,
}

/// Per-model breakdown inside an account or session cache metrics response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelCacheMetrics {
    pub model: String,
    pub totals: CacheMetricsTotals,
}

/// Scoped coverage metadata accompanying every authorized cache response.
///
/// Timestamps are computed strictly from the authorized account or session's
/// own projected facts; installation-wide backfill counters are never exposed
/// on scoped endpoints.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CacheMetricsCoverage {
    pub accounting_source: String,
    pub granularity: String,
    pub backfill_complete: bool,
    pub oldest_fact_ms: Option<i64>,
    pub newest_fact_ms: Option<i64>,
    pub usage_coverage_ratio: Option<f64>,
    pub cache_coverage_ratio: Option<f64>,
}

/// One projected turn row exposed for session-level diagnostic disclosure.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TurnCacheFact {
    pub turn_end_seq: u64,
    pub occurred_at_ms: i64,
    pub model: Option<String>,
    pub stop_reason: String,
    pub prompt_origin: String,
    pub idle_gap_ms: Option<i64>,
    pub renewed: bool,
    pub compacted: bool,
    pub usage_observed: bool,
    pub inclusive_input_tokens: Option<u64>,
    pub cached_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub uncached_input_tokens: Option<u64>,
    pub other_uncached_input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
    pub cached_input_share: Option<f64>,
    pub accounting_source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_cause: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub break_segment: Option<String>,
}

/// Account-scoped cache efficiency read model.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AccountCacheMetrics {
    pub provider: String,
    pub provider_account_id: String,
    pub window: String,
    pub from_ms: i64,
    pub to_ms: i64,
    pub totals: CacheMetricsTotals,
    pub by_model: Vec<ModelCacheMetrics>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub resume_causes: BTreeMap<String, u64>,
    pub coverage: CacheMetricsCoverage,
}

/// Session-scoped cache efficiency read model.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionCacheMetrics {
    pub session_id: String,
    pub provider: String,
    pub provider_account_id: String,
    pub totals: CacheMetricsTotals,
    pub by_model: Vec<ModelCacheMetrics>,
    pub recent_turns: Vec<TurnCacheFact>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub break_segments: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub resume_causes: BTreeMap<String, u64>,
    pub coverage: CacheMetricsCoverage,
}

/// Result of one bounded background backfill/reconciliation batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackfillProgress {
    pub scanned_events: usize,
    pub rows_projected: usize,
    pub completed: bool,
    pub cursor_session_id: String,
    pub cursor_seq: i64,
}

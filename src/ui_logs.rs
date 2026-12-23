//! Diagnostic records of the browser UI, such as transcript scroll and composer
//! traces. They are kept by the Vela collector on this host, in a stream of
//! their own, and read from its store.
//!
//! Nothing here is part of a turn. A batch is acknowledged only once Vela has
//! it on disk; otherwise the browser keeps it in its spool and tries again.

use crate::analytical_query::{
    self as query, CURSOR_ERROR, DIAGNOSTICS_TIME_RANGE_LIMITS, MAX_FUTURE_SKEW_MS,
    ResolvedTimeRange, StringFilter, TimeRangeQuery, valid_token,
};
use crate::observability::redact_message;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
pub use signal_codes::UiDomain;
use signal_codes::{FieldKind, SignalCode, UI_DOMAINS};
use std::collections::BTreeSet;
use std::time::Duration;
mod read;
mod signal_rollup;
mod store;
pub use signal_rollup::{DailySignals, SignalCount, SignalKey, signal_owner_key};
pub use store::{UiLogHealth, UiLogs};

pub const MAX_BODY_BYTES: usize = 64 * 1024;
pub const MAX_EVENTS_PER_BATCH: usize = 64;
const MAX_FIELDS: usize = 40;
const MAX_FIELD_STRING_BYTES: usize = 160;
/// The stream in Vela. Its age and size limits are in the configuration of Vela.
pub const SERVICE_NAME: &str = "matrix-web-ui";
const MAX_PAST_SKEW_MS: i64 = 7 * 86_400 * 1000;

#[derive(Debug, Deserialize, Serialize)]
pub struct UiLogBatch {
    /// Old clients omit these fields. A new spool binds its immutable batch
    /// to the principal it captured before a cookie or page lifetime changes.
    #[serde(default)]
    pub batch_id: Option<String>,
    #[serde(default)]
    pub principal: Option<String>,
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub surface: Option<String>,
    #[serde(default)]
    pub build: Option<String>,
    pub events: Vec<UiLogEvent>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct UiLogEvent {
    #[serde(default)]
    pub ts_ms: Option<i64>,
    #[serde(default)]
    pub level: Option<String>,
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_only: Option<bool>,
    #[serde(default)]
    pub trace_id: Option<String>,
    #[serde(default)]
    pub msg: Option<String>,
    #[serde(default)]
    pub fields: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiLogAdmission {
    Accepted(usize),
    /// Not stored. The browser has to keep the batch and send it again.
    Dropped,
    /// This Matrix has no store for UI logs, so a retry has no use.
    Discarded,
}

fn normalize_platform(raw: Option<&str>) -> &'static str {
    match raw {
        Some("ios") => "ios",
        Some("macos") => "macos",
        Some("web") => "web",
        _ => "other",
    }
}

fn normalize_surface(raw: Option<&str>) -> &'static str {
    match raw {
        Some("mobile") => "mobile",
        Some("tablet") => "tablet",
        Some("desktop") => "desktop",
        _ => "other",
    }
}

fn normalize_level(raw: Option<&str>, default: signal_codes::Level) -> &'static str {
    match raw.map(str::to_ascii_lowercase).as_deref() {
        Some("trace") => "trace",
        Some("debug") => "debug",
        Some("info") => "info",
        Some("warn" | "warning") => "warning",
        Some("error") => "error",
        Some("critical" | "fatal") => "critical",
        _ => match default {
            signal_codes::Level::Debug => "debug",
            signal_codes::Level::Info => "info",
            signal_codes::Level::Warning => "warning",
            signal_codes::Level::Error => "error",
        },
    }
}

fn valid_code(code: &str) -> bool {
    UiDomain::from_code(code).is_some()
        && code.len() <= 96
        && code
            .split_once('.')
            .is_some_and(|(_, suffix)| !suffix.is_empty())
        && code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn sensitive_field_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    [
        "token",
        "secret",
        "password",
        "authorization",
        "cookie",
        "clipboard",
        "prompt",
        "raw_text",
        "document_text",
        "selection_text",
        "content_text",
        "inner_html",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn truncate_utf8(input: &str, max_bytes: usize) -> &str {
    if input.len() <= max_bytes {
        return input;
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    &input[..end]
}

pub(crate) fn matches_field(kind: FieldKind, value: &Value) -> bool {
    match kind {
        FieldKind::Scalar => {
            value.is_null() || value.is_boolean() || value.is_number() || value.is_string()
        }
        FieldKind::String => value.is_string(),
        FieldKind::Integer => value.is_i64() || value.is_u64(),
        FieldKind::Number => value.is_number(),
        FieldKind::Boolean => value.is_boolean(),
    }
}

/// What all records of a batch have in common.
struct Origin {
    owner: String,
    platform: &'static str,
    surface: &'static str,
    build: String,
}

/// Names that no field of an event can use.
const ENVELOPE: &[&str] = &[
    "platform",
    "surface",
    "build",
    "owner",
    "trace",
    "context_only",
    "vela.key",
];

fn otlp_severity(level: &str) -> u8 {
    match level {
        "trace" => 1,
        "debug" => 5,
        "warning" => 13,
        "error" => 17,
        "critical" => 21,
        _ => 9,
    }
}

/// An OTLP log record. Of the event it has only what the signal registry
/// declares: no exception text, request body or document content.
fn record(event: &UiLogEvent, origin: &Origin, now_ms: i64, key: String) -> Result<Value> {
    let known = SignalCode::parse(&event.code).filter(|code| code.definition().ui());
    let definition = known.unwrap_or(SignalCode::SignalsUnknownCode).definition();
    let ts_ms = event
        .ts_ms
        .unwrap_or(now_ms)
        .clamp(now_ms - MAX_PAST_SKEW_MS, now_ms + MAX_FUTURE_SKEW_MS)
        .max(0);
    let unknown = definition.code == SignalCode::SignalsUnknownCode;
    let level = if unknown {
        "warning"
    } else {
        normalize_level(event.level.as_deref(), definition.level)
    };
    let mut fields = Map::new();
    fields.insert("vela.key".into(), key.into());
    fields.insert("platform".into(), origin.platform.into());
    fields.insert("surface".into(), origin.surface.into());
    fields.insert("build".into(), origin.build.as_str().into());
    fields.insert("owner".into(), origin.owner.as_str().into());
    if let Some(trace) = event.trace_id.as_deref().filter(|t| valid_token(t, 64)) {
        fields.insert("trace".into(), trace.into());
    }
    if unknown {
        let submitted = if known.is_none() {
            event.code.as_str()
        } else {
            event.fields["submitted_code"]
                .as_str()
                .unwrap_or("invalid_syntax")
        };
        fields.insert(
            "submitted_code".into(),
            signal_codes::bounded_submitted_code(submitted).into(),
        );
    } else if let Some(all) = event.fields.as_object() {
        let declared = all.iter().filter(|(name, value)| {
            !ENVELOPE.contains(&name.as_str())
                && valid_token(name, 64)
                && !sensitive_field_key(name)
                && definition
                    .field(name)
                    .is_some_and(|kind| matches_field(kind, value))
        });
        for (name, value) in declared
            .filter_map(|(name, value)| Some((name, field_value(value)?)))
            .take(MAX_FIELDS)
        {
            fields.insert(name.clone(), value);
        }
    }
    if event.context_only == Some(true) || fields.get("breadcrumb") == Some(&Value::Bool(true)) {
        fields.insert("context_only".into(), true.into());
    }
    let attributes = fields
        .iter()
        .map(|(name, value)| crate::vela::attribute(name, value))
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({
        "timeUnixNano": (i128::from(ts_ms) * 1_000_000).to_string(),
        "severityNumber": otlp_severity(level),
        "eventName": definition.name,
        "attributes": attributes,
    }))
}

/// OTLP has no null, and a number is either an `i64` or a finite `f64`.
fn field_value(value: &Value) -> Option<Value> {
    match value {
        Value::Bool(_) => Some(value.clone()),
        Value::Number(number) if number.is_i64() => Some(value.clone()),
        Value::Number(number) => number.as_f64().map(Value::from).filter(Value::is_number),
        Value::String(text) => {
            Some(truncate_utf8(&redact_message(text), MAX_FIELD_STRING_BYTES).into())
        }
        _ => None,
    }
}

const RESPONSE_BYTES: usize = 12 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UiAnomalyLevel {
    Warning,
    Error,
    Critical,
}

pub const UI_QUERY_FIELDS: &str = "expected window or from_ms/to_ms, domain, level, code or code_prefix, surface, build, trace_id, cursor, limit";
const CURSOR_CHARS: usize = 256;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UiAnomaliesQuery {
    pub window: Option<String>,
    pub from_ms: Option<String>,
    pub to_ms: Option<String>,
    pub domain: Option<String>,
    pub code: Option<String>,
    pub code_prefix: Option<String>,
    pub level: Option<String>,
    pub surface: Option<String>,
    pub build: Option<String>,
    pub trace_id: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct UiAnomalyFilter {
    pub domain: StringFilter,
    pub code: Option<String>,
    pub code_prefix: Option<String>,
    pub level: StringFilter,
    pub surface: StringFilter,
    pub build: StringFilter,
    pub trace_id: Option<String>,
    #[serde(skip)]
    pub limit: usize,
    #[serde(skip)]
    after: Option<AnomalyKey>,
}

impl Default for UiAnomalyFilter {
    fn default() -> Self {
        Self {
            domain: None,
            code: None,
            code_prefix: None,
            level: None,
            surface: None,
            build: None,
            trace_id: None,
            limit: 30,
            after: None,
        }
    }
}

/// The place of a record in the order of the answer: `ts_ms`, then `vela.key`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct AnomalyKey {
    ts_ms: i64,
    key: String,
}

fn valid_key(key: &str) -> bool {
    key.len() == 32 && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AnomalyCursor {
    v: u8,
    ts_ms: i64,
    key: String,
    from_ms: i64,
    to_ms: i64,
    filter_hash: u64,
}

pub struct ResolvedUiAnomaliesQuery {
    range: ResolvedTimeRange,
    filter: UiAnomalyFilter,
    filter_hash: u64,
}

impl ResolvedUiAnomaliesQuery {
    pub fn range(&self) -> &ResolvedTimeRange {
        &self.range
    }
    pub fn filter(&self) -> &UiAnomalyFilter {
        &self.filter
    }

    fn next_cursor(&self, key: &AnomalyKey) -> String {
        query::encode_cursor(&AnomalyCursor {
            v: 2,
            ts_ms: key.ts_ms,
            key: key.key.clone(),
            from_ms: self.range.from_ms,
            to_ms: self.range.to_ms,
            filter_hash: self.filter_hash,
        })
    }
}

impl UiAnomaliesQuery {
    pub fn resolve(
        &self,
        now: i64,
        owner: Option<&str>,
    ) -> Result<ResolvedUiAnomaliesQuery, &'static str> {
        let mut filter = UiAnomalyFilter {
            domain: query::enum_filter(
                self.domain.as_deref(),
                UI_DOMAINS,
                "domain must be a CSV of registered UI signal domains",
            )?,
            level: query::enum_filter(
                self.level.as_deref(),
                &["warning", "error", "critical"],
                "level must be a CSV of warning,error,critical",
            )?,
            surface: query::enum_filter(
                self.surface.as_deref(),
                &["desktop", "mobile", "tablet", "other"],
                "surface must be a CSV of desktop,mobile,tablet,other",
            )?,
            build: query::token_filter(
                self.build.as_deref(),
                |item| valid_token(item, 64),
                "build must be a CSV of up to 16 build tokens (1..64 characters)",
            )?,
            code: self.code.clone(),
            code_prefix: self.code_prefix.clone(),
            trace_id: self.trace_id.clone(),
            limit: self
                .limit
                .as_deref()
                .map(|v| v.parse::<usize>().map_err(|_| "limit must be 1..=50"))
                .transpose()?
                .unwrap_or(30),
            after: None,
        };
        filter.validate()?;
        let filter_hash = query::filter_hash(&("ui-anomalies/v1", owner, &filter));
        let time = TimeRangeQuery {
            window: self.window.as_deref(),
            from_ms: self.from_ms.as_deref(),
            to_ms: self.to_ms.as_deref(),
        };
        let range = if let Some(raw) = &self.cursor {
            let cursor: AnomalyCursor = query::decode_cursor(raw, CURSOR_CHARS)?;
            if cursor.v != 2
                || cursor.filter_hash != filter_hash
                || !valid_key(&cursor.key)
                || !(cursor.from_ms..=cursor.to_ms).contains(&cursor.ts_ms)
            {
                return Err(CURSOR_ERROR);
            }
            filter.after = Some(AnomalyKey {
                ts_ms: cursor.ts_ms,
                key: cursor.key,
            });
            time.resolve_pinned(
                now,
                cursor.from_ms,
                cursor.to_ms,
                DIAGNOSTICS_TIME_RANGE_LIMITS,
            )?
        } else {
            time.resolve(now, DIAGNOSTICS_TIME_RANGE_LIMITS)?
        };
        Ok(ResolvedUiAnomaliesQuery {
            range,
            filter,
            filter_hash,
        })
    }
}

impl UiAnomalyFilter {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !(1..=50).contains(&self.limit) {
            return Err("limit must be 1..=50");
        }
        if self.code.is_some() && self.code_prefix.is_some() {
            return Err("pass either code or code_prefix, not both");
        }
        if !self.code.as_deref().is_none_or(valid_code) {
            return Err("invalid UI anomaly code");
        }
        if !self
            .code_prefix
            .as_deref()
            .is_none_or(|v| query::valid_lower_token(v, 64))
        {
            return Err(
                "code_prefix must be a token of 1..64 lowercase letters, digits, dots, underscores or hyphens",
            );
        }
        if !self.trace_id.as_deref().is_none_or(|v| valid_token(v, 64)) {
            return Err("invalid UI anomaly trace_id");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct UiAnomaly {
    #[serde(skip)]
    key: AnomalyKey,
    pub ts_ms: i64,
    pub level: UiAnomalyLevel,
    pub domain: UiDomain,
    pub code: String,
    pub surface: &'static str,
    pub build: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<String>,
    pub summary: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct UiAnomalyRollup {
    pub domain: UiDomain,
    pub code: String,
    pub level: UiAnomalyLevel,
    pub count: usize,
    pub latest_ms: i64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct UiAnomalyReport {
    pub items: Vec<UiAnomaly>,
    pub oldest_record_ms: Option<i64>,
    pub retention_limited: bool,
    pub truncated: bool,
    pub issues: BTreeSet<&'static str>,
    pub omitted_items: usize,
    #[serde(skip)]
    pub rollups: Vec<UiAnomalyRollup>,
    #[serde(skip)]
    pub omitted_rollups: usize,
}

impl UiAnomalyReport {
    fn issue(&mut self, issue: &'static str) {
        self.truncated = true;
        self.issues.insert(issue);
    }

    /// Fit the actual response (including its resolution and continuation).
    /// An incomplete scan has no safe global keyset frontier: tell the caller
    /// to narrow the range rather than silently skipping unscanned records.
    pub fn fit_response(mut self, query: &ResolvedUiAnomaliesQuery) -> Value {
        let scan_complete = !self.truncated;
        loop {
            let next = (scan_complete && self.omitted_items > 0)
                .then(|| self.items.last().map(|row| query.next_cursor(&row.key)))
                .flatten();
            let next_hint = if !scan_complete {
                Some("UI anomaly scan incomplete; narrow from_ms/to_ms; do not scan raw storage")
            } else if next.is_some() {
                Some("repeat filters with next_cursor to continue")
            } else {
                None
            };
            let mut value = serde_json::to_value(&self).expect("closed UI projection");
            value["schema"] = "cowboy.observability.ui-anomalies/v1".into();
            value["window"] = serde_json::json!(query.range.window);
            value["from_ms"] = query.range.from_ms.into();
            value["to_ms"] = query.range.to_ms.into();
            value["resolved_query"] = serde_json::json!({"window":query.range,"filters":query.filter,"limit":query.filter.limit});
            value["next_cursor"] = serde_json::json!(next);
            if let Some(hint) = next_hint {
                value["next_hint"] = hint.into();
            }
            if serde_json::to_vec(&value).is_ok_and(|b| b.len() <= RESPONSE_BYTES)
                || self.items.is_empty()
            {
                return value;
            }
            self.items.pop();
            self.omitted_items += 1;
            self.issue("response_budget_exhausted");
        }
    }
}

#[cfg(test)]
mod tests;

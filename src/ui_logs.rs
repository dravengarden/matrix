//! Low-priority, best-effort client UI diagnostic log ingestion stored in
//! Clio `LogFs` (`record-v1`) format.
//!
//! Kept strictly separate from the core OTLP/SQLite observability pipeline so
//! high-detail frontend interaction traces (Transcript scroll, RichText
//! composer) never contend with critical error logs, SQLite locks, or core
//! retention budgets. Occasional drops under backpressure are intentional.

use crate::analytical_query::{
    self as query, CURSOR_ERROR, DIAGNOSTICS_TIME_RANGE_LIMITS, MAX_FUTURE_SKEW_MS,
    ResolvedTimeRange, StringFilter, TimeRangeQuery, valid_token,
};
use crate::observability::redact_message;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};
pub use signal_codes::UiDomain;
use signal_codes::{FieldKind, SignalCode, UI_DOMAINS};
use std::collections::{BTreeMap, BTreeSet};
mod anomaly;
mod dedup;
mod rotation;
pub use rotation::maintain_store;
use rotation::{numbered_active, retained_segment_names};
mod signal_rollup;
mod writer;
use anomaly::project_anomaly;
pub use signal_rollup::{
    DailySignals, SignalCount, SignalKey, read_daily_signals, signal_owner_key,
};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead as _, BufReader, Read, Write as _};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};
pub use writer::{UiLogHealth, UiLogWriter};

pub const MAX_BODY_BYTES: usize = 64 * 1024;
pub const MAX_EVENTS_PER_BATCH: usize = 64;
const MAX_PENDING_BATCHES: usize = 128;
const MAX_PENDING_BYTES: usize = 4 * 1024 * 1024;
const MAX_FIELDS: usize = 40;
const MAX_FIELD_STRING_BYTES: usize = 160;
const SERVICE_NAME: &str = "cowboy-web-ui";
const MAINTENANCE_INTERVAL: Duration = Duration::from_secs(600);
const MAX_PAST_SKEW_MS: i64 = 7 * 86_400 * 1000;

/// Retention and rotation policy matching Clio `LogFs` `policy.json`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct UiLogPolicy {
    pub retain_seconds: u64,
    pub rotate_seconds: u64,
    pub segment_bytes: u64,
    pub max_bytes: u64,
    pub zstd_level: i32,
}

impl Default for UiLogPolicy {
    fn default() -> Self {
        Self {
            // 14 days covers two weekly usage cycles and multiple frontend builds.
            retain_seconds: 14 * 86_400,
            rotate_seconds: 86_400,
            segment_bytes: 8 * 1024 * 1024,
            // 64 MiB compressed zstd holds ~500-800 MiB of raw structured JSON.
            max_bytes: 64 * 1024 * 1024,
            zstd_level: 3,
        }
    }
}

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
    Duplicate,
    Dropped,
}

fn ensure_dir(dir: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(dir)?;
    #[cfg(unix)]
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(dir)?
        .set_permissions(fs::Permissions::from_mode(0o700))?;
    Ok(())
}

fn write_policy_if_missing(dir: &Path, policy: &UiLogPolicy) -> Result<()> {
    let path = dir.join("policy.json");
    if path.exists() {
        return Ok(());
    }
    let tmp = dir.join(format!(".policy-{}.tmp", uuid::Uuid::new_v4().simple()));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    opts.mode(0o600);
    let mut file = opts.open(&tmp)?;
    file.write_all(&serde_json::to_vec_pretty(policy)?)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp, &path)?;
    Ok(())
}

fn owner_short_hash(principal: &str) -> String {
    let digest = format!("{:x}", Sha256::digest(principal.as_bytes()));
    digest[..16].to_owned()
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

fn format_record_v1(
    event: &UiLogEvent,
    now_ms: i64,
    owner_hash: &str,
    platform: &str,
    surface: &str,
    build: &str,
    seq: u64,
) -> Option<String> {
    let known = SignalCode::parse(&event.code).filter(|code| code.definition().ui());
    let definition = known.unwrap_or(SignalCode::SignalsUnknownCode).definition();
    let ts_ms = event
        .ts_ms
        .unwrap_or(now_ms)
        .clamp(now_ms - MAX_PAST_SKEW_MS, now_ms + MAX_FUTURE_SKEW_MS);
    let ts_ms_u64 = u64::try_from(ts_ms.max(0)).unwrap_or(0);
    let unknown = definition.code == SignalCode::SignalsUnknownCode;
    let level = if unknown {
        "warning"
    } else {
        normalize_level(event.level.as_deref(), definition.level)
    };
    let trace_id = event
        .trace_id
        .as_deref()
        .filter(|t| valid_token(t, 64))
        .map(str::to_owned);
    // Registry descriptions are content-free; never persist browser-supplied
    // exception text, request bodies or document contents as a log body.
    let msg = definition.description.to_owned();
    let mut fields = Map::new();
    fields.insert("platform".into(), Value::String(platform.into()));
    fields.insert("surface".into(), Value::String(surface.into()));
    fields.insert("build".into(), Value::String(build.into()));
    fields.insert("owner".into(), Value::String(owner_hash.into()));
    fields.insert("observed_ms".into(), now_ms.into());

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
            Value::String(signal_codes::bounded_submitted_code(submitted)),
        );
    } else if let Some(obj) = event.fields.as_object() {
        let mut added = 0usize;
        for (key, value) in obj {
            if added >= MAX_FIELDS {
                break;
            }
            if matches!(
                key.as_str(),
                "platform" | "surface" | "build" | "owner" | "observed_ms"
            ) {
                continue;
            }
            let Some(kind) = definition.field(key) else {
                continue;
            };
            if !valid_token(key, 64) || sensitive_field_key(key) || !matches_field(kind, value) {
                continue;
            }
            let sanitized = match value {
                Value::Null => Value::Null,
                Value::Bool(b) => Value::Bool(*b),
                Value::Number(n) if n.as_f64().is_some_and(f64::is_finite) => {
                    Value::Number(n.clone())
                }
                Value::String(s) => Value::String(
                    truncate_utf8(&redact_message(s), MAX_FIELD_STRING_BYTES).to_owned(),
                ),
                _ => continue,
            };
            fields.insert(key.clone(), sanitized);
            added += 1;
        }
    }

    let mut record = Map::new();
    record.insert("ts_ms".into(), Value::Number(ts_ms_u64.into()));
    record.insert("id".into(), Value::String(format!("ui-{ts_ms_u64}-{seq}")));
    record.insert("level".into(), Value::String(level.into()));
    record.insert("service".into(), Value::String(SERVICE_NAME.into()));
    record.insert("code".into(), Value::String(definition.name.into()));
    if event.context_only == Some(true) || fields.get("breadcrumb") == Some(&Value::Bool(true)) {
        // Envelope metadata, not a browser-provided arbitrary field. Keep
        // the record-v1 outer shape unchanged for older Clio readers.
        fields.insert("context_only".into(), Value::Bool(true));
    }
    if let Some(tid) = trace_id {
        record.insert("trace_id".into(), Value::String(tid));
    }
    record.insert("msg".into(), Value::String(msg));
    record.insert("fields".into(), Value::Object(fields));

    serde_json::to_string(&Value::Object(record)).ok()
}

// Read-side limits apply to the whole request (including compressed segments),
// not to each file independently. No raw fields or private owner labels leave
// this projection.
const READ_BYTES: u64 = 32 * 1024 * 1024;
const READ_LINES: usize = 50_000;
const READ_TIME: Duration = Duration::from_millis(1500);
const READ_RECORD_BYTES: u64 = 32 * 1024;
const READ_INVENTORY: usize = 1024;
const RESPONSE_BYTES: usize = 12 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UiAnomalyLevel {
    Warning,
    Error,
    Critical,
}

impl UiAnomalyLevel {
    fn as_str(self) -> &'static str {
        match self {
            Self::Warning => "warning",
            Self::Error => "error",
            Self::Critical => "critical",
        }
    }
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

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct AnomalyKey {
    ts_ms: i64,
    id: String,
    line_hash: u64,
}

impl AnomalyKey {
    fn valid(&self) -> bool {
        // Older records without a valid server-assigned ID still have a
        // content key. Never echo arbitrary record IDs in a cursor.
        self.id.is_empty() || valid_record_id(&self.id, self.ts_ms)
    }
}

fn valid_record_id(id: &str, at: i64) -> bool {
    id.strip_prefix("ui-")
        .and_then(|rest| rest.split_once('-'))
        .is_some_and(|(ts, seq)| {
            ts.parse::<i64>() == Ok(at)
                && seq.parse::<u64>().is_ok()
                && ts.bytes().all(|b| b.is_ascii_digit())
                && seq.bytes().all(|b| b.is_ascii_digit())
                && id.len() <= 44
        })
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AnomalyCursor {
    v: u8,
    ts_ms: i64,
    id: String,
    line_hash: u64,
    from_ms: i64,
    to_ms: i64,
    filter_hash: u64,
}

impl AnomalyCursor {
    fn key(&self) -> AnomalyKey {
        AnomalyKey {
            ts_ms: self.ts_ms,
            id: self.id.clone(),
            line_hash: self.line_hash,
        }
    }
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
            v: 1,
            ts_ms: key.ts_ms,
            id: key.id.clone(),
            line_hash: key.line_hash,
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
            let key = cursor.key();
            if cursor.v != 1
                || cursor.filter_hash != filter_hash
                || !key.valid()
                || !(cursor.from_ms..=cursor.to_ms).contains(&key.ts_ms)
            {
                return Err(CURSOR_ERROR);
            }
            filter.after = Some(key);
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

    fn matches(&self, row: &UiAnomaly) -> bool {
        query::matches(&self.domain, row.domain.as_str())
            && query::matches(&self.level, row.level.as_str())
            && query::matches(&self.surface, row.surface)
            && query::matches(&self.build, &row.build)
            && self.code.as_ref().is_none_or(|code| code == &row.code)
            && self
                .code_prefix
                .as_ref()
                .is_none_or(|prefix| row.code.starts_with(prefix))
            && self
                .trace_id
                .as_ref()
                .is_none_or(|trace| Some(trace) == row.trace_id.as_ref())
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
    pub degraded_layout: bool,
    pub retention_limited: bool,
    pub truncated: bool,
    pub issues: BTreeSet<&'static str>,
    pub omitted_items: usize,
    #[serde(skip)]
    pub rollups: Vec<UiAnomalyRollup>,
    #[serde(skip)]
    pub omitted_rollups: usize,
    #[serde(skip)]
    pub bytes_used: u64,
    #[serde(skip)]
    pub segment_count: usize,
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

struct UiScan<'a> {
    from: i64,
    to: i64,
    owner: Option<String>,
    filter: &'a UiAnomalyFilter,
    until: Instant,
    limits: UiReadLimits<'a>,
    bytes: u64,
    lines: usize,
    codes: BTreeMap<String, UiAnomalyRollup>,
    seen: BTreeSet<AnomalyKey>,
    report: UiAnomalyReport,
    digest: Option<signal_rollup::Accumulator>,
}

#[derive(Clone, Copy)]
struct UiReadLimits<'a> {
    bytes: u64,
    lines: usize,
    segments: usize,
    cancelled: Option<&'a std::sync::atomic::AtomicBool>,
}

impl Default for UiReadLimits<'_> {
    fn default() -> Self {
        Self {
            bytes: READ_BYTES,
            lines: READ_LINES,
            segments: READ_INVENTORY,
            cancelled: None,
        }
    }
}

impl UiScan<'_> {
    fn limit(&self) -> Option<&'static str> {
        if self
            .limits
            .cancelled
            .is_some_and(|cancelled| cancelled.load(std::sync::atomic::Ordering::Relaxed))
        {
            Some("scan_cancelled")
        } else if Instant::now() >= self.until {
            Some("scan_deadline_exhausted")
        } else if self.bytes >= self.limits.bytes {
            Some("scan_byte_budget_exhausted")
        } else if self.lines >= self.limits.lines {
            Some("scan_line_budget_exhausted")
        } else {
            None
        }
    }

    fn record(&mut self, line: &[u8]) {
        let Ok(row) = serde_json::from_slice::<Value>(line) else {
            self.report.issue("invalid_ui_log_record");
            return;
        };
        let fields = &row["fields"];
        if row["service"] != SERVICE_NAME
            || self
                .owner
                .as_deref()
                .is_some_and(|owner| fields["owner"].as_str() != Some(owner))
        {
            return;
        }
        if let Some(digest) = &mut self.digest {
            digest.accept(&row, line, self.from, self.to, &mut self.report);
            return;
        }
        let Some(at) = row["ts_ms"]
            .as_i64()
            .filter(|at| *at >= 0 && *at <= self.to)
        else {
            return;
        };
        let oldest = &mut self.report.oldest_record_ms;
        *oldest = Some(oldest.map_or(at, |old| old.min(at)));
        if at < self.from {
            return;
        }
        let Some(anomaly) = project_anomaly(&row, at, query::content_hash(line)) else {
            return;
        };
        if !self.filter.matches(&anomaly)
            || self
                .filter
                .after
                .as_ref()
                .is_some_and(|after| &anomaly.key >= after)
            || !self.seen.insert(anomaly.key.clone())
        {
            return;
        }
        let rollup = self
            .codes
            .entry(anomaly.code.clone())
            .or_insert_with(|| UiAnomalyRollup {
                domain: anomaly.domain,
                code: anomaly.code.clone(),
                level: anomaly.level,
                count: 0,
                latest_ms: at,
            });
        rollup.count += 1;
        rollup.latest_ms = rollup.latest_ms.max(at);
        rollup.level = rollup.level.max(anomaly.level);
        self.report.items.push(anomaly);
        self.report.items.sort_by(|a, b| b.key.cmp(&a.key));
        if self.report.items.len() > self.filter.limit {
            self.report.items.pop();
            self.report.omitted_items += 1;
        }
    }

    fn read(&mut self, input: impl Read) -> io::Result<()> {
        let mut reader = BufReader::new(input.take(self.limits.bytes - self.bytes));
        let mut line = Vec::new();
        loop {
            if let Some(issue) = self.limit() {
                self.report.issue(issue);
                break;
            }
            line.clear();
            let result = reader
                .by_ref()
                .take(READ_RECORD_BYTES + 1)
                .read_until(b'\n', &mut line);
            // Account for decompressed read-ahead as well, even on a failed
            // line or when a file is abandoned before EOF.
            self.bytes = self.limits.bytes - reader.get_ref().limit();
            let size = result?;
            if size == 0 {
                break;
            }
            self.lines += 1;
            if size as u64 > READ_RECORD_BYTES || !line.ends_with(b"\n") {
                self.report.issue(if self.bytes >= self.limits.bytes {
                    "scan_byte_budget_exhausted"
                } else {
                    "partial_or_oversized_ui_log_record"
                });
                break;
            }
            self.record(&line);
        }
        Ok(())
    }

    fn scan_file(&mut self, path: &Path) {
        let result = if path.extension().is_some_and(|ext| ext == "zst") {
            self.scan_zstd(path)
        } else {
            open_read_file(path).and_then(|file| self.read(file))
        };
        if let Err(error) = result {
            self.report
                .issue(if error.kind() == io::ErrorKind::TimedOut {
                    "scan_deadline_exhausted"
                } else {
                    "ui_log_segment_unavailable"
                });
        }
    }

    fn scan_zstd(&mut self, path: &Path) -> io::Result<()> {
        // Validate even the compressed path before allowing the decompressor
        // to read it. Rotation may remove it; a raced file is incomplete evidence.
        drop(open_read_file(path)?);
        let child = Command::new("zstd")
            .args(["-dc", "--"])
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let mut child = match child {
            Ok(child) => ChildGuard(child),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.report.issue("zstd_unavailable");
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        let stdout = child
            .0
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing zstd pipe"))?;
        let mut pipe = DeadlinePipe {
            stdout,
            until: self.until,
        };
        pipe.nonblocking()?;
        self.read(pipe)?;
        if self.limit().is_none() && !child.finish(self.until)?.success() {
            self.report.issue("zstd_decode_failed");
        }
        // ChildGuard kills and waits on a limit, timeout or any other early exit.
        Ok(())
    }

    fn finish(mut self) -> UiAnomalyReport {
        self.report.retention_limited = self.report.degraded_layout
            || self
                .report
                .oldest_record_ms
                .is_some_and(|at| at > self.from);
        let mut rollups: Vec<_> = self.codes.into_values().collect();
        rollups.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.code.cmp(&b.code)));
        self.report.omitted_rollups = rollups.len().saturating_sub(20);
        rollups.truncate(20);
        self.report.rollups = rollups;
        self.report
    }
}

fn open_read_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("not a regular UI log file"));
    }
    Ok(file)
}

struct ChildGuard(Child);
impl ChildGuard {
    fn finish(&mut self, until: Instant) -> io::Result<std::process::ExitStatus> {
        loop {
            if let Some(status) = self.0.try_wait()? {
                return Ok(status);
            }
            if Instant::now() >= until {
                return Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(
                Duration::from_millis(2).min(until.saturating_duration_since(Instant::now())),
            );
        }
    }
}
impl Drop for ChildGuard {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

/// A blocking read from a child's stdout could otherwise wait forever on a
/// stalled decompressor. Poll nonblocking and share the whole scan deadline.
struct DeadlinePipe {
    stdout: ChildStdout,
    until: Instant,
}
impl DeadlinePipe {
    fn nonblocking(&mut self) -> io::Result<()> {
        use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
        fcntl_setfl(&self.stdout, fcntl_getfl(&self.stdout)? | OFlags::NONBLOCK)?;
        Ok(())
    }
}
impl Read for DeadlinePipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if Instant::now() >= self.until {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match self.stdout.read(buf) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(
                        Duration::from_millis(2)
                            .min(self.until.saturating_duration_since(Instant::now())),
                    );
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                result => return result,
            }
        }
    }
}

/// Clio's timestamped segment names carry min/max record timestamps.
/// Unknown layouts retain a conservative mtime upper bound, never an
/// invented lower bound. Sort by upper bound before stopping at older files.
fn named_segment_event_bounds(name: &str) -> Option<(i64, i64)> {
    name.strip_prefix("seg-")
        .and_then(|rest| {
            rest.strip_suffix(".jsonl.zst")
                .or_else(|| rest.strip_suffix(".jsonl"))
        })
        .and_then(|stem| {
            let mut parts = stem.split('-');
            let start = parts.next()?.parse::<i64>().ok()?;
            let end = parts.next()?.parse::<i64>().ok()?;
            let seq = parts.next()?;
            (start >= 0
                && end >= start
                && !seq.is_empty()
                && seq.bytes().all(|b| b.is_ascii_digit())
                && parts.next().is_none())
            .then_some((start, end))
        })
}

fn segment_bounds(name: &str, meta: &fs::Metadata) -> (i64, i64) {
    if let Some((start, end)) = named_segment_event_bounds(name) {
        return (start.saturating_sub(MAX_PAST_SKEW_MS), end);
    }
    let newest = meta
        .modified()
        .ok()
        .map(|mtime| {
            chrono::DateTime::<chrono::Utc>::from(mtime)
                .timestamp_millis()
                .saturating_add(MAX_FUTURE_SKEW_MS)
        })
        .unwrap_or(i64::MAX);
    (0, newest)
}

fn ui_inventory(dir: &Path, scan: &mut UiScan<'_>) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for (index, entry) in fs::read_dir(dir)?.enumerate() {
        if index >= READ_INVENTORY || Instant::now() >= scan.until {
            scan.report.issue("ui_log_inventory_truncated");
            break;
        }
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !matches!(name, "active.jsonl" | "active.prev.jsonl")
            && numbered_active(name).is_none()
            && !(name.starts_with("seg-")
                && (name.ends_with(".jsonl") || name.ends_with(".jsonl.zst")))
        {
            continue;
        }
        if !entry.file_type()?.is_file() {
            scan.report.issue("ui_log_segment_unavailable");
            continue;
        }
        let meta = entry.metadata()?;
        scan.report.bytes_used += meta.len();
        scan.report.segment_count += 1;
        scan.report.degraded_layout |= name == "active.prev.jsonl";
        let (oldest, newest) = segment_bounds(name, &meta);
        // Segment names describe client event times. Daily signals use the
        // server's arrival clock, so those bounds cannot exclude a segment
        // containing a delayed upload. The existing scan budgets still
        // bound the read; exhaustion is explicitly incomplete evidence.
        if scan.digest.is_some() {
            let arrival_order = meta.modified().ok().map_or(newest, |mtime| {
                chrono::DateTime::<chrono::Utc>::from(mtime).timestamp_millis()
            });
            files.push((arrival_order, name.to_owned(), entry.path()));
        } else if oldest <= scan.to {
            files.push((newest, name.to_owned(), entry.path()));
        }
    }
    files.sort_by(|a, b| b.cmp(a));
    let mut paths = files
        .into_iter()
        .take_while(|(newest, _, _)| scan.digest.is_some() || *newest >= scan.from)
        .map(|(_, _, path)| path)
        .collect::<Vec<_>>();
    if paths.len() > scan.limits.segments {
        paths.truncate(scan.limits.segments);
        scan.report.issue("ui_log_segment_budget_exhausted");
    }
    Ok(paths)
}

/// Owner is supplied by authenticated route policy, never from the query.
/// None denotes an AdminOperator (or the local single-user deployment).
pub fn read_anomalies(
    dir: &Path,
    from: i64,
    to: i64,
    owner: Option<&str>,
    filter: &UiAnomalyFilter,
) -> Result<UiAnomalyReport> {
    read_anomalies_with_limits(
        dir,
        from,
        to,
        owner,
        filter,
        Instant::now() + READ_TIME,
        UiReadLimits::default(),
    )
}

pub(crate) fn read_perf_anomalies(
    dir: &Path,
    from: i64,
    to: i64,
    owner: Option<&str>,
    filter: &UiAnomalyFilter,
    until: Instant,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Result<UiAnomalyReport> {
    read_anomalies_with_limits(
        dir,
        from,
        to.saturating_sub(1),
        owner,
        filter,
        until,
        UiReadLimits {
            bytes: 16 * 1024 * 1024,
            lines: 8_192,
            segments: 64,
            cancelled: Some(cancelled),
        },
    )
}

fn read_anomalies_with_limits(
    dir: &Path,
    from: i64,
    to: i64,
    owner: Option<&str>,
    filter: &UiAnomalyFilter,
    until: Instant,
    limits: UiReadLimits<'_>,
) -> Result<UiAnomalyReport> {
    filter.validate().map_err(anyhow::Error::msg)?;
    crate::logs::storage::private(dir, true)?;
    let mut scan = UiScan {
        from,
        to,
        owner: owner.map(owner_short_hash),
        filter,
        until,
        limits,
        bytes: 0,
        lines: 0,
        codes: BTreeMap::new(),
        seen: BTreeSet::new(),
        report: UiAnomalyReport::default(),
        digest: None,
    };
    let files = ui_inventory(dir, &mut scan)?;
    for path in files {
        if let Some(issue) = scan.limit() {
            scan.report.issue(issue);
            break;
        }
        scan.scan_file(&path);
    }
    Ok(scan.finish())
}

#[cfg(test)]
mod tests {
    include!("ui_logs/tests.rs");

    #[tokio::test]
    async fn ui_writer_does_not_acknowledge_failed_append() {
        let dir = tempfile::tempdir().unwrap();
        let writer = UiLogWriter::start(dir.path().into(), UiLogPolicy::default()).unwrap();
        fs::create_dir(dir.path().join("active.jsonl")).unwrap();
        let batch = serde_json::from_value(json!({
            "batch_id":"failed-append","events":[{"code":"network.http_failed"}]
        }))
        .unwrap();
        assert_eq!(
            writer.submit("owner-a", batch).await.unwrap(),
            UiLogAdmission::Dropped
        );
        writer.drain().await;
        assert_eq!(writer.health().write_failures(), 1);
    }

    #[test]
    fn ui_ingestion_uses_registry_defaults_and_normalizes_explicit_unknowns() {
        let format = |event: Value| {
            let event = serde_json::from_value(event).unwrap();
            serde_json::from_str::<Value>(
                &format_record_v1(
                    &event,
                    1000,
                    "0000000000000000",
                    "web",
                    "desktop",
                    "fixture",
                    1,
                )
                .unwrap(),
            )
            .unwrap()
        };
        assert_eq!(
            format(json!({"code":"network.http_failed"}))["level"],
            "warning"
        );
        assert_eq!(
            format(json!({"code":"network.http_failed","level":"info"}))["level"],
            "info"
        );
        let unknown = format(json!({
            "code":"signals.unknown_code","level":"info",
            "fields":{"submitted_code":"not a code"}
        }));
        assert_eq!(unknown["level"], "warning");
        assert_eq!(unknown["fields"]["submitted_code"], "invalid_syntax");
        let context = format(json!({"code":"network.http_failed","context_only":true}));
        assert_eq!(context["fields"]["context_only"], true);
        assert!(context.get("context_only").is_none());
    }
}

//! Bounded daily, owner-keyed signal counts.
use super::read::{self, PRIMARY, SEVERITY};
use super::*;
use crate::vela::sql::{InvalidValue, quote};
use std::collections::BTreeMap;

const MAX_KEYS: usize = 2048;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SignalKey {
    /// Server-produced hash, never a browser-supplied principal.
    pub owner: String,
    pub code: String,
    pub submitted_code: Option<String>,
    pub build: String,
    pub path: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SignalCount {
    pub count: u64,
    pub failures: u64,
    #[serde(default)]
    pub lost: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DailySignals {
    pub counts: Vec<(SignalKey, SignalCount)>,
    pub complete: bool,
    pub issues: Vec<String>,
}

/// Fields that say on which path a signal was. Each has a closed vocabulary.
const PATHS: &[&str] = &["route_class", "action", "phase", "cause", "channel"];

#[derive(Deserialize)]
struct Group {
    owner: Option<String>,
    code: Option<String>,
    submitted_code: Option<String>,
    build: Option<String>,
    failure: bool,
    count: u64,
    lost: Option<u64>,
    #[serde(flatten)]
    paths: Map<String, Value>,
}

#[derive(Deserialize)]
struct Oldest {
    received_ms: Option<i64>,
}

impl UiLogs {
    /// Counts what arrived from `from` up to `to`, by the clock of this host.
    /// `None` before `to`. Ask only some time after it: a batch is in the store
    /// at the latest when its request ends.
    pub async fn read_settled_day(&self, from: i64, to: i64) -> Result<Option<DailySignals>> {
        const WALL: Duration = Duration::from_secs(10);
        let reader = self
            .reader()
            .ok_or_else(|| anyhow::anyhow!("this Matrix keeps no UI logs"))?;
        if chrono::Utc::now().timestamp_millis() < to {
            return Ok(None);
        }
        let service = quote(SERVICE_NAME)?;
        let groups = reader.query::<Group>(&daily_sql(from, to)?, WALL).await?;
        let oldest = reader
            .query::<Oldest>(
                &format!(
                    "SELECT min(received_ns) / 1000000 AS received_ms \
                     FROM logs WHERE service = {service}"
                ),
                WALL,
            )
            .await?;
        let mut issues = BTreeSet::new();
        if !groups.complete() || !oldest.complete() {
            issues.insert("ui_log_scan_incomplete");
        }
        // Vela removes the oldest records first.
        if !oldest
            .rows
            .iter()
            .any(|row| row.received_ms.is_some_and(|at| at <= from))
        {
            issues.insert("retained_window_unproven");
        }
        let counts = count(groups.rows, &mut issues);
        Ok(Some(DailySignals {
            counts: counts.into_iter().collect(),
            complete: issues.is_empty(),
            issues: issues.into_iter().map(Into::into).collect(),
        }))
    }
}

fn daily_sql(from: i64, to: i64) -> Result<String, InvalidValue> {
    let service = quote(SERVICE_NAME)?;
    let columns: String = ["owner", "submitted_code", "build"]
        .iter()
        .chain(PATHS)
        .map(|name| format!("attributes ->> '{name}' AS {name}, "))
        .collect();
    let paths = PATHS.join(", ");
    let code = read::code()?;
    // The time of an event is at most this far from its arrival, and a
    // condition on it saves reading.
    let first = from - MAX_PAST_SKEW_MS;
    let last = to + MAX_FUTURE_SKEW_MS;
    Ok(format!(
        "WITH records AS (SELECT {columns} level, event_name, {code} AS code, \
            json_get_int(attributes, 'count') AS lost \
            FROM logs WHERE service = {service} AND ts_ms BETWEEN {first} AND {last} \
            AND received_ns >= {from}000000 AND received_ns < {to}000000 AND {PRIMARY}) \
         SELECT owner, code, submitted_code, build, {SEVERITY} IS NOT NULL AS failure, {paths}, \
            count(*) AS count, sum(lost) AS lost FROM records \
         GROUP BY owner, code, submitted_code, build, failure, {paths}"
    ))
}

fn count(
    groups: Vec<Group>,
    issues: &mut BTreeSet<&'static str>,
) -> BTreeMap<SignalKey, SignalCount> {
    let mut counts = BTreeMap::<SignalKey, SignalCount>::new();
    for group in groups {
        let Some(owner) = group
            .owner
            .filter(|owner| owner.len() == 16 && owner.bytes().all(|b| b.is_ascii_hexdigit()))
        else {
            issues.insert("signal_owner_missing");
            continue;
        };
        let raw = group.code.as_deref().unwrap_or("invalid_syntax");
        let registered = SignalCode::parse(raw).filter(|code| code.definition().ui());
        let code = registered.unwrap_or(SignalCode::SignalsUnknownCode);
        let key = SignalKey {
            owner,
            code: code.as_str().into(),
            submitted_code: (code == SignalCode::SignalsUnknownCode).then(|| {
                signal_codes::bounded_submitted_code(group.submitted_code.as_deref().unwrap_or(raw))
            }),
            build: group.build.unwrap_or_else(|| "unknown".into()),
            path: path(code, &group.paths),
        };
        if counts.len() >= MAX_KEYS && !counts.contains_key(&key) {
            issues.insert("signal_group_limit");
            continue;
        }
        let count = counts.entry(key).or_default();
        count.count = count.count.saturating_add(group.count);
        if registered.is_none() || group.failure {
            count.failures = count.failures.saturating_add(group.count);
        }
        if code == SignalCode::SignalsClientDropped {
            count.lost = count.lost.saturating_add(group.lost.unwrap_or(0));
            issues.insert("client_signal_loss");
        }
    }
    counts
}

fn path(code: SignalCode, fields: &Map<String, Value>) -> String {
    let names: &[&str] = match code {
        SignalCode::NetworkHttpFailed | SignalCode::NetworkHttpCompleted => &["route_class"],
        SignalCode::SignalsActionFailed | SignalCode::SignalsActionCompleted => {
            &["action", "phase"]
        }
        SignalCode::NetworkWsLifecycle => &["action"],
        SignalCode::SignalsClientDropped => &["cause", "channel"],
        _ => return String::new(),
    };
    bounded_path(fields, names)
}

fn bounded_path(fields: &Map<String, Value>, keys: &[&str]) -> String {
    keys.iter()
        .map(|key| {
            let allowed: &[&str] = match *key {
                "route_class" => &[
                    "auth",
                    "session",
                    "queue",
                    "document",
                    "review",
                    "setup",
                    "automation",
                    "admin",
                    "provider",
                    "settings",
                    "usage",
                    "extension",
                    "attachment",
                    "version",
                    "asset",
                    "other",
                ],
                "action" => &[
                    "send",
                    "session",
                    "queue",
                    "steer",
                    "clear",
                    "delete",
                    "rename",
                    "setup",
                    "automation",
                    "admin",
                    "document",
                    "review",
                    "attachment",
                    "clipboard",
                    "service_worker",
                    "native_bridge",
                    "socket",
                    "ready",
                    "connect_attempt",
                    "open",
                    "close",
                    "probe_start",
                    "reconnect_triggered",
                    "reconnect_scheduled",
                    "reconnect_coalesced",
                    "device_proof_ready",
                ],
                "phase" => &[
                    "dispatch", "ack", "rollback", "retry", "read", "resize", "upload", "register",
                    "update", "cache", "bridge", "parse",
                ],
                "channel" => &["ui", "otlp"],
                "cause" => &[
                    "invalid_spool",
                    "overflow",
                    "expired",
                    "oversized",
                    "rejected",
                    "rate_limit",
                    "memory_unload",
                    "otlp_retry_exhausted",
                    "otlp_rejected",
                    "otlp_overflow",
                    "otlp_receipt_invalid",
                ],
                _ => &[],
            };
            fields
                .get(*key)
                .and_then(Value::as_str)
                .filter(|value| allowed.contains(value))
                .unwrap_or("unknown")
        })
        .collect::<Vec<_>>()
        .join(":")
}

/// What records have instead of a principal: a hash made by this server.
#[must_use]
pub fn signal_owner_key(principal: &str) -> String {
    let digest = format!("{:x}", Sha256::digest(principal.as_bytes()));
    digest[..16].to_owned()
}

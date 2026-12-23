//! Anomalies in the store of Vela. SQL selects and counts them, so that a
//! limit on rows never makes a count wrong.
use super::*;
use crate::vela::sql::{InvalidValue, quote};
use serde::de::DeserializeOwned;

const ROLLUPS: usize = 20;

/// `failure-signals-check` knows this name as a producer of codes.
fn projected_ui_code(code: SignalCode) -> Result<String, InvalidValue> {
    quote(code.as_str())
}

/// The code of a record. A client that is still in use reports two failures
/// of a viewport restore only as fields of the ordinary event.
pub(super) fn code() -> Result<String, InvalidValue> {
    let timeout = projected_ui_code(SignalCode::TranscriptViewportRestoreTimeout)?;
    let fallback = projected_ui_code(SignalCode::TranscriptViewportRestoreOffsetFallback)?;
    Ok(format!(
        "CASE WHEN event_name <> 'transcript.scroll.viewport_restore' THEN event_name \
         WHEN attributes ->> 'timed_out' = 'true' THEN {timeout} \
         WHEN attributes ->> 'offset_fallback' = 'true' THEN {fallback} \
         ELSE event_name END"
    ))
}

/// The severity of an anomaly from `level`, `event_name` and `code`, or NULL.
pub(super) const SEVERITY: &str = "CASE \
    WHEN level IN ('critical', 'error', 'warning') THEN level \
    WHEN code <> event_name OR code LIKE '%.anomaly.%' \
        OR code LIKE 'transcript.viewport_restore.%' THEN 'warning' END";

/// Records that an anomaly repeats as its context are not counted themselves.
pub(super) const PRIMARY: &str = "coalesce(attributes ->> 'context_only', '') <> 'true' \
    AND coalesce(attributes ->> 'breadcrumb', '') <> 'true'";

/// Who may see which records. The owner comes from the authenticated route
/// and never from a query. `None` is an operator, or a Matrix with one user.
struct Scope {
    owner: Option<String>,
}

impl Scope {
    fn sql(&self) -> Result<String, InvalidValue> {
        let service = quote(SERVICE_NAME)?;
        Ok(match &self.owner {
            Some(owner) => {
                let owner = quote(owner)?;
                format!("service = {service} AND attributes ->> 'owner' = {owner}")
            }
            None => format!("service = {service}"),
        })
    }

    /// The statement selects by owner. This does not trust it.
    fn admits(&self, owner: Option<&str>) -> Result<()> {
        anyhow::ensure!(
            self.owner.is_none() || self.owner.as_deref() == owner,
            "Vela answered with a record of another owner"
        );
        Ok(())
    }
}

#[derive(Deserialize)]
struct PageRow {
    oldest_ms: Option<i64>,
    total: usize,
    #[serde(flatten)]
    record: Record,
}

/// All columns are NULL in the one row of an answer without records.
#[derive(Deserialize)]
struct Record {
    ts_ms: Option<i64>,
    key: Option<String>,
    owner: Option<String>,
    code: Option<String>,
    severity: Option<UiAnomalyLevel>,
    surface: Option<String>,
    build: Option<String>,
    trace: Option<String>,
    submitted_code: Option<String>,
}

#[derive(Deserialize)]
struct CodeRow {
    oldest_ms: Option<i64>,
    code: Option<String>,
    first_owner: Option<String>,
    last_owner: Option<String>,
    severity: Option<UiAnomalyLevel>,
    count: Option<usize>,
    latest_ms: Option<i64>,
}

impl UiLogs {
    /// The newest anomalies from `from` up to and with `to`.
    pub async fn anomalies(
        &self,
        from: i64,
        to: i64,
        owner: Option<&str>,
        filter: &UiAnomalyFilter,
        wall: Duration,
    ) -> Result<UiAnomalyReport> {
        filter.validate().map_err(anyhow::Error::msg)?;
        let scope = Scope {
            owner: owner.map(signal_owner_key),
        };
        let found = found(&scope, from, to, filter)?;
        let sql = format!(
            "{found}, \
             total AS (SELECT count(*) AS total FROM found), \
             page AS (SELECT * FROM found ORDER BY ts_ms DESC, key DESC LIMIT {limit}) \
             SELECT oldest_ms, total, page.* \
             FROM oldest CROSS JOIN total LEFT JOIN page ON true \
             ORDER BY ts_ms DESC, key DESC",
            limit = filter.limit,
        );
        let mut report = UiAnomalyReport::default();
        for row in self.rows::<PageRow>(&sql, wall, &mut report).await {
            report.oldest_record_ms = row.oldest_ms;
            report.omitted_items = row.total;
            if row.record.ts_ms.is_some() {
                scope.admits(row.record.owner.as_deref())?;
                match anomaly(row.record) {
                    Some(anomaly) => report.items.push(anomaly),
                    None => report.issue("invalid_ui_log_record"),
                }
            }
        }
        report.omitted_items = report.omitted_items.saturating_sub(report.items.len());
        report.retention_limited = report.oldest_record_ms.is_some_and(|at| at > from);
        Ok(report)
    }

    /// How many anomalies of each code there were, without any items.
    pub async fn anomaly_rollups(
        &self,
        from: i64,
        to: i64,
        owner: Option<&str>,
        wall: Duration,
    ) -> Result<UiAnomalyReport> {
        let scope = Scope {
            owner: owner.map(signal_owner_key),
        };
        let found = found(&scope, from, to, &UiAnomalyFilter::default())?;
        let sql = format!(
            "{found}, \
             codes AS (SELECT code, min(owner) AS first_owner, max(owner) AS last_owner, \
                CASE max(CASE severity WHEN 'critical' THEN 3 WHEN 'error' THEN 2 ELSE 1 END) \
                    WHEN 3 THEN 'critical' WHEN 2 THEN 'error' ELSE 'warning' END AS severity, \
                count(*) AS count, max(ts_ms) AS latest_ms \
                FROM found GROUP BY code) \
             SELECT oldest_ms, codes.* FROM oldest LEFT JOIN codes ON true \
             ORDER BY count DESC, code",
        );
        let mut report = UiAnomalyReport::default();
        for row in self.rows::<CodeRow>(&sql, wall, &mut report).await {
            report.oldest_record_ms = row.oldest_ms;
            let (Some(code), Some(level), Some(count), Some(latest_ms)) =
                (row.code, row.severity, row.count, row.latest_ms)
            else {
                continue;
            };
            scope.admits(row.first_owner.as_deref())?;
            scope.admits(row.last_owner.as_deref())?;
            let Some(domain) = UiDomain::from_code(&code) else {
                report.issue("invalid_ui_log_record");
                continue;
            };
            report.rollups.push(UiAnomalyRollup {
                domain,
                code,
                level,
                count,
                latest_ms,
            });
        }
        report.omitted_rollups = report.rollups.len().saturating_sub(ROLLUPS);
        report.rollups.truncate(ROLLUPS);
        report.retention_limited = report.oldest_record_ms.is_some_and(|at| at > from);
        Ok(report)
    }

    /// Missing evidence is an issue in the report, not a failure of a page
    /// that also has other things to show.
    async fn rows<T: DeserializeOwned + Send + 'static>(
        &self,
        sql: &str,
        wall: Duration,
        report: &mut UiAnomalyReport,
    ) -> Vec<T> {
        let Some(reader) = self.reader() else {
            report.issue("ui_logs_unavailable");
            return Vec::new();
        };
        match reader.query(sql, wall).await {
            Ok(answer) => {
                if !answer.complete() {
                    report.issue("ui_log_scan_incomplete");
                }
                answer.rows
            }
            Err(error) => {
                tracing::warn!(%error, "cannot read UI logs from Vela");
                report.issue("ui_logs_unavailable");
                Vec::new()
            }
        }
    }
}

/// The CTEs `found`, with all anomalies that match, and `oldest`, with the time
/// of the first record that the owner has at all.
fn found(
    scope: &Scope,
    from: i64,
    to: i64,
    filter: &UiAnomalyFilter,
) -> Result<String, InvalidValue> {
    let scope = scope.sql()?;
    let mut matches = vec!["severity IS NOT NULL".to_owned()];
    let mut one_of = |column: &str, values: &StringFilter| {
        if let Some(values) = values {
            let values: Vec<_> = values
                .iter()
                .map(|value| quote(value))
                .collect::<Result<_, _>>()?;
            matches.push(format!("{column} IN ({})", values.join(", ")));
        }
        Ok::<_, InvalidValue>(())
    };
    one_of("split_part(code, '.', 1)", &filter.domain)?;
    one_of("severity", &filter.level)?;
    one_of("surface", &filter.surface)?;
    one_of("build", &filter.build)?;
    let only = |value: &Option<String>| value.clone().map(|value| BTreeSet::from([value]));
    one_of("code", &only(&filter.code))?;
    one_of("trace", &only(&filter.trace_id))?;
    if let Some(prefix) = &filter.code_prefix {
        matches.push(format!("starts_with(code, {})", quote(prefix)?));
    }
    if let Some(AnomalyKey { ts_ms, key }) = &filter.after {
        let key = quote(key)?;
        matches.push(format!(
            "(ts_ms < {ts_ms} OR (ts_ms = {ts_ms} AND key < {key}))"
        ));
    }
    let matches = matches.join(" AND ");
    let code = code()?;
    // The condition on `level` and `event_name` is only for speed: Vela skips
    // the attributes of all other records, which are most of them.
    Ok(format!(
        "WITH records AS (SELECT ts_ms, vela_key AS key, level, event_name, {code} AS code, \
            attributes ->> 'owner' AS owner, attributes ->> 'surface' AS surface, \
            attributes ->> 'build' AS build, attributes ->> 'trace' AS trace, \
            attributes ->> 'submitted_code' AS submitted_code \
            FROM logs WHERE {scope} AND ts_ms BETWEEN {from} AND {to} \
            AND (level IN ('critical', 'error', 'warning') OR event_name LIKE '%.anomaly.%' \
                OR event_name LIKE 'transcript.%viewport_restore%') \
            AND {PRIMARY}), \
         severities AS (SELECT *, {SEVERITY} AS severity FROM records), \
         found AS (SELECT * FROM severities WHERE {matches}), \
         oldest AS (SELECT min(ts_ms) AS oldest_ms FROM logs WHERE {scope} AND ts_ms <= {to})"
    ))
}

fn anomaly(record: Record) -> Option<UiAnomaly> {
    let code = record.code?;
    let ts_ms = record.ts_ms?;
    let summary = match SignalCode::parse(&code) {
        Some(SignalCode::SignalsUnknownCode) => signal_codes::bounded_submitted_code(
            record.submitted_code.as_deref().unwrap_or("unknown"),
        ),
        Some(known) => known.definition().description.into(),
        None => code.clone(),
    };
    Some(UiAnomaly {
        key: AnomalyKey {
            ts_ms,
            key: record.key.filter(|key| valid_key(key))?,
        },
        ts_ms,
        level: record.severity?,
        domain: UiDomain::from_code(&code)?,
        code,
        surface: normalize_surface(record.surface.as_deref()),
        build: record.build?,
        trace_id: record.trace,
        summary,
    })
}

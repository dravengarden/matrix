//! evals.*: the one measure that the sessions themselves give, as the page
//! shows it. This Matrix has no ledger of evaluation facts.
use super::{
    Door, Operation,
    diagnostics::attention,
    errors::{Error, argument, only_keys},
    page::{self, Read, filter, limit, query, span},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const ID: &str = "session.start_attention";
const DAY: u64 = 1440;
const HOUR_MS: u64 = 3_600_000;
const DIMENSIONS: &[&str] = &["provider", "machine_id"];
const NOT_SAMPLED: &str = "Current session census, no sampling interval";

macro_rules! evals {
    ($name:literal, $input:literal, $answer:expr) => {
        (
            page::read(concat!("evals.", $name), $input),
            |door: Door, input: Value| {
                Box::pin(async move {
                    let mut value: Value = $answer(&door, &input).await?;
                    value["schema"] = json!(concat!("matrix.evals.", $name, "/v1"));
                    Ok(value)
                })
            },
        )
    };
}

pub(super) const READS: &[(Operation, Read)] = &[
    evals!(
        "registry",
        "{query?:{cursor?:string,limit?:integer,detail?:'compact'|'full'}}; the one metric here, session.start_attention, and the values of its dimensions",
        registry
    ),
    evals!("health", "{}; the sessions are the only source", health),
    evals!(
        "overview",
        "{query?:{window?:string,from_ms?:integer,to_ms?:integer,domain?:string,include?:'sparkline',provider?:string,machine_id?:string,detail?:'compact'|'full'}}; default 7d, maximum 90d",
        overview
    ),
    evals!(
        "metric",
        "{query:{metric:string,window?:string,from_ms?:integer,to_ms?:integer,granularity?:'auto'|'hour'|'day',by?:'provider'|'machine_id',provider?:string,machine_id?:string,detail?:'compact'|'full'}}",
        metric
    ),
    evals!(
        "drilldown",
        "{query:{metric:string,dim:'provider'|'machine_id',window?:string,from_ms?:integer,to_ms?:integer,limit?:integer,provider?:string,machine_id?:string,detail?:'compact'|'full'}}",
        drilldown
    ),
    evals!(
        "exemplars",
        "{query:{metric:string,window?:string,from_ms?:integer,to_ms?:integer,provider?:string,machine_id?:string,limit?:integer,detail?:'compact'|'full'}}; the newest sessions that need attention",
        exemplars
    ),
    evals!(
        "compare",
        "{query:{metric:string,a_window?:string,b_window?:string,window?:string,from_ms?:integer,to_ms?:integer,dim?:'provider'|'machine_id',a?:string,b?:string,provider?:string,machine_id?:string,detail?:'compact'|'full'}}; two windows, or two values of dim within one",
        compare
    ),
];

struct Row {
    session: String,
    created: u64,
    changed: u64,
    provider: String,
    machine: String,
    bad: bool,
}

impl Row {
    fn value(&self, dimension: &str) -> &str {
        if dimension == "provider" {
            &self.provider
        } else {
            &self.machine
        }
    }
}

struct Set {
    rows: Vec<Row>,
    filters: Value,
}

async fn all(door: &Door) -> Result<Vec<Row>, Error> {
    let rows = page::sessions(door).await?;
    Ok(rows
        .iter()
        .map(|s| {
            let text = |key: &str| s[key].as_str().unwrap_or_default().to_owned();
            let session = text("session");
            let machine = door.root.machine_of(&session).ok().flatten();
            let start = attention(s).is_some_and(|why| why.starts_with("start_"));
            Row {
                created: s["created_ms"].as_u64().unwrap_or(0),
                changed: s["changed_ms"].as_u64().unwrap_or(0),
                provider: text("provider"),
                machine: machine.unwrap_or_else(|| "unreported".into()),
                bad: start,
                session,
            }
        })
        .collect())
}

/// The sessions behind the filters, of any age.
async fn chosen(door: &Door, q: &Value) -> Result<Set, Error> {
    if let Some(metric) = q.get("metric")
        && metric != ID
    {
        return Err(argument(format!("the metric here is {ID}")));
    }
    if !matches!(q["detail"].as_str(), None | Some("compact" | "full")) {
        return Err(argument("detail accepts compact, full"));
    }
    let mut filters = json!({});
    let mut wanted = Vec::new();
    for key in DIMENSIONS {
        if let Some(all) = filter(q, key, &[])? {
            filters[key] = json!(all);
            wanted.push((*key, all));
        }
    }
    let mut rows = all(door).await?;
    rows.retain(|row| {
        let fits = |(key, all): &(&str, Vec<String>)| all.iter().any(|v| v == row.value(key));
        wanted.iter().all(fits)
    });
    Ok(Set { rows, filters })
}

fn within<'a>(rows: &'a [Row], time: &page::Span) -> Vec<&'a Row> {
    let fits = |row: &&Row| (time.from..time.to).contains(&row.created);
    rows.iter().filter(fits).collect()
}

fn aggregate(rows: &[&Row]) -> Value {
    let bad = rows.iter().filter(|row| row.bad).count();
    let estimate = (!rows.is_empty()).then_some(bad as f64 / rows.len() as f64);
    json!({"estimate":estimate,"ci":null,"ci_unavailable":NOT_SAMPLED,
        "n_units":rows.len(),"n_events":rows.len()})
}

fn with(mut value: Value, more: Value) -> Value {
    if let (Some(value), Value::Object(more)) = (value.as_object_mut(), more) {
        value.extend(more);
    }
    value
}

fn groups<'a>(rows: &[&'a Row], by: &str) -> Vec<(&'a str, Vec<&'a Row>)> {
    let mut all = BTreeMap::<&str, Vec<&Row>>::new();
    for row in rows {
        all.entry(row.value(by)).or_default().push(row);
    }
    let mut all: Vec<_> = all.into_iter().collect();
    all.sort_by_key(|(_, rows)| std::cmp::Reverse(rows.len()));
    all
}

fn points(rows: &[&Row], time: &page::Span, bucket: u64) -> Vec<Value> {
    let count = (time.to - time.from).div_ceil(bucket);
    let mut all = vec![Vec::new(); usize::try_from(count).unwrap_or(0)];
    for row in rows {
        let at = usize::try_from((row.created - time.from) / bucket).unwrap_or(usize::MAX);
        if let Some(part) = all.get_mut(at) {
            part.push(*row);
        }
    }
    let start = |i: usize| time.from + i as u64 * bucket;
    all.iter()
        .enumerate()
        .map(|(i, rows)| with(json!({"bucket_start_ms":start(i)}), aggregate(rows)))
        .collect()
}

fn resolved(set: &Set, time: &page::Span) -> Value {
    json!({"as_of_ms":page::now(),"filters":set.filters,"engine_version":"session-summary-v1",
        "window":{"from_ms":time.from,"to_ms":time.to,"window":time.window}})
}

fn dimension<'a>(q: &'a Value, key: &str) -> Result<Option<&'a str>, Error> {
    match q.get(key) {
        None => Ok(None),
        Some(value) => value
            .as_str()
            .filter(|v| DIMENSIONS.contains(v))
            .map(Some)
            .ok_or_else(|| argument(format!("{key} accepts {}", DIMENSIONS.join(", ")))),
    }
}

fn definition() -> Value {
    json!({"id":ID,"title":"Sessions with a held, refused or uncertain start",
        "description":"Current status of the sessions by their time of creation, sleeping ones included.",
        "version":1,"domain":"sessions","role":"guardrail","statistic":"proportion","unit":"ratio",
        "direction":"lower_is_better","strata":DIMENSIONS,"lifecycle":"active"})
}

async fn registry(door: &Door, input: &Value) -> Result<Value, Error> {
    let q = query(input, &["cursor", "limit", "detail"])?;
    limit(&q, 20, 50)?;
    if q.get("cursor").is_some() {
        return Err(argument("there is one page"));
    }
    let rows = all(door).await?;
    let rows: Vec<_> = rows.iter().collect();
    let values = |key| {
        let mut all: Vec<_> = groups(&rows, key).into_iter().map(|(v, _)| v).collect();
        all.sort_unstable();
        all
    };
    Ok(
        json!({"metrics":[definition()],"packs":[],"rejected":[],"next_cursor":null,
        "strata":{"provider":values("provider"),"machine_id":values("machine_id")}}),
    )
}

async fn health(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &[])?;
    let rows = all(door).await?;
    let today = span(&json!({}), "24h", DAY, DAY)?;
    Ok(json!({"mode":"monitor",
        "ledger":{"backend":"session summaries","rows":rows.len(),"bytes":null},
        "facts_24h":[{"family":"sessions","rows":within(&rows, &today).len()}],"projectors":[]}))
}

const WHEN: [&str; 6] = [
    "window",
    "from_ms",
    "to_ms",
    "provider",
    "machine_id",
    "detail",
];

fn keys(more: &[&'static str]) -> Vec<&'static str> {
    WHEN.iter().chain(more).copied().collect()
}

async fn overview(door: &Door, input: &Value) -> Result<Value, Error> {
    let q = query(input, &keys(&["domain", "include"]))?;
    let time = span(&q, "7d", 60, 90 * DAY)?;
    filter(&q, "domain", &["sessions"])?;
    let include = filter(&q, "include", &["sparkline"])?;
    let set = chosen(door, &q).await?;
    let rows = within(&set.rows, &time);
    let mut row = with(definition(), aggregate(&rows));
    row["metric"] = json!(ID);
    row["delta_unavailable"] = json!("Current state only");
    if include.is_some() {
        row["sparkline"] = json!(points(&rows, &time, 24 * HOUR_MS));
    }
    Ok(json!({"resolved_query":resolved(&set, &time),
        "domains":[{"domain":"sessions","metrics":[row]}]}))
}

async fn metric(door: &Door, input: &Value) -> Result<Value, Error> {
    let q = query(input, &keys(&["metric", "granularity", "by"]))?;
    let time = span(&q, "7d", 60, 90 * DAY)?;
    let bucket = match q.get("granularity").map(Value::as_str) {
        Some(Some("hour")) => HOUR_MS,
        Some(Some("day")) => 24 * HOUR_MS,
        None | Some(Some("auto")) if time.to - time.from <= 24 * HOUR_MS => HOUR_MS,
        None | Some(Some("auto")) => 24 * HOUR_MS,
        _ => return Err(argument("granularity accepts auto, hour, day")),
    };
    if (time.to - time.from) / bucket > 800 {
        return Err(argument("narrow the window for this granularity"));
    }
    let by = dimension(&q, "by")?;
    let set = chosen(door, &q).await?;
    let rows = within(&set.rows, &time);
    let parts = match by {
        Some(by) => groups(&rows, by)
            .into_iter()
            .map(|(v, rows)| (Some(v), rows))
            .collect(),
        None => vec![(None, rows.clone())],
    };
    let series: Vec<_> = parts
        .iter()
        .take(6)
        .map(|(stratum, rows)| json!({"stratum":stratum,"points":points(rows, &time, bucket)}))
        .collect();
    Ok(
        json!({"resolved_query":resolved(&set, &time),"metric":definition(),
        "summary":aggregate(&rows),"series":series,
        "omitted":{"series":parts.len().saturating_sub(6)}}),
    )
}

async fn drilldown(door: &Door, input: &Value) -> Result<Value, Error> {
    let q = query(input, &keys(&["metric", "dim", "limit"]))?;
    let time = span(&q, "7d", 60, 90 * DAY)?;
    let most = limit(&q, 20, 50)?;
    let by = dimension(&q, "dim")?.ok_or_else(|| argument("dim is required"))?;
    let set = chosen(door, &q).await?;
    let rows = within(&set.rows, &time);
    let parts = groups(&rows, by);
    let shown: Vec<_> = parts
        .iter()
        .take(most)
        .map(|(value, rows)| with(json!({"value":value}), aggregate(rows)))
        .collect();
    Ok(
        json!({"resolved_query":resolved(&set, &time),"rows":shown,"next_cursor":null,
        "omitted":{"rows":parts.len().saturating_sub(most)}}),
    )
}

async fn exemplars(door: &Door, input: &Value) -> Result<Value, Error> {
    let q = query(input, &keys(&["metric", "limit"]))?;
    let time = span(&q, "7d", 60, 90 * DAY)?;
    let most = limit(&q, 20, 20)?;
    let set = chosen(door, &q).await?;
    let rows = within(&set.rows, &time);
    let mut bad: Vec<_> = rows.iter().filter(|row| row.bad).collect();
    bad.sort_by_key(|row| std::cmp::Reverse(row.created));
    let shown: Vec<_> = bad
        .iter()
        .take(most)
        .map(|row| {
            json!({"session_id":row.session,"session_created_at_ms":row.created,
                "last_at_ms":row.changed})
        })
        .collect();
    Ok(
        json!({"resolved_query":resolved(&set, &time),"sessions":shown,
        "sampling":{"population":"latest session summaries needing attention","scanned":rows.len()},
        "next_cursor":null,"omitted":{"sessions":bad.len().saturating_sub(most)}}),
    )
}

async fn compare(door: &Door, input: &Value) -> Result<Value, Error> {
    let q = query(
        input,
        &keys(&["metric", "a_window", "b_window", "dim", "a", "b"]),
    )?;
    let set = chosen(door, &q).await?;
    let time = span(&q, "7d", 60, 90 * DAY)?;
    let side = |key: &str| -> Result<Vec<&Row>, Error> {
        if q.get("a_window").is_some() || q.get("b_window").is_some() {
            let window = q[format!("{key}_window")]
                .as_str()
                .ok_or_else(|| argument("give a_window and b_window"))?;
            let time = span(&json!({"window":window}), window, 60, 90 * DAY)?;
            return Ok(within(&set.rows, &time));
        }
        let by = dimension(&q, "dim")?.unwrap_or("provider");
        let value = q[key]
            .as_str()
            .ok_or_else(|| argument("give two windows, or a and b of dim"))?;
        let mut rows = within(&set.rows, &time);
        rows.retain(|row| row.value(by) == value);
        Ok(rows)
    };
    let (a, b) = (aggregate(&side("a")?), aggregate(&side("b")?));
    let change = b["estimate"]
        .as_f64()
        .zip(a["estimate"].as_f64())
        .map(|(b, a)| b - a);
    Ok(
        json!({"resolved_query":resolved(&set, &time),"a":a,"b":b,"observational":true,
        "difference":{"estimate":change,"ci":null,"ci_unavailable":NOT_SAMPLED}}),
    )
}

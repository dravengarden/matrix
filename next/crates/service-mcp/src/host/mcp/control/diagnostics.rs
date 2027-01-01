//! diagnostics.*: what the page shows about its own faults, the state of the
//! sessions and the release. Only codes, times and counts, never a text that a
//! person or an agent wrote. Nothing here has a store of its own.
use super::{
    Door, Operation,
    errors::{Error, argument, only_keys, text},
    page::{self, Read, filter, limit, query, span},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const DAY: u64 = 1440;

pub(super) const READS: &[(Operation, Read)] = &[
    (
        page::read(
            "diagnostics.logs",
            "{query?:{kind?:string,severity?:string,state?:string,agent?:string,window?:string,from_ms?:number,to_ms?:number,session?:string,cursor?:string,limit?:number}}; sessions that need attention now, by their last change; pass next_cursor to continue",
        ),
        |door, input| Box::pin(async move { logs(&door, &input).await }),
    ),
    (
        page::read("diagnostics.log", "{id:string}"),
        |door, input| Box::pin(async move { log(&door, &input).await }),
    ),
    (page::read("diagnostics.incidents", "{}"), |door, input| {
        Box::pin(async move {
            only_keys(&input, &[])?;
            let mut rows = issues(&door).await?;
            rows.truncate(200);
            Ok(json!(rows))
        })
    }),
    (
        page::read(
            "diagnostics.metrics",
            "{query?:{memory_schema?:1|2}}; size of the database and the process, sessions and Machines",
        ),
        |door, input| Box::pin(async move { metrics(&door, &input).await }),
    ),
    (
        page::read(
            "diagnostics.upgrade_overview",
            "{query?:{compact?:boolean,status?:'all'|'attention',machine?:string,machines?:string,refresh?:boolean}}; the release of this service, its Machines and the sessions that still run an older provider version. There is no per-Machine plugin registry",
        ),
        |door, input| Box::pin(async move { upgrades(&door, &input).await }),
    ),
    (
        page::read(
            "diagnostics.observability_overview",
            "{query?:{window?:string,from_ms?:number,to_ms?:number,surface?:string,build?:string,refresh?:boolean}}; operator-only aggregates of the faults that the page reported and of sessions that need attention. window 5m..30d, default 24h, or an exact range. At most 7 days and the newest 1024 faults are kept. There are no timing samples here: slo_rows is empty and coverage_status incomplete",
        ),
        |door, input| Box::pin(async move { overview(&door, &input).await }),
    ),
    (
        page::read(
            "diagnostics.ui_anomalies",
            "{query?:{window?:string,from_ms?:number,to_ms?:number,domain?:string,code?:string,code_prefix?:string,level?:string,surface?:string,build?:string,trace_id?:string,cursor?:string,limit?:number}}; operator-only own UI evidence. CSV <=16: domain=transcript,richtext,draft,queue,delivery,network; level=warning,error,critical; surface=desktop,mobile,tablet,other; code OR code_prefix; limit 1..50. Repeat filters with next_cursor. At most 7 days and the newest 1024 faults are kept",
        ),
        |door, input| Box::pin(async move { anomalies(&door, &input).await }),
    ),
];

/// A start that did not happen, a worker nobody knows of, or held input. The
/// reason stays in the session, as on the page.
pub(super) fn attention(s: &Value) -> Option<String> {
    let start = s["start"]["tag"].as_str().unwrap_or_default();
    if matches!(start, "refused" | "unknown" | "held") {
        return Some(format!("start_{start}"));
    }
    if s["worker"]["state"] == "unknown" {
        return Some("worker_unknown".into());
    }
    (s["issue"]["state"] == "held").then(|| "input_held".into())
}

async fn issues(door: &Door) -> Result<Vec<Value>, Error> {
    let mut rows: Vec<_> = page::sessions(door)
        .await?
        .iter()
        .filter_map(|s| {
            let status = attention(s)?;
            let (session, at) = (s["session"].as_str()?, s["changed_ms"].as_u64()?);
            Some(
                json!({"id":format!("{session}.{at}.{status}"),"occurred_at_ms":at,
                "kind":"session_error","severity":"error","state":"active",
                "title":"Session needs attention","provider":s["provider"],"agent":s["provider"],
                "classification":status,"session_ref":session,
                "summary":format!("Last session update · {}", status.replace('_', " "))}),
            )
        })
        .collect();
    rows.sort_by(|a, b| {
        let key = |v: &Value| v["occurred_at_ms"].as_u64();
        key(b)
            .cmp(&key(a))
            .then_with(|| a["id"].as_str().cmp(&b["id"].as_str()))
    });
    Ok(rows)
}

fn kept(row: &Value, key: &str, wanted: &Option<Vec<String>>) -> bool {
    wanted
        .as_ref()
        .is_none_or(|all| all.iter().any(|one| row[key] == **one))
}

async fn logs(door: &Door, input: &Value) -> Result<Value, Error> {
    let q = query(
        input,
        &[
            "kind", "severity", "state", "agent", "window", "from_ms", "to_ms", "session",
            "cursor", "limit",
        ],
    )?;
    let time = span(&q, "7d", 60, 365 * DAY)?;
    let kinds = [
        "session_error",
        "provider_error",
        "cache_anomaly",
        "automation",
    ];
    let levels = ["info", "warning", "error", "critical"];
    let wanted = [
        ("kind", filter(&q, "kind", &kinds)?),
        ("severity", filter(&q, "severity", &levels)?),
        ("state", filter(&q, "state", &[])?),
        ("agent", filter(&q, "agent", &[])?),
        ("session_ref", filter(&q, "session", &[])?),
    ];
    let most = limit(&q, 25, 100)?;
    let rows: Vec<_> = issues(door)
        .await?
        .into_iter()
        .filter(|row| {
            row["occurred_at_ms"]
                .as_u64()
                .is_some_and(|at| (time.from..=time.to).contains(&at))
                && wanted.iter().all(|(key, all)| kept(row, key, all))
        })
        .collect();
    let first = match q.get("cursor") {
        None => 0,
        Some(cursor) => rows
            .iter()
            .position(|row| row["id"] == *cursor)
            .ok_or_else(|| argument("the cursor is no longer there; begin again"))?,
    };
    let next = rows.get(first + most).map(|row| row["id"].clone());
    let items: Vec<_> = rows.into_iter().skip(first).take(most).collect();
    Ok(json!({"items":items,"next_cursor":next}))
}

async fn log(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["id"])?;
    let id = input["id"]
        .as_str()
        .filter(|id| id.len() <= 512)
        .ok_or_else(|| argument("id must be an id string"))?;
    let mut row = issues(door)
        .await?
        .into_iter()
        .find(|row| row["id"] == id)
        .ok_or("not_found")?;
    row["sections"] = json!([{"title":"Current session","fields":[
        {"label":"Session","value":row["session_ref"],"copyable":true},
        {"label":"Provider","value":row["provider"],"copyable":true}]}]);
    Ok(row)
}

async fn metrics(door: &Door, input: &Value) -> Result<Value, Error> {
    let q = query(input, &["memory_schema"])?;
    if !matches!(
        q.get("memory_schema").map(Value::as_u64),
        None | Some(Some(1 | 2))
    ) {
        return Err(argument("memory_schema must be 1 or 2"));
    }
    let mut all = page::get(door, "/v1/settings/metrics").await?;
    let machines = page::get(door, "/v1/settings/maintenance").await?;
    let rows = machines["machines"].as_array().ok_or("unavailable")?;
    let online = rows.iter().filter(|m| m["connected"] == true).count();
    let workers: u64 = rows.iter().filter_map(|m| m["used"].as_u64()).sum();
    all["runtime_connected"] = json!(online > 0);
    all["runtime_workers"] = json!(workers);
    all["machines"] = json!(rows.len());
    all["machines_online"] = json!(online);
    Ok(all)
}

async fn upgrades(door: &Door, input: &Value) -> Result<Value, Error> {
    let q = query(
        input,
        &["compact", "status", "machine", "machines", "refresh"],
    )?;
    let status = filter(&q, "status", &["attention"])?;
    let wanted = match q.get("machine") {
        Some(_) if q.get("machines").is_some() => {
            return Err(argument("machine and machines name the same filter"));
        }
        Some(_) => filter(&q, "machine", &[])?,
        None => filter(&q, "machines", &[])?,
    };
    let seen = page::ask(door, "/v1/settings/upgrades", None, "acp_generation").await?;
    let about = seen["about"].as_str().unwrap_or_default();
    let (version, digest) = about.split_once(' ').ok_or("unavailable")?;
    let machines: Vec<_> = seen["machines"]
        .as_array()
        .ok_or("unavailable")?
        .iter()
        .filter(|m| kept(m, "machine", &wanted))
        .filter(|m| status.is_none() || m["connected"] != true)
        .map(|m| {
            json!({"id":m["machine"],"connected":m["connected"],
                "status":if m["connected"] == true {"connected"} else {"offline"},
                "active_sessions":m["used"],"host_version":m["version"],
                "active_acp_generation":m["generation"]})
        })
        .collect();
    let trailing: Vec<_> = page::sessions(door)
        .await?
        .iter()
        .filter(|s| !s["update"].is_null())
        .map(|s| {
            let u = &s["update"];
            json!({"session_id":s["session"],"provider":s["provider"],"activity":s["activity"],
                "current_version":u["current"],"target_version":u["version"],
                "when_idle":u["scheduled"]})
        })
        .collect();
    let online = machines.iter().filter(|m| m["connected"] == true).count();
    Ok(
        json!({"schema":"cowboy.upgrade-overview/v1","generated_at_ms":page::now(),
        "service":{"controller_version":version,"component_release":format!("Service sha256:{digest}")},
        "summary":{"machines_total":machines.len(),"machines_online":online,
            "trailing_sessions":trailing.len()},
        "machines":machines,
        "trailing_sessions":{"total":trailing.len(),"items":trailing.iter().take(16).collect::<Vec<_>>()},
        "omitted":{"trailing_sessions":trailing.len().saturating_sub(16)}}),
    )
}

/// The faults of the page within a time, newest first, and what is known of
/// the time before the first one.
async fn faults(door: &Door, time: &page::Span) -> Result<(Vec<Value>, Value), Error> {
    let mut history = page::get(door, "/v1/settings/ui-history").await?;
    let Value::Array(rows) = history["items"].take() else {
        return Err("unavailable".into());
    };
    let oldest = rows.last().map(|r| r["item"]["ts_ms"].clone());
    let truncated = history["truncated"] == true;
    let cut = truncated
        && oldest
            .as_ref()
            .and_then(Value::as_u64)
            .is_some_and(|at| at > time.from);
    let rows = rows
        .into_iter()
        .filter_map(|mut row| {
            let item = row["item"].take();
            let at = item["ts_ms"].as_u64()?;
            let code = item["code"].as_str()?.replace("_dot_", ".");
            (time.from..=time.to).contains(&at).then(|| {
                let domain = code.split('.').next().unwrap_or_default();
                let mut fault = json!({"ts_ms":at,"domain":domain,"code":code,
                    "level":item["level"],"surface":row["surface"],"build":row["build"]});
                if let Some(trace) = item["trace_id"].as_str() {
                    fault["trace_id"] = json!(trace);
                }
                fault
            })
        })
        .collect();
    let coverage = json!({"oldest_record_ms":oldest,"retention_limited":true,"truncated":cut,
        "issues":["At most 7 days and the newest 1024 faults are kept."]});
    Ok((rows, coverage))
}

const SURFACES: &[&str] = &["desktop", "mobile", "tablet", "other"];

async fn anomalies(door: &Door, input: &Value) -> Result<Value, Error> {
    let q = query(
        input,
        &[
            "window",
            "from_ms",
            "to_ms",
            "domain",
            "code",
            "code_prefix",
            "level",
            "surface",
            "build",
            "trace_id",
            "cursor",
            "limit",
        ],
    )?;
    if q.get("code").is_some() && q.get("code_prefix").is_some() {
        return Err(argument("give code or code_prefix"));
    }
    let time = span(&q, "24h", 5, 30 * DAY)?;
    let wanted = [
        ("domain", filter(&q, "domain", &[])?),
        ("code", filter(&q, "code", &[])?),
        (
            "level",
            filter(&q, "level", &["warning", "error", "critical"])?,
        ),
        ("surface", filter(&q, "surface", SURFACES)?),
        ("build", filter(&q, "build", &[])?),
        ("trace_id", filter(&q, "trace_id", &[])?),
    ];
    let prefix = match q.get("code_prefix") {
        None => "",
        Some(_) => text(&q, "code_prefix")?,
    };
    let most = limit(&q, 50, 50)?;
    let (rows, mut answer) = faults(door, &time).await?;
    // A cursor pins the end of the range, so that new faults move nothing.
    let (to, skip) = match q.get("cursor") {
        None => (time.to, 0),
        Some(cursor) => cursor
            .as_str()
            .and_then(|c| c.split_once('.'))
            .and_then(|(to, skip)| Some((to.parse().ok()?, skip.parse().ok()?)))
            .ok_or_else(|| argument("invalid cursor"))?,
    };
    let rows: Vec<_> = rows
        .into_iter()
        .filter(|row| {
            row["ts_ms"].as_u64().is_some_and(|at| at <= to)
                && wanted.iter().all(|(key, all)| kept(row, key, all))
                && row["code"].as_str().is_some_and(|c| c.starts_with(prefix))
        })
        .collect();
    let left = rows.len().saturating_sub(skip).saturating_sub(most);
    answer["schema"] = json!("cowboy.observability.ui-anomalies/v1");
    answer["window"] = time.window;
    answer["from_ms"] = json!(time.from);
    answer["to_ms"] = json!(to);
    answer["omitted_items"] = json!(left);
    answer["next_cursor"] = json!((left > 0).then(|| format!("{to}.{}", skip + most)));
    answer["items"] = rows.into_iter().skip(skip).take(most).collect();
    Ok(answer)
}

async fn overview(door: &Door, input: &Value) -> Result<Value, Error> {
    let q = query(
        input,
        &["window", "from_ms", "to_ms", "surface", "build", "refresh"],
    )?;
    let time = span(&q, "24h", 5, 30 * DAY)?;
    let wanted = [
        ("surface", filter(&q, "surface", SURFACES)?),
        ("build", filter(&q, "build", &[])?),
    ];
    let (rows, coverage) = faults(door, &time).await?;
    let mut counts = BTreeMap::<(String, String), (u64, Value)>::new();
    let rows = rows
        .iter()
        .filter(|row| wanted.iter().all(|(key, all)| kept(row, key, all)));
    for row in rows {
        let key = |k: &str| row[k].as_str().unwrap_or_default().to_owned();
        // The newest comes first.
        let entry = counts
            .entry((key("code"), key("level")))
            .or_insert_with(|| (0, row["ts_ms"].clone()));
        entry.0 += 1;
    }
    let mut rollups: Vec<_> = counts
        .into_iter()
        .map(|((code, level), (count, latest))| {
            json!({"domain":code.split('.').next(),"code":code,"level":level,"count":count,
                "latest_ms":latest})
        })
        .collect();
    rollups.sort_by_key(|r| std::cmp::Reverse((r["count"].as_u64(), r["latest_ms"].as_u64())));
    let active: Vec<_> = issues(door)
        .await?
        .into_iter()
        .filter(|row| {
            row["occurred_at_ms"]
                .as_u64()
                .is_some_and(|at| (time.from..=time.to).contains(&at))
        })
        .collect();
    let truncated = active.len() > 10 || rollups.len() > 20 || coverage["truncated"] == true;
    let (left, more) = (
        rollups.len().saturating_sub(20),
        active.len().saturating_sub(10),
    );
    rollups.truncate(20);
    Ok(
        json!({"schema":"cowboy.observability.overview/v1","window":time.window,
        "from_ms":time.from,"to_ms":time.to,
        "coverage_status":"incomplete","local_query_complete":false,
        "slo_rows":[],"omitted_slo_rows":0,
        "anomaly_rollups":rollups,"omitted_anomaly_rollups":left,"ui_anomalies":coverage,
        "runtime_incidents":active.iter().take(10).collect::<Vec<_>>(),"omitted_runtime_incidents":more,
        "truncated":truncated,
        "issues":["No timing samples are kept here.","Sessions count by their last change only."]}),
    )
}

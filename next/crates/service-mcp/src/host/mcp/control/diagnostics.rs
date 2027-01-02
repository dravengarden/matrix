//! diagnostics.*: what the page shows about its own faults, the state of the
//! sessions and the release. Only codes, times and counts, never a text that a
//! person or an agent wrote, except the reason of a failed turn. Nothing here
//! has a store of its own.
use super::{
    Door, Operation, accounts,
    errors::{Error, argument, only_keys, text},
    page::{self, Read, filter, limit, query, span},
    troubles::troubles,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const DAY: u64 = 1440;

pub(super) const READS: &[(Operation, Read)] = &[
    (
        page::read(
            "diagnostics.logs",
            "{query?:{kind?:string,severity?:string,state?:string,agent?:string,window?:string,from_ms?:number,to_ms?:number,session?:string,cursor?:string,limit?:number}}; newest first: turns that failed, workers that stopped within a turn and sessions that need attention now (session_error), and turns that lost a warm prompt cache (cache_anomaly). window 1h..365d, default 7d, or an exact range. The newest 200 turns of each of the 500 last changed sessions are looked at; truncated says that there are more. No requests of providers and no automatic account actions are logged here, so provider_error and automation find nothing. The model of a row is null. pass next_cursor to continue",
        ),
        |door, input| Box::pin(async move { logs(&door, &input).await }),
    ),
    (
        page::read(
            "diagnostics.log",
            "{id:string}; an id of diagnostics.logs; with the turn to read in sessions.history",
        ),
        |door, input| Box::pin(async move { log(&door, &input).await }),
    ),
    (
        page::read(
            "diagnostics.incidents",
            "{}; the newest 200 session errors of the last 30 days, as in diagnostics.logs",
        ),
        |door, input| {
            Box::pin(async move {
                only_keys(&input, &[])?;
                let (mut rows, _) = past(&door, &last(30 * DAY)).await?;
                rows.retain(|row| row["kind"] == "session_error");
                rows.truncate(200);
                Ok(json!(rows))
            })
        },
    ),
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
            "{query?:{window?:string,from_ms?:number,to_ms?:number,surface?:string,build?:string,refresh?:boolean}}; operator-only aggregates of the faults that the page reported and of session errors. window 5m..30d, default 24h, or an exact range. At most 45 days and the newest 8192 faults are kept. There are no timing samples here: slo_rows is empty and coverage_status incomplete",
        ),
        |door, input| Box::pin(async move { overview(&door, &input).await }),
    ),
    (
        page::read(
            "diagnostics.ui_anomalies",
            "{query?:{window?:string,from_ms?:number,to_ms?:number,domain?:string,code?:string,code_prefix?:string,level?:string,surface?:string,build?:string,trace_id?:string,cursor?:string,limit?:number}}; operator-only own UI evidence. CSV <=16: domain=transcript,richtext,draft,queue,delivery,network; level=warning,error,critical; surface=desktop,mobile,tablet,other; code OR code_prefix; limit 1..50. Repeat filters with next_cursor. At most 45 days and the newest 8192 faults are kept",
        ),
        |door, input| Box::pin(async move { anomalies(&door, &input).await }),
    ),
    (
        page::read(
            "diagnostics.signal_digest",
            "{query?:{day?:integer,offset?:integer,limit?:integer}}; operator-only daily counts of the faults that the page reported. day is UTC epoch day, default latest completed day; the last 44 finished days and the newest 8192 faults are kept, no_digest when newer ones pushed the day out. previous_7d counts the preceding 7 days and is null while they are not all kept; flags: new_code, or new_in_retained_evidence without such a baseline. No triage. Missing coverage is not health. limit 1..50, repeat day with next_offset",
        ),
        |door, input| Box::pin(async move { digest(&door, &input).await }),
    ),
    (
        page::read(
            "diagnostics.perf",
            "{query:{kind:'catalog'}}; the timings of this service go to the trace collector of its host and are not kept here, so the catalog is empty and says so. No other kind can be answered",
        ),
        |door, input| Box::pin(async move { perf(&door, &input) }),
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

/// Sessions whose turns are looked at, the last changed ones.
const SESSIONS: usize = 500;

fn last(minutes: u64) -> page::Span {
    let to = page::now();
    page::Span {
        from: to.saturating_sub(minutes * 60_000),
        to,
        window: Value::Null,
    }
}

/// What went wrong within a time, newest first, and whether sessions were
/// left out. Every session is one short read of the ledger.
async fn past(door: &Door, time: &page::Span) -> Result<(Vec<Value>, bool), Error> {
    let mut all = page::sessions(door).await?;
    let mut rows = now_wrong(&all);
    rows.retain(|row| within(row, time));
    let changed = |s: &Value| s["changed_ms"].as_u64().unwrap_or(0);
    all.retain(|s| changed(s) >= time.from);
    all.sort_by_key(|s| std::cmp::Reverse(changed(s)));
    let truncated = all.len() > SESSIONS;
    let named: Vec<_> = all
        .iter()
        .take(SESSIONS)
        .filter_map(|s| s["session"].as_str().map(str::to_owned))
        .collect();
    rows.extend(turns(door, named, time).await?);
    rows.sort_by(|a, b| place(b).cmp(&place(a)));
    Ok((rows, truncated))
}

async fn turns(door: &Door, named: Vec<String>, time: &page::Span) -> Result<Vec<Value>, Error> {
    let (root, from, to) = (door.root.clone(), time.from, time.to);
    let caller = door.binding.launch.session_id.clone();
    accounts::aside(move || {
        let mut rows = Vec::new();
        for session in named {
            let Some((provider, ends)) = root.endings(&caller, &session)? else {
                continue;
            };
            for mut row in troubles(&session, &ends) {
                let at = row["occurred_at_ms"].as_u64();
                if at.is_some_and(|at| at > 0 && (from..=to).contains(&at)) {
                    row["provider"] = json!(provider);
                    row["agent"] = json!(provider);
                    rows.push(row);
                }
            }
        }
        Ok(rows)
    })
    .await
    .map_err(|_| "unavailable".into())
}

fn within(row: &Value, time: &page::Span) -> bool {
    row["occurred_at_ms"]
        .as_u64()
        .is_some_and(|at| (time.from..=time.to).contains(&at))
}

/// The order of the rows, which a cursor names too.
fn place(row: &Value) -> (u64, &str) {
    (
        row["occurred_at_ms"].as_u64().unwrap_or(0),
        row["id"].as_str().unwrap_or_default(),
    )
}

fn now_wrong(sessions: &[Value]) -> Vec<Value> {
    sessions
        .iter()
        .filter_map(|s| {
            let status = attention(s)?;
            let (session, at) = (s["session"].as_str()?, s["changed_ms"].as_u64()?);
            Some(
                json!({"id":format!("{session}.{at}.{status}"),"occurred_at_ms":at,
                "kind":"session_error","severity":"error","state":"active",
                "title":"Session needs attention","provider":s["provider"],"agent":s["provider"],"model":null,
                "classification":status,"session_ref":session,
                "summary":format!("Last session update · {}", status.replace('_', " "))}),
            )
        })
        .collect()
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
    let after: Option<(u64, String)> = match q.get("cursor") {
        None => None,
        Some(cursor) => Some(
            cursor
                .as_str()
                .and_then(|c| c.split_once('.'))
                .and_then(|(at, id)| Some((at.parse().ok()?, id.to_owned())))
                .ok_or_else(|| argument("invalid cursor"))?,
        ),
    };
    let (rows, truncated) = past(door, &time).await?;
    let mut items: Vec<_> = rows
        .into_iter()
        .filter(|row| {
            let later = after
                .as_ref()
                .is_none_or(|(at, id)| place(row) < (*at, id.as_str()));
            later && wanted.iter().all(|(key, all)| kept(row, key, all))
        })
        .take(most + 1)
        .collect();
    let more = items.len() > most;
    items.truncate(most);
    let next = items.last().filter(|_| more).map(|row| {
        let (at, id) = place(row);
        format!("{at}.{id}")
    });
    Ok(json!({"items":items,"next_cursor":next,"truncated":truncated}))
}

async fn log(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["id"])?;
    let id = input["id"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 512)
        .ok_or_else(|| argument("id must be an id string"))?;
    let all = page::sessions(door).await?;
    let mut rows = now_wrong(&all);
    // The turns of one session have its name in the middle of their id.
    let named = all.iter().filter_map(|s| s["session"].as_str());
    if let Some(one) = named
        .filter(|s| id.contains(&format!(":{s}:")))
        .map(str::to_owned)
        .next()
    {
        rows.extend(turns(door, vec![one], &last(365 * DAY)).await?);
    }
    let mut row = rows
        .into_iter()
        .find(|row| row["id"] == id)
        .ok_or("not_found")?;
    let field = |label: &str, value: &Value| json!({"label":label,"value":value,"copyable":true});
    let mut fields = vec![
        field("Log ID", &row["id"]),
        field("Session", &row["session_ref"]),
        field("Provider", &row["provider"]),
        field("Classification", &row["classification"]),
    ];
    if let Some((_, turn)) = id.rsplit_once(':') {
        fields.push(field("Position in the history", &json!(turn)));
    }
    row["sections"] = json!([{"title":"Session","fields":fields}]);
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
    let asked = page::Ask {
        path: "/v1/settings/ui-history".into(),
        body: None,
        reads: "",
        headers: vec![("matrix-history", "all".into())],
    };
    let mut history = page::with(door, asked).await?;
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
        "issues":["At most 45 days and the newest 8192 faults are kept."]});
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

/// One finished UTC day of the faults, by code. The old digest had more
/// sources, so this one never calls a day complete.
async fn digest(door: &Door, input: &Value) -> Result<Value, Error> {
    const DAY_MS: u64 = DAY * 60_000;
    let q = query(input, &["day", "offset", "limit"])?;
    let number = |key: &str, usual: u64| match q.get(key) {
        None => Ok(usual),
        Some(n) => n
            .as_u64()
            .ok_or_else(|| argument(format!("{key} must be a whole number"))),
    };
    let today = page::now() / DAY_MS;
    let day = number("day", today.saturating_sub(1))?;
    let offset = usize::try_from(number("offset", 0)?).unwrap_or(usize::MAX);
    let most = limit(&q, 40, 50)?;
    let none = json!({"schema":"matrix.signal-digest/v1","status":"no_digest",
        "coverage_complete":false,"findings":[]});
    if day >= today || day + 44 < today {
        return Ok(none);
    }
    let (from, to) = (day * DAY_MS, (day + 1) * DAY_MS);
    let time = page::Span {
        from: from.saturating_sub(7 * DAY_MS),
        to: to - 1,
        window: Value::Null,
    };
    let (mut rows, coverage) = faults(door, &time).await?;
    let oldest = coverage["oldest_record_ms"].as_u64();
    // Newer faults have pushed out that day. Nothing found would be a lie.
    if coverage["truncated"] == true && oldest.is_some_and(|at| at >= to) {
        return Ok(none);
    }
    // Only a fault from before those days shows that all of them are kept.
    let whole = oldest.is_some_and(|at| at <= time.from);
    let first = rows.partition_point(|row| row["ts_ms"].as_u64() >= Some(from));
    let mut earlier = BTreeMap::<String, u64>::new();
    for row in rows.drain(first..) {
        let code = row["code"].as_str().unwrap_or_default();
        *earlier.entry(code.to_owned()).or_default() += 1;
    }
    let mut counts = BTreeMap::<&str, (u64, &Value, &Value)>::new();
    for row in &rows {
        // The newest comes first.
        let entry = counts
            .entry(row["code"].as_str().unwrap_or_default())
            .or_insert((0, &row["ts_ms"], &row["level"]));
        entry.0 += 1;
    }
    let total = counts.len();
    let mut findings: Vec<_> = counts
        .into_iter()
        .map(|(code, (count, latest, level))| {
            let before = earlier.get(code).copied().unwrap_or(0);
            let new = if whole {
                "new_code"
            } else {
                "new_in_retained_evidence"
            };
            let flags: Vec<_> = (before == 0).then_some(new).into_iter().collect();
            json!({"key":format!("ui:{code}"),"source":"ui","code":code,"count":count,
                "previous_7d":whole.then_some(before),"flags":flags,
                "level":level,"latest_ms":latest})
        })
        .collect();
    findings.sort_by_key(|f| std::cmp::Reverse(f["count"].as_u64()));
    let end = offset.saturating_add(most);
    Ok(
        json!({"schema":"matrix.signal-digest/v1","day":day,"from_ms":from,
        "to_ms":to,"status":"incomplete_evidence","coverage_complete":false,
        "coverage":[{"source":"ui","complete":false,"baseline_complete":whole,"traffic":rows.len(),
            "truncated":coverage["truncated"],"issues":coverage["issues"]}],
        "finding_count":total,"next_offset":(end < total).then_some(end),
        "findings":findings.into_iter().skip(offset).take(most).collect::<Vec<_>>()}),
    )
}

fn perf(door: &Door, input: &Value) -> Result<Value, Error> {
    const WHERE: &str = "The timings of this service go to the trace collector of its host; the service keeps none and cannot read them.";
    page::owner(door)?;
    let q = query(input, &["kind"])?;
    if q["kind"] != "catalog" {
        return Err(argument(format!("kind must be catalog. {WHERE}")));
    }
    Ok(
        json!({"kind":"catalog","metrics":[],"coverage":{"complete":false,"available":false,
        "issues":[WHERE]}}),
    )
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
    let (mut active, cut) = past(door, &time).await?;
    active.retain(|row| row["kind"] == "session_error");
    let truncated = active.len() > 10 || rollups.len() > 20 || coverage["truncated"] == true || cut;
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
        "issues":["No timing samples are kept here."]}),
    )
}

//! What the turns of a session or an account read from the prompt cache, and
//! whether a long rest renews the context of a session. The numbers and the
//! rule are those of the page. Nothing is counted here a second time.
use super::{
    Door, Operation, Part, Write,
    errors::{Error, argument, only_keys, text},
    looks,
    page::{self, Ask, Read},
    sessions, through,
};
use crate::host::mcp::reads::usage;
use serde_json::{Value, json};

const PATH: &str = "/v1/cache";

pub(super) const READS: &[(Operation, Read)] = &[
    (
        page::read(
            "sessions.cache_metrics",
            "{session_id:string,query?:{limit?:integer}}; what the newest turns read from the prompt cache, their totals (last 1000 turns), coverage and the cache strategy. limit 1..100, default 30. The model of a turn is the last one that the worker reported before its end, from its newest 256 reports. Ask again while coverage.backfill_complete is false. Cache writes are null for a provider that does not count them. Not recorded here: keepalive of a cache (unsupported) and heartbeat_shadow (absent)",
        ),
        |door, input| Box::pin(async move { of_session(&door, &input).await }),
    ),
    (
        page::read(
            "accounts.cache_metrics",
            "{account:string,query?:{window?:'24h'|'7d'|'30d',from_ms?:integer,to_ms?:integer}}; what the turns of the account read from the prompt cache since its present sign-in, default 7d, or an exact range of at most 30 days. Not recorded here: a breakdown by model (by_model is empty), cache writes and reasoning tokens (null), renewed and compacted turns, and whether its sessions can be renewed (null; sessions.cache_metrics has them)",
        ),
        |door, input| Box::pin(async move { of_account(&door, &input).await }),
    ),
    (
        page::read(
            "sessions.context_rollover",
            "{session_id:string}; effective context renewal policy, idle time and whether the next message renews",
        ),
        |door, input| {
            Box::pin(async move {
                only_keys(&input, &["session_id"])?;
                let session = text(&input, "session_id")?;
                Ok(view(&door, session, 1).await?["renewal"].take())
            })
        },
    ),
];

pub(super) const PART: Part = Part {
    open: |door| door.root.acts_on_sessions() && door.root.renews_contexts(),
    operations: &[Operation {
        name: "sessions.context_rollover_set",
        write: true,
        input: "{session_id:string,body:{enabled:boolean|null}}; renew this session's agent context when a message arrives after the Provider cache expired; null inherits the choice of the owner for all sessions. A copy of a conversation cannot be renewed",
    }],
    answer: |write| Box::pin(async move { choose(&write).await.unwrap_or_else(|refusal| refusal) }),
};

async fn view(door: &Door, session: &str, limit: u64) -> Result<Value, Error> {
    if !door.root.renews_contexts() {
        return Err(Error {
            code: "unavailable".into(),
            detail: Some("the renewal of contexts and its numbers are switched off here".into()),
        });
    }
    let body = json!({"session":session,"limit":limit});
    page::ask(door, PATH, Some(body), "").await
}

async fn of_session(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["session_id", "query"])?;
    let session = text(input, "session_id")?;
    let nothing = json!({});
    let query = input
        .get("query")
        .filter(|q| !q.is_null())
        .unwrap_or(&nothing);
    only_keys(query, &["limit"])?;
    let most = match query.get("limit") {
        None => 30,
        Some(n) => n
            .as_u64()
            .ok_or_else(|| argument("limit must be a number"))?
            .clamp(1, 100),
    };
    Ok(view(door, session, most).await?["metrics"].take())
}

async fn of_account(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["account", "query"])?;
    let account = text(input, "account")?;
    let nothing = json!({});
    let query = input
        .get("query")
        .filter(|q| !q.is_null())
        .unwrap_or(&nothing);
    only_keys(query, &["window", "from_ms", "to_ms"])?;
    let exact = query.get("from_ms").is_some() || query.get("to_ms").is_some();
    let window = match query.get("window") {
        _ if exact => "custom",
        None => "7d",
        Some(window) => window
            .as_str()
            .filter(|w| matches!(*w, "24h" | "7d" | "30d"))
            .ok_or_else(|| argument("window must be 24h, 7d or 30d"))?,
    };
    let known = door.sources.accounts.get(account).ok_or("not_found")?;
    let provider = known.provider.clone();
    let asked = Ask {
        path: "/v1/settings/usage".into(),
        body: None,
        reads: "",
        headers: vec![
            (service_core::http::READS, format!("observed:{account}")),
            ("matrix-coverage", "since".into()),
        ],
    };
    let ask = json!({"account":account,"section":"activity","path":"","limit":200});
    let mut seen = through(door, &usage::FAMILY, "usage.read", ask).await?;
    if exact {
        let time = page::span(query, "7d", 1, 30 * 1440)?;
        let mut used = looks::used(door, account, &time).await?;
        let row = json!({"since_ms":used["since_ms"],"label":seen["label"],
            "observed":{"at":time.to,"range":used["totals"].take()}});
        let mut view = account_view(account, &provider, window, &row, time.to);
        let from = view["from_ms"].as_u64().unwrap_or(0).max(time.from);
        view["from_ms"] = json!(from);
        return Ok(view);
    }
    // The page adds up the places of a shared account, but not every provider.
    let mut all = page::with(door, asked).await?;
    let mut row = all["usage"]
        .as_array_mut()
        .and_then(|rows| rows.iter_mut().find(|row| row["label"] == account))
        .map_or(Value::Null, Value::take);
    if row["observed"].is_null() {
        row = json!({"since_ms":row["since_ms"],"observed":seen["page"]["data"]["windows"].take()});
    }
    row["label"] = seen["label"].take();
    Ok(account_view(account, &provider, window, &row, page::now()))
}

/// The form of the old Matrix. Nothing that is not known is a number.
fn account_view(account: &str, provider: &str, window: &str, row: &Value, now: u64) -> Value {
    let (days, name) = match window {
        "24h" => (1, "day"),
        "7d" => (7, "week"),
        "30d" => (30, "month"),
        _ => (30, "range"),
    };
    let t = &row["observed"][name];
    let to = row["observed"]["at"].as_u64().unwrap_or(now);
    let since = row["since_ms"].as_u64();
    let count = |key: &str| t[key].as_u64().unwrap_or_default();
    let (turns, measured, hits) = (count("turns"), count("measured"), count("hits_known"));
    let sum = |key: &str, of: u64| t[key].as_u64().filter(|_| of > 0);
    let (input, cached) = (sum("covered_input", hits), sum("cached", hits));
    let missed = input
        .zip(cached)
        .and_then(|(all, hit)| all.checked_sub(hit));
    #[allow(clippy::cast_precision_loss)]
    let share = |part: Option<u64>, whole: Option<u64>| {
        part.zip(whole)
            .filter(|(_, whole)| *whole > 0)
            .map(|(part, whole)| part as f64 / whole as f64)
    };
    json!({
        "account_id":account,"account_label":row["label"],"provider":provider,
        "provider_account_id":account,"window":window,
        "from_ms":to.saturating_sub(days * 86_400_000).max(since.unwrap_or(0)),"to_ms":to,
        "totals":{
            "total_turns":turns,"eligible_turns":turns,"observed_usage_turns":measured,
            "observed_cache_turns":hits,"observed_cache_write_turns":0,
            "renewed_turns":null,"compacted_turns":null,
            "inclusive_input_tokens":sum("input",measured),"output_tokens":sum("output",measured),
            "reasoning_tokens":null,
            "observed_cache_input_tokens":input,"cached_read_tokens":cached,
            "uncached_input_tokens":missed,
            "cache_write_tokens":null,"other_uncached_input_tokens":null,
            "cached_input_share":share(cached.filter(|_| missed.is_some()),input),
            "uncached_input_share":share(missed,input),
        },
        "by_model":[],
        "coverage":{
            "accounting_source":"worker","granularity":"turn","backfill_complete":false,
            "oldest_fact_ms":since,"newest_fact_ms":null,
            "usage_coverage_ratio":share(Some(measured),Some(turns)),
            "cache_coverage_ratio":share(Some(hits),Some(turns)),
        },
        "capabilities":{
            "telemetry_level":"turn","observed_cache_read":hits > 0,"observed_cache_write":false,
            "supports_idle_rollover":null,"policy_restricted":false,
            "supports_gateway_keepalive":false,"keepalive_capability_status":"unsupported",
        },
    })
}

/// One choice for one session, with the rights of every other change of it.
async fn choose(write: &Write) -> Result<Value, Value> {
    let input = &write.input;
    let wrong = |error| sessions::wrong(write, error);
    let session = text(input, "session_id").map_err(|error| write.refused(error))?;
    sessions::target(write, session)?;
    only_keys(input, &["session_id", "body"]).map_err(wrong)?;
    only_keys(&input["body"], &["enabled"]).map_err(wrong)?;
    let enabled = match input["body"].get("enabled") {
        Some(value @ (Value::Bool(_) | Value::Null)) => value,
        _ => return Err(wrong(argument("enabled must be true, false or null"))),
    };
    let asked = Ask {
        path: "/v1/cache/choice".into(),
        body: Some(json!({"session":session,"enabled":enabled})),
        reads: "",
        headers: Vec::new(),
    };
    Ok(page::change(write, asked).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_never_told_is_no_number() {
        let week = json!({"turns":4,"measured":3,"hits_known":2,"input":300,"output":30,"cached":120,"covered_input":200});
        let row = json!({"since_ms":5,"observed":{"at":900_000_000,"week":week}});
        let seen = account_view("a", "codex", "7d", &row, 0);
        assert_eq!(seen["totals"]["cached_input_share"], 0.6);
        assert_eq!(seen["totals"]["uncached_input_tokens"], 80);
        assert_eq!(seen["coverage"]["cache_coverage_ratio"], 0.5);
        assert_eq!(
            (&seen["from_ms"], &seen["to_ms"]),
            (&json!(295_200_000), &json!(900_000_000))
        );
        let none = account_view("a", "codex", "24h", &Value::Null, 7);
        assert_eq!(none["totals"]["total_turns"], 0);
        assert_eq!(none["to_ms"], 7);
        for key in ["cached_read_tokens", "cached_input_share", "output_tokens"] {
            assert!(none["totals"][key].is_null(), "{key} {none}");
        }
        // More hits than input is no share.
        let odd =
            json!({"observed":{"day":{"turns":1,"hits_known":1,"cached":9,"covered_input":3}}});
        let odd = account_view("a", "codex", "24h", &odd, 7);
        assert!(odd["totals"]["cached_input_share"].is_null(), "{odd}");
    }
}

//! Reads of the page in the name of the owner of the caller, as the old
//! service answered these names. Its routes decide on rights and hide the same.
use super::{
    Door, Operation, Write,
    errors::{Error, argument},
};
use serde_json::{Value, json};
pub(super) use service_core::host::pages::Ask;
use std::pin::Pin;

pub(super) type Answer = Pin<Box<dyn Future<Output = Result<Value, Error>> + Send>>;
pub(super) type Read = fn(Door, Value) -> Answer;

pub(super) const fn read(name: &'static str, input: &'static str) -> Operation {
    Operation {
        name,
        write: false,
        input,
    }
}

/// The signed-in person whose session this is. Nobody else has a page.
pub(super) fn owner(door: &Door) -> Result<String, Error> {
    let caller = &door.binding.launch.session_id;
    let owner = door.root.person(caller).map_err(|_| "permission_denied")?;
    if owner != door.sources.owner {
        return Err("permission_denied".into());
    }
    Ok(owner)
}

pub(super) async fn ask(
    door: &Door,
    path: &str,
    body: Option<Value>,
    reads: &'static str,
) -> Result<Value, Error> {
    let asked = Ask {
        path: path.to_owned(),
        body,
        reads,
        headers: Vec::new(),
    };
    with(door, asked).await
}

pub(super) async fn with(door: &Door, asked: Ask) -> Result<Value, Error> {
    let owner = owner(door)?;
    let peers = door.peers.upgrade().ok_or("unavailable")?;
    let (status, value) = peers.page(&owner, asked).await.map_err(|_| "unavailable")?;
    match status.as_u16() {
        200..=299 => Ok(value),
        400 | 422 => Err(match said(&value) {
            Some(text) => argument(text),
            None => "invalid_argument".into(),
        }),
        401 | 403 => Err("permission_denied".into()),
        404 | 410 => Err("not_found".into()),
        409 => Err(Error {
            code: "conflict".into(),
            detail: said(&value).map(Into::into),
        }),
        _ => Err("unavailable".into()),
    }
}

pub(super) async fn get(door: &Door, path: &str) -> Result<Value, Error> {
    ask(door, path, None, "").await
}

/// A change through a route of the page. The receipt is open until the route
/// has answered, and stays so if nobody knows what became of it.
pub(super) async fn change(write: &Write, asked: Ask) -> Value {
    changes(write, vec![(String::new(), asked)]).await
}

/// The same for several under one receipt, each with its name. It is accepted
/// if one of them was, and the receipt tells what each answered.
pub(super) async fn changes(write: &Write, asked: Vec<(String, Ask)>) -> Value {
    let owner = match owner(&write.door) {
        Ok(owner) => owner,
        Err(error) => return write.refused(error),
    };
    let Some(peers) = write.door.peers.upgrade() else {
        return write.refused("unavailable".into());
    };
    let root = &write.door.root;
    let mut order = write.order(json!({}));
    order.plain = true;
    if let Err(error) = root.begin(&order) {
        return write.settled(Some(error));
    }
    let mut all = Vec::new();
    for (name, asked) in asked {
        let mut one = said_of(
            peers
                .page(&owner, asked)
                .await
                .map(|(status, value)| (status.as_u16(), value)),
        );
        one["name"] = json!(name);
        all.push(one);
    }
    let has = |status: &str| all.iter().any(|one| one["status"] == status);
    let status = ["unknown", "accepted"].into_iter().find(|s| has(s));
    let receipt = &mut order.receipt;
    if let [one] = all.as_mut_slice() {
        for key in ["http_status", "result"] {
            if !one[key].is_null() {
                receipt[key] = one[key].take();
            }
        }
    } else {
        receipt["result"] = json!(all);
    }
    receipt["status"] = json!(status.unwrap_or("rejected"));
    if receipt["status"] == "unknown" {
        receipt["outcome"] = json!("unknown");
    }
    write.settled(root.conclude(&order).err())
}

fn said_of(answer: anyhow::Result<(u16, Value)>) -> Value {
    let Ok((status, value)) = answer else {
        return json!({"status":"unknown"});
    };
    let mut one = json!({"http_status":status,"status":match status {
        200..=299 => "accepted",
        // The Machine was asked and did not confirm it.
        409 if matches!(
            value["error"]["code"].as_str(),
            Some("browser_command_failed" | "browser_open_failed")
        ) =>
        {
            "unknown"
        }
        // No route changes anything before it says another one of these.
        400..=499 => "rejected",
        _ => "unknown",
    }});
    if !value.is_null() && value != "" {
        one["result"] = value;
    }
    one
}

/// The reason in an answer of the page.
pub(super) fn said(value: &Value) -> Option<&str> {
    value
        .as_str()
        .or_else(|| {
            ["reason", "error", "rule"]
                .iter()
                .find_map(|k| value[*k].as_str())
        })
        .filter(|text| !text.is_empty() && text.len() <= 1024)
}

/// Every session of the owner as in the list of the page.
pub(super) async fn sessions(door: &Door) -> Result<Vec<Value>, Error> {
    let mut all = Vec::new();
    let mut body = json!({"tag":"list"});
    loop {
        let mut page = ask(door, service_wire::PATH, Some(body), "update").await?;
        let Value::Array(rows) = page["sessions"].take() else {
            return Err("unavailable".into());
        };
        all.extend(rows);
        if page["next"].is_null() {
            return Ok(all);
        }
        body = json!({"tag":"list","after":page["next"]});
    }
}

pub(super) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |t| u64::try_from(t.as_millis()).unwrap_or(u64::MAX))
}

/// The optional `query` of an old read, with nothing but `allowed`.
pub(super) fn query(input: &Value, allowed: &[&str]) -> Result<Value, Error> {
    super::errors::only_keys(input, &["query"])?;
    match input.get("query") {
        None | Some(Value::Null) => Ok(json!({})),
        Some(query) => {
            super::errors::only_keys(query, allowed)?;
            Ok(query.clone())
        }
    }
}

pub(super) struct Span {
    pub(super) from: u64,
    pub(super) to: u64,
    pub(super) window: Value,
}

/// `window` or both of `from_ms` and `to_ms`, within `least..=most` minutes.
pub(super) fn span(q: &Value, usual: &str, least: u64, most: u64) -> Result<Span, Error> {
    const MINUTE: u64 = 60_000;
    let now = now();
    let (from, to) = (q.get("from_ms"), q.get("to_ms"));
    if from.is_some() || to.is_some() {
        let (Some(from), Some(to)) = (from.and_then(Value::as_u64), to.and_then(Value::as_u64))
        else {
            return Err(argument("a time range needs both from_ms and to_ms"));
        };
        if q.get("window").is_some()
            || to <= from
            || to > now.saturating_add(5 * MINUTE)
            || to - from > most * MINUTE
        {
            return Err(argument("invalid time range"));
        }
        return Ok(Span {
            from,
            to,
            window: Value::Null,
        });
    }
    let text = match q.get("window") {
        None => usual,
        Some(text) => text
            .as_str()
            .ok_or_else(|| argument("window must be a string"))?,
    };
    let minutes = text
        .split_at_checked(text.len().saturating_sub(1))
        .and_then(|(n, unit)| {
            let n: u64 = n.parse().ok()?;
            n.checked_mul(match unit {
                "m" => 1,
                "h" => 60,
                "d" => 1440,
                _ => return None,
            })
        })
        .filter(|n| (least..=most).contains(n))
        .ok_or_else(|| argument("window must be a number with m, h or d in the allowed range"))?;
    Ok(Span {
        from: now.saturating_sub(minutes * MINUTE),
        to: now,
        window: json!(text),
    })
}

/// A comma-separated filter of an old read. `None` takes everything.
pub(super) fn filter(q: &Value, key: &str, known: &[&str]) -> Result<Option<Vec<String>>, Error> {
    let Some(raw) = q.get(key) else {
        return Ok(None);
    };
    let raw = raw
        .as_str()
        .ok_or_else(|| argument(format!("{key} must be a string")))?;
    if raw.is_empty() || raw == "all" {
        return Ok(None);
    }
    let all: Vec<_> = raw.split(',').map(str::to_owned).collect();
    let fits = |one: &String| {
        !one.is_empty() && one.len() <= 128 && (known.is_empty() || known.contains(&one.as_str()))
    };
    if all.len() > 16 || !all.iter().all(fits) {
        let choices = if known.is_empty() {
            "at most 16 names".into()
        } else {
            known.join(", ")
        };
        return Err(argument(format!("{key} accepts {choices}")));
    }
    Ok(Some(all))
}

pub(super) fn limit(q: &Value, usual: usize, most: usize) -> Result<usize, Error> {
    match q.get("limit") {
        None => Ok(usual),
        Some(n) => n
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| (1..=most).contains(n))
            .ok_or_else(|| argument(format!("limit must be 1 to {most}"))),
    }
}

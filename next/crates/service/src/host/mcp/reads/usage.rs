use super::*;
family!(
    "usage",
    ["usage.list", "usage.read"],
    |d: &Door| d.sources.usage,
    r#"
export type UsageAccount = {account:string;label:string;status:string;source:string|null;observed_at_ms:number|null;refresh:{last_attempt_at_ms:number;manual_refresh_after_ms:number;next_auto_refresh_at_ms:number;stale:boolean}|null;refreshing:boolean;error:string|null};
export type UsageQuery = {section?:"quota"|"account"|"activity";path?:string;offset?:number;limit?:number;describe?:boolean};
export type UsagePage = UsageAccount & {section:string;available:boolean;page:{path:string;kind:"object"|"array"|"value";describe:boolean;data:unknown;range:{offset:number;next:number|null;total:number}}};
export interface Cowboy {
  usage: { // Service account observations, visible to active product users; no collector is started
    list(q?:{after?:string;limit?:number}):Promise<{accounts:(UsageAccount & {sections:Record<"account"|"quota"|"activity",boolean>})[];next:string|null;next_refresh_at_ms:number;refresh_interval_ms:number}>;
    diagnostics(q?:Omit<UsageQuery,"section">):Promise<{page:UsagePage["page"]}>;
    read(account:string, q?:UsageQuery):Promise<UsagePage>;
  };
}
// list: account ID order, default20/max100. read: quota by default; Provider JSON stays intact.
// path is a JSON pointer. Object keys sort; arrays retain order. default50/max200 entries.
// Use page.range.next as offset; pages are live, not snapshots. describe:true gives key/type/size only.
// selection_too_large: describe:true then deeper path (32KiB/page).
// observed_at_ms/refresh: freshness; unavailable quota is unknown.
// rateLimits: usedPercent is USED; resetsAt epoch seconds; windowDurationMins minutes.
// Activity is not quota. Select paths before returning data."#
);
pub(in crate::host::mcp) const DIAGNOSTICS: Family = Family {
    operations: &["usage.diagnostics"],
    open: |d| (FAMILY.open)(d) && d.sources.resources,
    ..FAMILY
};
pub(in crate::host::mcp) const OFFERED: Topic = Topic {
    value: |d| {
        let mut data = (TOPIC.value)(d);
        if !(DIAGNOSTICS.open)(d) {
            data["types"] = json!(
                data["types"]
                    .as_str()
                    .unwrap_or_default()
                    .lines()
                    .filter(|l| !l.contains("diagnostics("))
                    .collect::<Vec<_>>()
                    .join("\n")
                    + "\n"
            );
        }
        data
    },
    ..TOPIC
};
fn observation(r: &Reader, id: &str) -> Result<(Value, Value, Value), String> {
    let a = r.door.sources.accounts.get(id).ok_or("not_found")?;
    let generation = a
        .login
        .as_ref()
        .and_then(std::sync::Weak::upgrade)
        .and_then(|l| l.current())
        .filter(|_| a.enabled);
    let mut quota = Value::Null;
    let mut activity = Value::Null;
    if let Some(g) = generation {
        quota = json!(crate::join::quota::latest(r.tx, id, g).map_err(|_| "unavailable")?);
        let text: Option<String> =
            r.tx.query_row(
                "SELECT reading FROM settings_turn WHERE scope=? AND generation=?",
                (id, g),
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| "unavailable")?;
        if let Some(text) = text {
            activity = json!(
                serde_json::from_str::<crate::account_contract::TurnReading>(&text)
                    .map_err(|_| "unavailable")?
            );
        }
    }
    let at = quota["read_ms"].as_u64().max(activity["read_ms"].as_u64());
    let usage = limits(&a.provider, &quota);
    let header = json!({"account":id,"label":r.label(id),"status":if at.is_some(){"available"}else{"unavailable"},
 "source":usage["source"],"observed_at_ms":at.filter(|n|*n>0),"refresh":null,"refreshing":false,"error":null});
    Ok((header, usage["rate_limits"].clone(), activity))
}

fn read(r: &Reader, op: &str, args: &Value) -> Read {
    if op == "usage.diagnostics" {
        only_keys(args, &["path", "offset", "limit", "chars", "describe"])?;
        let machines = r
            .machines
            .iter()
            .map(|m| {
                let id = m["id"].as_str().unwrap_or_default();
                json!({"id":id,"name":r.door.sources.machine_name(m),"status":m["status"]})
            })
            .collect::<Vec<_>>();
        let mut providers = json!({});
        for (id, account) in &r.door.sources.accounts {
            let (_, ready, _) = super::accounts::state(&r.door.sources, id, account);
            // Quota collection follows the worker, with no pinned executor.
            providers[id] = json!({"machine_id":null,"selected_machine_id":null,"status":if ready{"automatic"}else{"unavailable"},"detail":null});
        }
        return Ok(
            json!({"page":json_reads::select(&json!({"providers":providers,"machines":machines}),args)?}),
        );
    }
    if op == "usage.list" {
        only_keys(args, &["after", "limit"])?;
        let limit = page_limit(args, 20, 100)?;
        let after = after_id(args)?;
        let mut ids = r
            .door
            .sources
            .accounts
            .keys()
            .filter(|id| after.is_none_or(|a| id.as_str() > a));
        let mut accounts = vec![];
        for id in ids.by_ref().take(limit) {
            let (mut header, quota, activity) = observation(r, id)?;
            header["sections"] =
                json!({"account":false,"quota":!quota.is_null(),"activity":!activity.is_null()});
            accounts.push(header);
        }
        let next = ids
            .next()
            .and_then(|_| accounts.last())
            .map(|a| &a["account"]);
        return Ok(
            json!({"accounts":accounts,"next":next,"next_refresh_at_ms":0,"refresh_interval_ms":0}),
        );
    }
    only_keys(
        args,
        &["account", "section", "path", "offset", "limit", "describe"],
    )?;
    let account = arg_str(args, "account")?;
    let (mut value, quota, activity) = observation(r, account)?;
    let section = match args.get("section") {
        None | Some(Value::Null) => "quota",
        Some(Value::String(s)) if matches!(s.as_str(), "quota" | "account" | "activity") => s,
        _ => return Err("invalid_argument: section must be quota, account or activity".into()),
    };
    let data = match section {
        "quota" => &quota,
        "activity" => &activity,
        _ => &Value::Null,
    };
    value["section"] = json!(section);
    value["available"] = json!(!data.is_null());
    value["page"] = json_reads::page(Some(data), args)?;
    Ok(value)
}

// The same projection as next/gui/quota.ts. Never return collector payloads.
pub(super) fn limits(provider: &str, q: &Value) -> Value {
    fn window(m: &Value, minutes: Option<u64>) -> Value {
        let mut v = json!({"usedPercent":m["used"]});
        if let Some(reset) = m["reset"].as_u64() {
            v["resetsAt"] = json!(reset);
        }
        if let Some(n) = minutes {
            v["windowDurationMins"] = json!(n);
        }
        v
    }
    if provider == "antigravity" {
        let Some(items) = q["limits"].as_array().filter(|items| !items.is_empty()) else {
            return Value::Null;
        };
        let mut map = serde_json::Map::new();
        for l in items {
            if let Some(id) = l["id"].as_str() {
                map.insert(
                    id.into(),
                    json!({"limitName":l["name"],"primary":window(l,l["minutes"].as_u64())}),
                );
            }
        }
        return json!({"provider":provider,"status":"available","source":"machine","observed_at_ms":q["read_ms"],"rate_limits":{"rateLimitsByLimitId":map}});
    }
    if provider != "codex" || (q["short"].is_null() && q["week"].is_null()) {
        return Value::Null;
    }
    let mut rates = json!({});
    for (k, key, mins) in [("short", "primary", 300), ("week", "secondary", 10080)] {
        if q[k].is_object() {
            rates[key] = window(&q[k], Some(mins));
        }
    }
    json!({"provider":"openai","status":"available","source":"worker","observed_at_ms":q["read_ms"],"rate_limits":{"rateLimits":rates}})
}

#[test]
fn windows_match_the_page() {
    assert_eq!(
        limits("codex", &json!({"week":{"used":10},"read_ms":14}))["rate_limits"],
        json!({"rateLimits":{"secondary":{"usedPercent":10,"windowDurationMins":10080}}})
    );
    assert_eq!(
        limits(
            "antigravity",
            &json!({"limits":[{"id":"k","name":"A","used":3,"reset":1798550000,"minutes":300}]})
        )["rate_limits"],
        json!({"rateLimitsByLimitId":{"k":{"limitName":"A","primary":{"usedPercent":3,"resetsAt":1798550000,"windowDurationMins":300}}}})
    );
}

#[test]
fn diagnostics_are_paged_without_machine_details() -> anyhow::Result<()> {
    let (_dir, d) = super::super::sessions::tests::fixture_of("mine")?;
    d.root.journal().read_with(|tx| {
        let reader = Reader {
            door: &d,
            owner: "me",
            tx,
            machines: vec![json!({"id":"m","name":"desk","status":"online","health":"private"})],
        };
        let page = read(
            &reader,
            "usage.diagnostics",
            &json!({"path":"/machines","limit":1}),
        )
        .unwrap();
        assert_eq!(page["page"]["data"][0]["name"], "desk", "{page}");
        assert!(!page.to_string().contains("private"));
        Ok(())
    })
}

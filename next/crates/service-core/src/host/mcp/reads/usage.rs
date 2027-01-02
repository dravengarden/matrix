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
// Activity is not quota. Latest worker report plus /windows/{today,day,week,month}
// when measured. UTC today, rolling 24h/7d/30d for this placement and sign-in.
// measured and hits_known count turns with token and cache readings. Not lifetime totals."#
);
pub const DIAGNOSTICS: Family = Family {
    operations: &["usage.diagnostics"],
    open: |d| (FAMILY.open)(d) && d.sources.resources,
    ..FAMILY
};
pub const OFFERED: Topic = Topic {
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
use crate::account_contract::QuotaRefresh;
pub(super) type Schedules = std::collections::BTreeMap<String, QuotaRefresh>;
// Take the same bounded snapshot as the page before the authorized read.
// Quotas::state takes the ledger lock. It never asks a provider.
pub(super) fn schedules(s: &Sources, q: &Ask) -> Schedules {
    let mut out = Schedules::new();
    let Some(quotas) = s.quotas.as_ref().and_then(std::sync::Weak::upgrade) else {
        return out;
    };
    let args = &q.arguments;
    let mut add = |id: &str| {
        if s.accounts.contains_key(id)
            && let Ok(Some(state)) = quotas.state(id)
        {
            out.insert(id.to_owned(), state);
        }
    };
    match q.action.as_str() {
        "usage.list" => {
            if let (Ok(after), Ok(limit)) = (after_id(args), page_limit(args, 20, 100)) {
                for id in s
                    .accounts
                    .keys()
                    .filter(|id| after.is_none_or(|a| id.as_str() > a))
                    .take(limit)
                {
                    add(id);
                }
            }
        }
        "usage.read" => {
            if let Some(id) = args["account"].as_str() {
                add(id);
            }
        }
        "calls.capabilities" => {
            for id in s.accounts.keys() {
                add(id);
            }
        }
        "accounts.usage" => {
            if let Some(id) = args["account_id"].as_str() {
                add(id);
            }
        }
        _ => {}
    }
    out
}
pub(super) fn schedule(state: &QuotaRefresh) -> Value {
    json!({"last_attempt_at_ms":state.last_ms,"manual_refresh_after_ms":state.next_ms,"next_auto_refresh_at_ms":state.next_ms,"stale":state.failed.is_some()})
}

fn observation(r: &Reader, id: &str, section: &str) -> Result<(Value, Value, Value), String> {
    let a = r.door.sources.accounts.get(id).ok_or("not_found")?;
    let login = a.login.as_ref().and_then(std::sync::Weak::upgrade);
    let login = login.filter(|_| a.enabled);
    let numbers = (
        login.as_ref().and_then(|l| l.usage_login()),
        login.as_ref().and_then(|l| l.activity_login()),
    );
    let (mut header, quota, activity) =
        observed(r.tx, id, r.label(id), &a.provider, numbers, section)?;
    if (numbers.0.is_some() || numbers.1.is_some())
        && let Some(state) = r.refresh.get(id)
    {
        header["refresh"] = schedule(state);
        header["refreshing"] = json!(state.busy);
        header["error"] = json!(state.failed);
    }
    Ok((header, quota, activity))
}

fn observed(
    tx: &Transaction<'_>,
    id: &str,
    label: &str,
    provider: &str,
    (quota_login, activity_login): (Option<u64>, Option<u64>),
    section: &str,
) -> Result<(Value, Value, Value), String> {
    let mut quota = Value::Null;
    let mut activity = Value::Null;
    if let Some(g) = quota_login {
        quota = json!(crate::join::quota::latest(tx, id, g).map_err(|_| "unavailable")?);
    }
    if let Some(g) = activity_login {
        let text: Option<String> = tx
            .query_row(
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
        // TurnEnded can omit token counts entirely. The time and count are
        // still observations. Never attach an earlier turn's tokens to them.
        if matches!(section, "list" | "activity") {
            let now = crate::host::now();
            if activity.is_null()
                && let Some(at) =
                    crate::join::usage_totals::latest(tx, id, g, now).map_err(|_| "unavailable")?
            {
                activity = json!({"read_ms":at});
            }
            if section == "activity" && !activity.is_null() {
                let windows = crate::join::usage_totals::windows(tx, id, g, now)
                    .map_err(|_| "unavailable")?;
                if windows.month.turns > 0 {
                    activity["windows"] = json!(windows);
                }
            }
        }
    }
    // A turn can arrive hours after the quota reading. Neither reading
    // supplies the timestamp of the other or of an absent account profile.
    let usage = limits(provider, &quota);
    let activity_only = section == "activity" || (section == "list" && usage.is_null());
    let at = match section {
        "account" => None,
        _ if activity_only => activity["read_ms"].as_u64(),
        _ => usage["observed_at_ms"].as_u64(),
    };
    let source = if activity_only && at.is_some() {
        json!("worker")
    } else if at.is_some() {
        usage["source"].clone()
    } else {
        Value::Null
    };
    let header = json!({"account":id,"label":label,"status":if at.is_some(){"available"}else{"unavailable"},
 "source":source,"observed_at_ms":at.filter(|n|*n>0),"refresh":null,"refreshing":false,"error":null});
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
            let (ready, _) = super::accounts::state(account);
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
            let (mut header, quota, activity) = observation(r, id, "list")?;
            header["sections"] =
                json!({"account":false,"quota":!quota.is_null(),"activity":!activity.is_null()});
            accounts.push(header);
        }
        let next = ids
            .next()
            .and_then(|_| accounts.last())
            .map(|a| &a["account"]);
        let due = accounts
            .iter()
            .filter_map(|a| a["refresh"]["next_auto_refresh_at_ms"].as_u64())
            .min()
            .unwrap_or_default();
        let interval = if r.door.sources.quotas.is_some() {
            crate::join::quota::INTERVAL
        } else {
            0
        };
        return Ok(
            json!({"accounts":accounts,"next":next,"next_refresh_at_ms":due,"refresh_interval_ms":interval}),
        );
    }
    only_keys(
        args,
        &["account", "section", "path", "offset", "limit", "describe"],
    )?;
    let account = arg_str(args, "account")?;
    let section = match args.get("section") {
        None | Some(Value::Null) => "quota",
        Some(Value::String(s)) if matches!(s.as_str(), "quota" | "account" | "activity") => s,
        _ => return Err("invalid_argument: section must be quota, account or activity".into()),
    };
    let (mut value, quota, activity) = observation(r, account, section)?;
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
        schedule(&QuotaRefresh {
            last_ms: 30,
            next_ms: 300030,
            busy: false,
            failed: Some("no_reading".into())
        }),
        json!({"last_attempt_at_ms":30,"manual_refresh_after_ms":300030,"next_auto_refresh_at_ms":300030,"stale":true})
    );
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
            given: Default::default(),
            refresh: Default::default(),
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

#[test]
fn a_new_turn_cannot_make_old_quota_look_fresh() -> anyhow::Result<()> {
    let (_dir, d) = super::super::sessions::tests::fixture_of("mine")?;
    d.root.journal().write_with(|tx| {
        tx.execute_batch(r#"
          INSERT INTO settings_quota(scope,generation,at,reading) VALUES('a',3,10,'{"read_ms":10,"week":{"used":15}}');
          INSERT INTO settings_turn VALUES('a',3,'{"read_ms":20,"total":88,"context_size":500}');
        "#)?;
        for (scope, generation) in [("a", 3), ("a", 2), ("b", 3)] {
            tx.execute("INSERT INTO settings_observed VALUES(?,?,?,10,2,4)", (scope, generation, crate::host::now()))?;
        }
        let report = |g, section| observed(tx, "a", "Personal", "codex", (g, g), section).unwrap();
        let (header, _, latest) = report(Some(3), "list");
        assert_eq!(header["observed_at_ms"], 10);
        assert!(latest.get("windows").is_none());
        let (header, _, activity) = report(Some(3), "activity");
        assert_eq!(header["observed_at_ms"], 20);
        assert_eq!(activity["context_size"], 500);
        assert_eq!(activity["windows"]["month"]["turns"], 1);
        assert_eq!(activity["windows"]["month"]["cached"], 4);
        assert!(report(None, "activity").2.is_null());
        assert!(report(Some(4), "activity").2.is_null());
        let at=crate::host::now();
        tx.execute("INSERT INTO settings_observed VALUES('a',4,?,NULL,NULL,NULL)", [at])?;
        let (only,_,turns)=report(Some(4),"activity");
        assert_eq!(only["observed_at_ms"],at);
        assert_eq!(turns["windows"]["month"]["turns"],1);
        assert_eq!(turns["windows"]["month"]["measured"],0);
        assert!(turns.get("total").is_none());
        let (list,_,brief)=report(Some(4),"list");
        assert_eq!(list["observed_at_ms"],at);
        assert!(brief.get("windows").is_none());
        assert!(report(Some(4),"quota").0["observed_at_ms"].is_null());
        // A shared Codex sign-in was refreshed: its quota keeps the number of
        // the sign-in, its turns have that of the session.
        let (header,quota,_)=observed(tx,"a","Personal","codex",(Some(3),Some(4)),"quota").unwrap();
        assert_eq!(header["observed_at_ms"],10);
        assert_eq!(quota["rateLimits"]["secondary"]["usedPercent"],15);
        Ok(())
    })
}

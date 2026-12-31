//! Catalog metadata only. Never copy instructions, routes' overlays or credentials.
use super::*;
use crate::join::{profiles, skills};

pub(super) fn collect(h: &Reader<'_>, kinds: &BTreeSet<&str>) -> Result<Vec<Value>> {
    let sources = &h.door.sources;
    let mut rows = Vec::new();
    if kinds.contains("service") {
        rows.push(card(
            "service",
            "controller",
            "Matrix",
            "ok",
            json!({"active":true}),
            vec![],
        ));
    }
    if kinds.contains("provider") {
        let mut providers = BTreeMap::<&str, Vec<String>>::new();
        for (id, a) in &sources.accounts {
            providers
                .entry(&a.provider)
                .or_default()
                .push(format!("account:{id}"));
        }
        for (id, links) in providers {
            if safe(id) {
                rows.push(card(
                    "provider",
                    id,
                    id,
                    "ok",
                    json!({"provider_key":id}),
                    links,
                ));
            }
        }
    }
    if kinds.contains("mcp_server") {
        // This request came through Matrix's built-in MCP gateway. There is
        // no separate registry of external servers in this service.
        rows.push(card(
            "mcp_server",
            "matrix",
            "Matrix",
            "ok",
            json!({"bindings":0}),
            vec![],
        ));
    }
    if kinds.contains("agent") || kinds.contains("runtime") {
        let mut runtimes = BTreeMap::<String, bool>::new();
        let profiles = h.read(|tx| profiles::list(tx, &h.owner))?;
        if profiles.len() > 300 {
            return Err(EXPENSIVE);
        }
        for p in profiles {
            let p = json!(p);
            let id = p["id"].as_str().ok_or(UNAVAILABLE)?;
            let account = p["account_id"].as_str().ok_or(UNAVAILABLE)?;
            let usable = p["archived"] == false
                && sources.accounts.get(account).is_some_and(|a| {
                    a.provider == p["runtime"] && reads::accounts::state(sources, account, a).2
                });
            let runtime = p["runtime"].as_str().ok_or(UNAVAILABLE)?;
            if !safe(runtime) || !safe(id) {
                continue;
            }
            *runtimes.entry(runtime.to_owned()).or_default() |= usable;
            if !kinds.contains("agent") {
                continue;
            }
            let mut links = vec![format!("runtime:{runtime}")];
            if sources.accounts.contains_key(account) {
                links.push(format!("account:{account}"));
            }
            rows.push(card(
                "agent",
                id,
                p["name"].as_str().unwrap_or(id),
                state(usable),
                json!({"revision":p["revision"],"runtime":runtime,"backend":p["backend"],"usable":usable}),
                links,
            ));
        }
        if kinds.contains("runtime") {
            for (runtime, available) in runtimes {
                rows.push(card(
                    "runtime",
                    &runtime,
                    &runtime,
                    state(available),
                    json!({"available":available}),
                    vec![],
                ));
            }
        }
    }
    if kinds.contains("skill") {
        let revision = h.read(|tx| Ok(skills::read(tx, &h.owner)?.0))?;
        for skill in skills::directory() {
            rows.push(card(
                "skill",
                &skill.id,
                &skill.id,
                "ok",
                json!({"revision":revision,"bindings":0}),
                vec![],
            ));
        }
    }
    if kinds.contains("route") {
        let routes=h.read(|tx|{
            if !tx.table_exists(None,"service_agent_routes")? {return Ok(vec![]);}
            let mut stmt=tx.prepare("SELECT id,agent_ids FROM service_agent_routes WHERE owner=? AND schema_version=1 ORDER BY id LIMIT 301")?;
            Ok(stmt.query_map([&h.owner],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        for (id, ids) in routes {
            let ids: Vec<String> = serde_json::from_str(&ids).map_err(refusal(UNAVAILABLE))?;
            if safe(&id) {
                rows.push(card(
                    "route",
                    &id,
                    &id,
                    "ok",
                    json!({"candidates":ids.len()}),
                    ids.iter().map(|id| format!("agent:{id}")).collect(),
                ));
            }
        }
    }
    if rows.len() > 300 {
        return Err(EXPENSIVE);
    }
    Ok(rows)
}

//! Catalog metadata only. Never copy instructions, routes' overlays or credentials.
use super::*;
use crate::join::{profiles, skills};

pub(super) fn collect(h: &Reader<'_>, kinds: &BTreeSet<&str>) -> Result<Vec<Value>> {
    let sources = &h.door.sources;
    collect_with(h, kinds, |account, runtime| {
        sources
            .accounts
            .get(account)
            .is_some_and(|a| a.provider == runtime && reads::accounts::state(sources, account, a).2)
    })
}

fn collect_with(
    h: &Reader<'_>,
    kinds: &BTreeSet<&str>,
    ready: impl Fn(&str, &str) -> bool,
) -> Result<Vec<Value>> {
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
            let runtime = p["runtime"].as_str().ok_or(UNAVAILABLE)?;
            let usable = p["archived"] == false
                && !h.door.root.person_only_account(runtime)
                && ready(account, runtime);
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

#[test]
fn a_ready_person_only_account_is_not_available_to_agents() -> anyhow::Result<()> {
    let (_dir, door) = sessions::tests::fixture_of("mine")?;
    let reader = Reader {
        door: &door,
        owner: "me".into(),
    };
    let accounts = [
        ("codex".into(), "one".into()),
        ("grok".into(), "two".into()),
    ]
    .into();
    door.root
        .journal()
        .write_with(|tx| profiles::seed(tx, "me", &accounts))?;
    let rows = collect_with(&reader, &["runtime", "agent"].into(), |id, runtime| {
        accounts.contains(&(runtime.to_owned(), id.to_owned()))
    })
    .map_err(anyhow::Error::msg)?;
    assert_eq!(rows.len(), 4);
    for (runtime, available) in [("codex", true), ("grok", false)] {
        let name = format!("runtime:{runtime}");
        let card = rows.iter().find(|row| row["ref"] == name).unwrap();
        assert_eq!(card["facts"]["available"], available, "{card}");
        assert_eq!(card["state"], state(available));
        let profile = rows
            .iter()
            .find(|row| row["facts"]["runtime"] == runtime)
            .unwrap();
        assert_eq!(profile["facts"]["usable"], available, "{profile}");
        assert_eq!(profile["state"], state(available));
    }
    Ok(())
}

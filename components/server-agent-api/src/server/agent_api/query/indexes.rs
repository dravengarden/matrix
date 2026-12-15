//! Bounded, owner-filtered source indexes. Find never needs a `SessionInfo`,
//! call Record (including its result), or resolved Route to count or refine.
use super::{eval::Snapshot, *};
const UNAVAILABLE: &str = "source_unavailable";
fn bounded<T>(rows: Vec<T>) -> Result<Vec<T>> {
    if rows.len() > 4096 {
        Err(EXPENSIVE)
    } else {
        Ok(rows)
    }
}
pub(super) fn agent_keys(p: &Plan, rows: Vec<(String, String, bool)>) -> Result<Vec<String>> {
    let mut index = Snapshot::default();
    // Diff matches the union of both sources in eval::execute. A mutable
    // field on the opposite side may be the only match for this reference.
    let predicate = if p.q.get("diff").is_some() {
        &Value::Null
    } else if p.kind.name == "agent" {
        &p.q["where"]
    } else if p.q["expand"].get("agent").is_some() {
        &Value::Null
    } else {
        &p.q["where"]["link"]["where"]
    };
    let mut fields = json!({});
    for key in ["name", "kind", "ref"] {
        if let Some(value) = predicate.get(key) {
            fields[key] = value.clone();
        }
    }
    // Runtime availability is computed across the whole owner catalog.
    if p.cost.kinds.contains("runtime") {
        fields = json!({});
    }
    for (id, name, archived) in bounded(rows)? {
        if !p.cost.kinds.contains("runtime") && predicate["state"] == "archived" && !archived {
            continue;
        }
        let name = if adapters::safe(&name) {
            &name
        } else {
            "[redacted]"
        };
        index.insert(json!({"ref":format!("agent:{id}"),"kind":"agent","name":name,"state":"","rev":"","summary":""}));
    }
    Ok(index
        .matching("agent", &fields)
        .into_iter()
        .map(|s| s[6..].to_owned())
        .collect())
}
pub(super) async fn find(h: &Reader<'_>, p: &Plan, s: &mut Snapshot) -> Result<()> {
    let owner = h.owner;
    let db = h.state.store.as_ref().ok_or(UNAVAILABLE)?;
    match p.kind.name {
        "session" => {
            for (id, runtime, machine, paused) in bounded(h.state.hub.card_session_index(owner))? {
                let state = if paused { "degraded" } else { "ok" };
                let links = vec![format!("machine:{machine}"), format!("runtime:{runtime}")];
                insert(s, "session", &id, state, &runtime, links, None)
            }
        }
        "call" => {
            for (id, runtime) in bounded(
                db.card_call_index(&h.session()?.id)
                    .await
                    .map_err(refusal(UNAVAILABLE))?,
            )? {
                insert(
                    s,
                    "call",
                    &id,
                    "ok",
                    &runtime,
                    vec![format!("session:{}", h.session()?.id)],
                    None,
                )
            }
        }
        "route" => {
            for (id, members) in &p.inputs.routes {
                insert(
                    s,
                    "route",
                    id,
                    "ok",
                    "",
                    members.iter().map(|a| format!("agent:{a}")).collect(),
                    Some(members),
                )
            }
        }
        _ => {}
    }
    Ok(())
}
fn insert(
    s: &mut Snapshot,
    k: &str,
    id: &str,
    state: &str,
    runtime: &str,
    links: Vec<String>,
    members: Option<&[String]>,
) {
    let r = format!("{k}:{id}");
    let runtime = adapters::safe(runtime).then_some(runtime);
    let rev = if let Some(ids) = members {
        adapters::short(&json!(ids))
    } else {
        adapters::short(&json!([r, id, null, runtime, null, null, null]))
    };
    s.insert(json!({"ref":r,"kind":k,"state":state,"name":id,"rev":rev,"summary":format!("{k} {state}"),"links":links}));
}
pub(super) async fn routes(
    h: &Reader<'_>,
    owner: &str,
    inputs: &mut admission::Inputs,
) -> Result<()> {
    let db = h.state.store.as_ref().ok_or(UNAVAILABLE)?;
    for (id, raw) in bounded(
        db.card_route_index(owner)
            .await
            .map_err(refusal(UNAVAILABLE))?,
    )? {
        if !adapters::safe(&id) {
            continue;
        }
        let members: Vec<String> = serde_json::from_str(&raw).map_err(refusal(UNAVAILABLE))?;
        if members.len() > 16 {
            return Err(EXPENSIVE);
        }
        inputs.routes.insert(id, members);
    }
    Ok(())
}

// A root predicate can narrow the reverse Route index before resolving
// any member. The existential predicate itself still runs over admitted
// Agents so a missing or hidden target cannot produce a match.
pub(super) fn route_keys(p: &Plan, inputs: &mut admission::Inputs) {
    if let Some(ids) = p.direct("route") {
        inputs.routes.retain(|id, _| ids.contains(id));
        return;
    }
    if p.q.get("diff").is_some() {
        return;
    }
    let mut where_clause = p.q["where"].clone();
    if let Some(obj) = where_clause.as_object_mut() {
        obj.remove("link");
    }
    let mut index = Snapshot::default();
    for (id, members) in &inputs.routes {
        insert(&mut index, "route", id, "ok", "", vec![], Some(members));
    }
    let selected = index.matching("route", &where_clause);
    inputs
        .routes
        .retain(|id, _| selected.contains(&format!("route:{id}")));
}

// Find is covered by these L0 columns. eval::execute pages the matching
// references before projecting items, so no L1 Agent read is necessary.
pub(super) fn agent_rows(
    s: &mut Snapshot,
    rows: &[Value],
    staged: Option<&crate::session_context::StagedAgent>,
    with_runtime: bool,
) -> Result<()> {
    let mut runtimes = BTreeMap::new();
    for row in rows {
        let id = row["id"].as_str().ok_or(UNAVAILABLE)?;
        let name = row["name"].as_str().ok_or(UNAVAILABLE)?;
        let name = if adapters::safe(name) {
            name
        } else {
            "[redacted]"
        };
        let runtime = row["runtime"].as_str().ok_or(UNAVAILABLE)?;
        let usable = row["usable"] == true;
        let state = if row["archived"] == true {
            "archived"
        } else if usable {
            "ok"
        } else {
            "blocked"
        };
        let mut summary = format!("agent {state}");
        if let Some(stage) = staged.filter(|a| usable && a.id == id) {
            summary = if stage.overrides.as_object().is_some_and(|v| !v.is_empty()) {
                "agent runtime override"
            } else {
                "agent pending activation"
            }
            .to_owned();
        }
        let mut links = vec![format!("runtime:{runtime}")];
        if let Some(account) = row["account_id"].as_str() {
            links.push(format!("account:{account}"));
        }
        links.retain(|r| adapters::safe(r));
        s.insert(json!({"ref":format!("agent:{id}"),"kind":"agent","name":name,"state":state,"summary":summary,"rev":adapters::short(&row["definition"]),"links":links}));
        if with_runtime {
            *runtimes.entry(runtime).or_insert(false) |= usable;
        }
    }
    for (runtime, available) in runtimes {
        s.insert(adapters::card(
            "runtime",
            runtime,
            runtime,
            if available { "ok" } else { "blocked" },
            json!({"available":available}),
            vec![],
        ));
    }
    Ok(())
}

/// Only public labels, immutable revision numbers and current owner bindings
/// cross the Card boundary. No transport settings or policy payloads.
pub(super) async fn resources(
    h: &Reader<'_>,
    kind: &str,
    inputs: &mut admission::Inputs,
) -> Result<usize> {
    use crate::store::policy_profiles::registry::Resource;
    let db = h.state.store.as_ref().ok_or(UNAVAILABLE)?;
    if kind == "automation" {
        let rows = bounded(
            db.card_automations(h.owner)
                .await
                .map_err(refusal(UNAVAILABLE))?,
        )?;
        let count = rows.len();
        for (id, title, status, active, pending) in rows {
            let mut v = adapters::card(
                kind,
                &id,
                &title,
                match status.as_str() {
                    "active" => "ok",
                    "archived" => "archived",
                    _ => "blocked",
                },
                json!({"status":status,"active_revision":active,"pending_revision":pending,"approval_pending":pending.is_some()}),
                vec![],
            );
            v["rev"] = json!(adapters::short(&json!([id, active, pending])));
            inputs.resources.push(v);
        }
        return Ok(count);
    }
    let links = db
        .card_bindings(h.owner, kind)
        .await
        .map_err(refusal(UNAVAILABLE))?;
    let rows = bounded(
        db.resource_index(h.owner, Some(kind))
            .await
            .map_err(refusal(UNAVAILABLE))?,
    )?;
    let count = links.len() + rows.len();
    if count > 300 {
        return Err(EXPENSIVE);
    }
    for row in rows {
        let pin = row.selection;
        let name = match (kind, row.definition) {
            ("skill", Resource::Skill(s)) => s.catalog_id,
            ("mcp_server", Resource::Mcp(s)) => s.name,
            ("policy_profile", Resource::Profile(_)) => pin.id.clone(),
            _ => continue,
        };
        let agents = links
            .iter()
            .filter(|(id, n, _)| id == &pin.id && *n == pin.revision)
            .map(|(_, _, id)| format!("agent:{id}"))
            .collect::<Vec<_>>();
        inputs.resources.push(adapters::card(
            kind,
            &pin.id,
            &name,
            "ok",
            json!({"revision":pin.revision,"bindings":agents.len(),"shared":agents.len()>1}),
            agents,
        ));
    }
    Ok(count)
}

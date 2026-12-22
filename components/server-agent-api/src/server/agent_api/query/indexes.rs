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

pub(super) fn binding_limit(p: &Plan) -> usize {
    if p.q["facet"] == "bindings" {
        p.take
    } else if p.q["where"]["link"]["rel"] == "agent" {
        // Relation filters need all matching edges before counting. An
        // oversized scan is refused by admission instead of undercounting.
        301
    } else if p.refs.is_empty() && !p.cost.kinds.contains("agent") {
        0
    } else {
        16
    }
}

/// Hydrate only after Budget::extend. Relationships follow the Agent head,
/// even when it pins an older immutable resource revision.
pub(super) async fn resources(
    h: &Reader<'_>,
    p: &Plan,
    s: &mut Snapshot,
    scope: &str,
    profile: Profile,
) -> Result<()> {
    use crate::store::policy_profiles::registry::Resource;
    let db = h.state.store.as_ref().ok_or(UNAVAILABLE)?;
    for (&kind, keys) in &p.inputs.resources {
        for (id, revision, count) in keys {
            if kind == "automation" {
                let ledger = h.state.automations.ledger().ok_or(UNAVAILABLE)?;
                let found = ledger.get_automation(h.owner, id).await;
                let found = found.map_err(refusal(UNAVAILABLE))?.ok_or(UNAVAILABLE)?;
                let status = found.state.as_str();
                let (active, pending) = (found.active_revision_id, found.pending_revision_id);
                let mut row = adapters::card(
                    kind,
                    id,
                    &found.title,
                    match status {
                        "active" => "ok",
                        "archived" => "archived",
                        _ => "blocked",
                    },
                    json!({"status":status,"active_revision":active,"pending_revision":pending,"approval_pending":pending.is_some()}),
                    vec![],
                );
                row["rev"] = json!(adapters::short(&json!([id, active, pending])));
                s.insert(row);
                continue;
            }
            let row = db
                .card_resource(h.owner, kind, id, *revision)
                .await
                .map_err(refusal(UNAVAILABLE))?;
            let name = match row.definition {
                Resource::Skill(s) => s.catalog_id,
                Resource::Mcp(s) => s.name,
                Resource::Profile(_) => id.clone(),
                _ => continue,
            };
            let visible = profile.allows("agent");
            let count = if visible { *count as usize } else { 0 };
            let paged = p.q["facet"] == "bindings";
            let offset = if paged { eval::binding_hint(p)? } else { 0 };
            let limit = binding_limit(p).min(count.saturating_sub(offset));
            let (epoch, actual, pins) = if visible && (paged || limit > 0) {
                db.card_bindings(h.owner, kind, id, offset, limit)
                    .await
                    .map_err(refusal(UNAVAILABLE))?
            } else {
                (String::new(), count, vec![])
            };
            let observation = digest(&json!([kind, id, revision, count, epoch]));
            if paged {
                eval::binding_offset(p, scope, &observation)?;
            }
            if actual != count || pins.len() != limit {
                return Err(UNAVAILABLE);
            }
            let links = pins
                .iter()
                .take(if p.refs.is_empty() { limit } else { 16 })
                .map(|(_, agent)| format!("agent:{agent}"))
                .collect();
            let mut card = adapters::card(
                kind,
                id,
                &name,
                "ok",
                json!({"revision":revision,"bindings":count,"shared":count>1}),
                links,
            );
            if visible {
                // Page boundaries do not change the visible relationship set.
                card["view_rev"] = json!(observation);
                card["facets"]["bindings"] = json!({"rev":observation,"tokens":count.min(32)*24});
                if paged {
                    let rows = pins
                        .iter()
                        .map(|(n, agent)| json!({"agent":format!("agent:{agent}"),"revision":n}))
                        .collect::<Vec<_>>();
                    s.facets
                        .insert((format!("{kind}:{id}"), "bindings".into()), json!(rows));
                }
            }
            s.insert(card);
        }
    }
    Ok(())
}

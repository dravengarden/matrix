//! Populate only from existing owner-filtered views. Never copy an upstream object.
pub(super) mod p10_facets;
use super::{eval::Snapshot, *};
use crate::server::{agents, provider_accounts};
use cowboy::portolan::compiler::sensitive;
const UNAVAILABLE: &str = "source_unavailable";
pub(super) fn safe(s: &str) -> bool {
    !sensitive(s)
        && !s.contains('/')
        && !s.contains('\\')
        && !s.chars().any(char::is_control)
        && !s.to_ascii_lowercase().contains("authorization")
}
pub(super) fn short(v: &Value) -> String {
    digest(v)[..16].into()
}
pub(super) fn card(
    k: &str,
    id: &str,
    name: &str,
    state: &str,
    facts: Value,
    links: Vec<String>,
) -> Value {
    let mut facts = facts;
    if let Some(fields) = facts.as_object_mut() {
        fields.retain(|key, value| {
            kind(k).is_ok_and(|k| {
                k.facts.iter().any(|(name, ty)| {
                    *name == key
                        && match *ty {
                            "string" => value.as_str().is_some_and(safe),
                            "number" => value.is_number(),
                            "boolean" => value.is_boolean(),
                            _ => false,
                        }
                })
            })
        });
    }
    let name = if safe(name) { name } else { "[redacted]" };
    let r = format!("{k}:{id}");
    let rev = short(&json!([
        &r,
        name,
        facts["revision"],
        facts["runtime"],
        facts["backend"],
        facts["vendor"],
        facts["family"]
    ]));
    let links = links.into_iter().filter(|s| safe(s)).collect::<Vec<_>>();
    let view = short(&json!([REV, &r, &links]));
    json!({"ref":r,"kind":k,"name":name,"state":state,"summary":format!("{k} {state}"),"rev":rev,"api_rev":REV,"facts":facts,"links":links,"view_rev":view,"live_rev":short(&json!([state,facts])),"actions":[],"facets":{}})
}
fn state(ok: bool) -> &'static str {
    if ok { "ok" } else { "blocked" }
}
pub(super) fn attach(s: &mut Snapshot, v: &mut Value, f: &str, data: Value, rev: Option<&str>) {
    let key = v["ref"].as_str().unwrap().to_owned();
    v["facets"][f] = json!({"rev":rev.map_or_else(||short(&data),str::to_owned),"tokens":data.to_string().len().div_ceil(3)});
    s.facets.insert((key, f.into()), data);
}
type Registry = crate::store::provider_accounts::Registry;
async fn accounts(
    h: &Reader<'_>,
    s: &mut Snapshot,
    owner: &str,
    registry: &Registry,
) -> Result<()> {
    let rows = provider_accounts::card_rows(&h.state.accounts, owner, registry)
        .await
        .map_err(refusal(UNAVAILABLE))?;
    let mut neighbors = std::collections::BTreeMap::<&str, Vec<String>>::new();
    for row in &rows {
        if let (Some(member), Some(primary)) = (
            row["group"]["identity_id"].as_str(),
            row["group"]["primary_identity_id"].as_str(),
        ) {
            neighbors
                .entry(member)
                .or_default()
                .push(format!("identity:{primary}"));
            neighbors
                .entry(primary)
                .or_default()
                .push(format!("identity:{member}"));
        }
    }
    for row in &rows {
        let id = row["id"].as_str().ok_or(UNAVAILABLE)?;
        let ready = row["ready"] == true;
        let eligible = row["eligible"] == true;
        let mut links = vec![];
        for (k, key, facts) in [
            ("identity", "identity_id", json!({"verified":true})),
            (
                "entitlement",
                "entitlement_id",
                json!({"eligible":eligible}),
            ),
        ] {
            if let Some(group) = row["group"][key].as_str() {
                links.push(format!("{k}:{group}"));
                s.insert(card(
                    k,
                    group,
                    group,
                    if k == "identity" {
                        "ok"
                    } else {
                        state(eligible)
                    },
                    facts,
                    {
                        let mut refs = vec![format!("account:{id}")];
                        if k == "identity" {
                            refs.extend(neighbors.remove(group).unwrap_or_default());
                        }
                        refs
                    },
                ));
            }
        }
        let mut account = card(
            "account",
            id,
            row["label"].as_str().unwrap_or(id),
            state(ready),
            json!({"provider":row["provider_id"],"provider_key":row["provider_key"],"eligible":eligible,"ready":ready}),
            links,
        );
        if let Some(pools) = row["group"]["quota_pool_ids"].as_array() {
            let ids = pools
                .iter()
                .filter_map(Value::as_str)
                .filter(|v| safe(v))
                .take(16)
                .collect::<Vec<_>>();
            attach(
                s,
                &mut account,
                "quota_pools",
                json!({"ids":ids,"more":pools.len()>16}),
                None,
            );
        }
        s.insert(account);
    }
    Ok(())
}
pub(super) fn project_revision(s: &str) -> bool {
    let Some((prefix, hex)) = s.split_once('-') else {
        return false;
    };
    matches!((prefix, hex.len()), ("bootstrap", 64) | ("projects", 32))
        && hex
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}
async fn machines(h: &Reader<'_>, s: &mut Snapshot, p: &Plan) -> Result<()> {
    let rows = h
        .state
        .machine_snapshots
        .load()
        .await
        .map_err(refusal(UNAVAILABLE))?;
    let workspaces = p.cost.kinds.contains("workspace");
    let count = rows.len()
        + if workspaces {
            rows.iter()
                .map(|m| {
                    m.workspaces
                        .iter()
                        .filter(|w| !m.picker_hidden_workspaces.contains(&w.id))
                        .count()
                })
                .sum::<usize>()
        } else {
            0
        };
    if count > p.inputs.machines {
        return Err(UNAVAILABLE);
    }
    let placement = h.state.project_placement.snapshot();
    for m in rows {
        let id = &m.id;
        let mut machine = card(
            "machine",
            id,
            &m.display_name,
            state(m.connected),
            json!({"connected":m.connected,"schedulable":m.schedulable,"sessions":m.active_sessions}),
            vec![],
        );
        if m.connected
            && let Ok(connection) = h.state.machine_control.operation_connection(id)
            && let Some(report) = connection.device_observation()
        {
            device(s, &mut machine, report);
        }
        s.insert(machine);
        if !workspaces {
            continue;
        }
        for w in &m.workspaces {
            if m.picker_hidden_workspaces.contains(&w.id) {
                continue;
            }
            let mut v = card(
                "workspace",
                &format!("{id}:{}", w.id),
                &w.display_name,
                state(m.connected),
                json!({"available":m.connected}),
                vec![format!("machine:{id}")],
            );
            let policy = placement.policy(id);
            attach(
                s,
                &mut v,
                "placement",
                json!({"agent_mode":policy.agent_mode,"hosts_projects":policy.hosts_projects}),
                Some(&placement.revision),
            );
            if let Some(rev) = m
                .workspace_revision
                .as_deref()
                .filter(|v| project_revision(v))
            {
                attach(
                    s,
                    &mut v,
                    "projects",
                    json!({"id":w.id,"machine":id}),
                    Some(rev),
                );
            }
            if p.q["facet"] == "environment"
                && v["ref"] == p.q["ref"]
                && let Some(data) =
                    crate::server::execution::environment::project_facet(h.state, h.owner, &w.id)
                        .await
            {
                attach(s, &mut v, "environment", data, None);
            }
            s.insert(v);
        }
    }
    Ok(())
}
use crate::config::device_report::scalar as safe_config;

pub(super) fn device(s: &mut Snapshot, v: &mut Value, report: &Value) {
    let mut sections = BTreeMap::new();
    for surface in cowboy::portolan::cards::sections("machine") {
        let Some((_, path)) = surface.key.split_once('.') else {
            continue;
        };
        let Some((section, key)) = path.split_once('.') else {
            continue;
        };
        let Some(value) = report.get(path) else {
            return;
        };
        let mut field = json!({"declared":value,"effective":value,"activation":format!("{:?}", surface.activation)});
        if section == "capacity" && !report["_capacity"][key].is_null() {
            field["effective"] = report["_capacity"][key].clone();
        }
        field["observed_at_ms"] = report["_observed_at_ms"].clone();
        if key.contains("budget") {
            sections
                .entry("declared_budgets")
                .or_insert_with(|| json!({}))[key] = field.clone();
        }
        *eval::path_mut(sections.entry(section).or_insert_with(|| json!({})), key) = field;
    }
    let mut definition = report.clone();
    if let Some(map) = definition.as_object_mut() {
        map.remove("_observed_at_ms");
        map.remove("_capacity");
    }
    v["rev"] = json!(short(&definition));
    for (key, data) in sections {
        attach(s, v, key, data, None);
    }
}
async fn service(h: &Reader<'_>, s: &mut Snapshot) {
    let mut v = card(
        "service",
        "controller",
        "Matrix",
        "ok",
        json!({"active":true}),
        vec![],
    );
    use crate::config::{self, Scope};
    let path = h.state.service_config_path.clone();
    let persisted =
        tokio::task::spawn_blocking(move || config::check_file(Scope::Service, &path).config)
            .await
            .ok()
            .flatten();
    let current = h.state.service_config.current();
    let mut sections = BTreeMap::new();
    for (field, value, _) in current.entries() {
        let Some((section, key)) = field.key.split_once('.') else {
            continue;
        };
        let Some(surface) = cowboy::portolan::registry::lookup(&format!("service.{}", field.key))
        else {
            continue;
        };
        let declared = persisted
            .as_ref()
            .and_then(|c| c.entries().find(|(f, _, _)| f.key == field.key))
            .map(|(_, v, _)| safe_config(v));
        *eval::path_mut(sections.entry(section).or_insert_with(|| json!({})), key) = json!({"effective":safe_config(value),"persisted":declared,"activation":format!("{:?}",surface.activation)});
    }
    v["rev"] = json!(short(&json!(sections)));
    for (key, data) in sections {
        attach(s, &mut v, key, data, None)
    }
    s.insert(v)
}
async fn session_cards(
    h: &Reader<'_>,
    s: &mut Snapshot,
    p: &Plan,
    scope: &str,
    profile: Profile,
) -> Result<()> {
    let owner = Some(h.owner);
    for id in &p.inputs.keys["session"] {
        let Some(info) = h.state.hub.session_info(id).filter(|i| {
            !i.meta.system && !i.meta.closing && i.meta.owner_user_id.as_deref() == owner
        }) else {
            continue;
        };
        let m = &info.meta;
        let mut v = card(
            "session",
            &m.id,
            &m.id,
            if m.paused { "degraded" } else { "ok" },
            json!({"runtime":m.provider,"status":m.status,"queued":info.queue_count}),
            vec![
                format!("machine:{}", m.machine_id),
                format!("runtime:{}", m.provider),
            ],
        );
        if p.q["facet"] == "stream" && v["ref"] == p.q["ref"] {
            let db = h.state.store.as_ref().ok_or(UNAVAILABLE)?;
            scope_links(&mut v, profile);
            let binding = digest(&json!([scope, p.hash, v["ref"], v["view_rev"]]));
            let cursor = eval::resume(p, &binding)?;
            let (low, last) = db
                .card_event_bounds(&m.id)
                .await
                .map_err(refusal(UNAVAILABLE))?;
            let (first, last) = (low.unwrap_or(1) as u64, last.unwrap_or(0) as u64);
            s.stream_bounds = Some((first, last));
            let after = cursor.map(|c| c.0).or_else(|| p.q["since"].as_u64());
            let high = cursor.map_or(last, |c| c.1);
            if high > last || after.is_some_and(|n| n.saturating_add(1) < first) {
                return Err("position_expired");
            }
            let lower = after
                .map(|n| i64::try_from(n).map_err(refusal(INVALID)))
                .transpose()?
                .unwrap_or(first as i64 - 1);
            let rows = db
                .card_positions(&m.id, lower, high as i64, p.take as i64)
                .await
                .map_err(refusal(UNAVAILABLE))?;
            let data = rows
                .into_iter()
                .map(|seq| json!({"position":seq,"status":"recorded"}))
                .collect::<Vec<_>>();
            attach(s, &mut v, "stream", json!(data), None);
        }
        if p.q["facet"] == "environment" && v["ref"] == p.q["ref"] {
            let data = crate::server::execution::environment::facet(h.state, m).await;
            attach(s, &mut v, "environment", data, None);
        }
        s.insert(v);
    }
    Ok(())
}
async fn bindings(
    h: &Reader<'_>,
    s: &mut Snapshot,
    owner: &str,
    p: &Plan,
    registry: &Registry,
) -> Result<()> {
    let context = h
        .meta
        .map(|m| crate::session_context::read(&h.state.hub, &m.id))
        .transpose()
        .map_err(refusal(UNAVAILABLE))?;
    if p.index_find("agent") {
        let decisions = agents::card_decisions(
            h.state,
            owner,
            registry,
            &p.inputs.keys["agent"],
            p.inputs.policy_pairs,
        )
        .await
        .map_err(refusal(UNAVAILABLE))?;
        return indexes::agent_rows(
            s,
            &decisions,
            context.as_ref().and_then(|c| c.staged_agent.as_ref()),
            p.cost.kinds.contains("runtime"),
        );
    }
    let data = agents::card_candidates(
        h.state,
        owner,
        registry,
        &p.inputs.keys["agent"],
        &p.inputs.pins,
        &p.resolver["overrides"],
    )
    .await
    .map_err(refusal(UNAVAILABLE))?;
    project_bindings(
        s,
        &data,
        context.as_ref().and_then(|c| c.staged_agent.as_ref()),
    )
}

pub(super) fn project_bindings(
    s: &mut Snapshot,
    data: &[Value],
    staged: Option<&crate::session_context::StagedAgent>,
) -> Result<()> {
    let mut runtimes = BTreeMap::new();
    for row in data {
        let id = row["id"].as_str().ok_or(UNAVAILABLE)?;
        let runtime = row["runtime"].as_str().ok_or(UNAVAILABLE)?;
        let usable = row["usable"] == true && row["agent_initiated"] == true;
        let mut links = vec![format!("runtime:{runtime}")];
        if let Some(a) = row["account_id"].as_str() {
            links.push(format!("account:{a}"))
        }
        *runtimes.entry(runtime).or_insert(false) |= usable;
        let reason = row["unusable_reason"].as_str();
        let activation = staged.filter(|a| a.id == id);
        let overridden =
            activation.is_some_and(|a| a.overrides.as_object().is_some_and(|v| !v.is_empty()));
        s.evidence.insert(format!("agent:{id}"),json!({
            "external_unavailability": matches!(reason,Some("account_unavailable"|"preset_unavailable"|"unavailable"|"provider_unavailable"|"unknown_backend"|"missing_account_method"|"named_account_provider_unavailable"|"incompatible_account")),
            "policy_narrowing":matches!(reason,Some("runtime_policy"|"account_blocked"|"antigravity_account_blocked"|"antigravity_account_not_admitted"|"named_account_runtime_unavailable"|"named_account_required"))||row["agent_initiated"]==false,
            "runtime_override":overridden,
            "pending_activation":activation.is_some()
        }));
        let mut agent = card(
            "agent",
            id,
            row["name"].as_str().unwrap_or(id),
            if row["archived"] == true {
                "archived"
            } else {
                state(usable)
            },
            json!({"runtime":runtime,"backend":row["backend"],"revision":row["revision"],"usable":usable}),
            links,
        );
        agent["rev"] = json!(short(&row["definition"]));
        if usable && activation.is_some() {
            agent["summary"] = json!(if overridden {
                "agent runtime override"
            } else {
                "agent pending activation"
            });
        }
        s.insert(agent);
    }
    for (runtime, ok) in runtimes {
        s.insert(card(
            "runtime",
            runtime,
            runtime,
            state(ok),
            json!({"available":ok}),
            vec![],
        ))
    }
    Ok(())
}
type Revision = (i64, String, Option<String>, bool);
fn history(
    rows: &[Revision],
    exporter: (bool, bool),
    source: &str,
    k: &str,
    s: &mut Snapshot,
) -> Result<()> {
    let accepted = rows.last().ok_or(UNAVAILABLE)?.0;
    let exported = rows.iter().rev().find(|r| r.2.is_some()).map_or(0, |r| r.0);
    let end = match source {
        "accepted" => accepted,
        "main" => {
            let pushed = rows.iter().rev().find(|r| r.3).map(|r| r.0);
            let sync = if exporter.1 {
                "quarantined"
            } else if exported < accepted {
                "export_pending"
            } else if exporter.0 && pushed.unwrap_or_default() < exported {
                "push_pending"
            } else {
                "current"
            };
            s.meta =
                json!({"acceptedRev":accepted,"mainRev":exported,"pushRev":pushed,"sync":sync});
            exported
        }
        _ => {
            let oid = source.strip_prefix("commit:").ok_or(UNAVAILABLE)?;
            rows.iter()
                .rev()
                .find(|r| r.2.as_deref() == Some(oid))
                .ok_or(UNAVAILABLE)?
                .0
        }
    };
    if end == 0 {
        return Err(UNAVAILABLE);
    }
    s.source_rev = end.to_string();
    let mut docs = BTreeMap::new();
    for row in rows.iter().take_while(|r| r.0 <= end) {
        let doc: Value = serde_json::from_str(&row.1).map_err(refusal(UNAVAILABLE))?;
        if doc["kind"] == format!("{k}s") {
            docs.insert(doc["id"].as_str().ok_or(UNAVAILABLE)?.to_owned(), doc);
        }
    }
    documents(k, s, docs)
}
pub(super) fn documents(k: &str, s: &mut Snapshot, docs: BTreeMap<String, Value>) -> Result<()> {
    for (id, doc) in docs {
        if doc["deleted"] == true {
            s.tombstones.insert(format!("{k}:{id}"));
            continue;
        }
        let fields = &doc["fields"];
        let ids = fields["agent_ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect::<Vec<_>>();
        let facts = if k == "route" {
            json!({"candidates":ids.len()})
        } else {
            json!({})
        };
        let mut v = card(
            k,
            &id,
            fields["name"].as_str().unwrap_or(&id),
            "ok",
            facts,
            ids.iter().map(|id| format!("agent:{id}")).collect(),
        );
        v["rev"] = if k == "route" {
            json!(short(&fields["agent_ids"]))
        } else {
            json!(short(&doc))
        };
        s.insert(v);
    }
    Ok(())
}
pub(super) fn models() -> Result<&'static serde_json::Map<String, Value>> {
    static MODELS: std::sync::LazyLock<Option<Value>> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("../../../../../../models/models.json")).ok()
    });
    MODELS
        .as_ref()
        .and_then(|v| v["models"].as_object())
        .ok_or(UNAVAILABLE)
}
async fn snapshot(h: &Reader<'_>, p: &Plan, scope: &str, profile: Profile) -> Result<Snapshot> {
    let owner = h.owner;
    let mut s = Snapshot::default();
    let kinds = &p.cost.kinds;
    if p.index_find(p.kind.name) {
        indexes::find(h, p, &mut s).await?;
    }
    if kinds.contains("session") && p.resolver.is_null() && !p.index_find("session") {
        session_cards(h, &mut s, p, scope, profile).await?
    }
    if kinds.iter().any(|k| {
        matches!(
            *k,
            "agent" | "runtime" | "account" | "identity" | "entitlement"
        )
    }) {
        let registry = h
            .state
            .store
            .as_ref()
            .ok_or(UNAVAILABLE)?
            .provider_accounts(owner)
            .await
            .map_err(refusal(UNAVAILABLE))?;
        if registry.accounts.len() > p.inputs.accounts {
            return Err(UNAVAILABLE);
        }
        if kinds.contains("agent") || kinds.contains("runtime") {
            bindings(h, &mut s, owner, p, &registry).await?;
        }
        if kinds
            .iter()
            .any(|k| matches!(*k, "account" | "identity" | "entitlement"))
        {
            accounts(h, &mut s, owner, &registry).await?;
        }
    }
    if kinds.contains("route") && p.resolver.is_null() && !p.index_find("route") {
        let db = h.state.store.as_ref().ok_or(UNAVAILABLE)?;
        for id in &p.inputs.keys["route"] {
            let Some(route) = db
                .card_route_members(owner, id)
                .await
                .map_err(refusal(UNAVAILABLE))?
            else {
                continue;
            };
            let members: Vec<String> =
                serde_json::from_str(&route.0).map_err(refusal(UNAVAILABLE))?;
            if members.len() > 16 {
                return Err(EXPENSIVE);
            }
            let mut v = card(
                "route",
                id,
                id,
                "ok",
                json!({"candidates":members.len()}),
                members.iter().map(|a| format!("agent:{a}")).collect(),
            );
            v["rev"] = json!(short(&json!(members)));
            s.insert(v)
        }
    }
    if kinds.contains("service") {
        service(h, &mut s).await
    }
    if kinds.contains("machine") || kinds.contains("workspace") {
        machines(h, &mut s, p).await?
    }
    if kinds.contains("call") && !p.index_find("call") {
        let db = h.state.store.as_ref().ok_or(UNAVAILABLE)?;
        for id in &p.inputs.keys["call"] {
            let Some(r) = h
                .ledger
                .ok_or("not_found")?
                .inspect(id)
                .await
                .map_err(refusal(UNAVAILABLE))?
            else {
                continue;
            };
            if db
                .managed_call_dismissed(&h.session()?.id, id)
                .await
                .map_err(refusal(UNAVAILABLE))?
            {
                continue;
            }
            s.insert(card(
                "call",
                &r.call_id,
                &r.call_id,
                "ok",
                json!({"runtime":r.provider,"status":r.state}),
                vec![format!("session:{}", h.session()?.id)],
            ));
        }
    }
    indexes::resources(h, p, &mut s, scope, profile).await?;
    if matches!(p.kind.name, "agent" | "account") && !p.refs.is_empty() {
        let db = h.state.store.as_ref().ok_or(UNAVAILABLE)?;
        for key in &p.refs {
            if let Some(mut row) = s.cards.get(key).cloned() {
                let (kind, id) = key.split_once(':').ok_or(INVALID)?;
                let (sessions, bindings) = db
                    .card_usage(owner, kind, id)
                    .await
                    .map_err(refusal(UNAVAILABLE))?;
                let data = json!({"sessions":sessions,"bindings":bindings});
                let rev = short(&data);
                row["facets"]["usage"] =
                    json!({"rev":rev,"tokens":data.to_string().len().div_ceil(3)});
                row["live_rev"] = json!(short(&json!([row["live_rev"], rev])));
                if p.q["facet"] == "usage" {
                    s.facets.insert((key.clone(), "usage".into()), data);
                }
                s.insert(row);
            }
        }
    }
    supply::project(p, &mut s);
    p10_facets::attach_for_plan(p, &mut s);
    if kinds.contains("model") {
        for (id, m) in models()? {
            s.insert(card(
                "model",
                id,
                id,
                "ok",
                json!({"family":m["family"],"vendor":m["vendor"]}),
                vec![],
            ))
        }
    }
    Ok(s)
}
pub(super) async fn load(
    h: &Reader<'_>,
    p: &Plan,
    scope: &str,
    profile: Profile,
) -> Result<Vec<Snapshot>> {
    let mut out: Vec<Snapshot> = vec![];
    let sources = p.q["diff"]
        .as_array()
        .map_or(std::slice::from_ref(&p.q["source"]), Vec::as_slice);
    let mut history_rows = vec![];
    let mut status = (false, false);
    if p.inputs.history > 0 {
        let db = h.state.store.as_ref().ok_or(UNAVAILABLE)?;
        let owner = h.owner;
        status = db.exporter_state();
        history_rows = db
            .card_history(owner, p.inputs.history)
            .await
            .map_err(refusal(UNAVAILABLE))?;
        if history_rows.is_empty() {
            return Err(UNAVAILABLE);
        }
    }
    for source in sources {
        if !out.is_empty() && source == &sources[0] {
            out.push(out[0].clone());
            continue;
        }
        if source == "live" {
            out.push(snapshot(h, p, scope, profile).await?)
        } else {
            let mut view = Snapshot::default();
            let source = source.as_str().ok_or(INVALID)?;
            for &k in &p.cost.kinds {
                if let Some(name) = source.strip_prefix("proposal/") {
                    let grant = p.inputs.proposals.get(name).ok_or(UNAVAILABLE)?;
                    if !grant.current(&h.state.hub) {
                        return Err(UNAVAILABLE);
                    }
                    view.source_rev = grant.digest().to_owned();
                    let docs = grant
                        .documents()
                        .iter()
                        .filter(|d| d["kind"] == format!("{k}s"))
                        .map(|doc| {
                            Ok((
                                doc["id"].as_str().ok_or(UNAVAILABLE)?.to_owned(),
                                doc.clone(),
                            ))
                        })
                        .collect::<Result<_>>()?;
                    documents(k, &mut view, docs)?;
                } else {
                    history(&history_rows, status, source, k, &mut view)?;
                }
            }
            out.push(view);
        }
    }
    Ok(out)
}

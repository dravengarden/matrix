//! Populate only from existing owner-filtered views. Never copy an upstream object.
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
fn short(v: &Value) -> String {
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
fn attach(s: &mut Snapshot, v: &mut Value, f: &str, data: Value, rev: Option<&str>) {
    let key = v["ref"].as_str().unwrap().to_owned();
    v["facets"][f] = json!({"rev":rev.map_or_else(||short(&data),str::to_owned),"tokens":data.to_string().len().div_ceil(3)});
    s.facets.insert((key, f.into()), data);
}
async fn accounts(h: &SessionHost<'_>, s: &mut Snapshot) -> Result<()> {
    let owner = super::super::actions::account_owner(h.state, h.meta)
        .await
        .map_err(refusal("not_found"))?;
    let data = provider_accounts::read_value(&h.state.accounts, &owner)
        .await
        .map_err(refusal(UNAVAILABLE))?;
    for row in data["registry"]["accounts"].as_array().ok_or(UNAVAILABLE)? {
        let id = row["id"].as_str().ok_or(UNAVAILABLE)?;
        let ready = row["enabled"] == true
            && row["revoking"] != true
            && (row["identity_fingerprint"].is_string() || row["portable_credentials"] == true);
        let eligible = ready && data["agent_initiated_use"][id] == "allow";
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
                    vec![format!("account:{id}")],
                ));
            }
        }
        s.insert(card(
            "account",
            id,
            row["label"].as_str().unwrap_or(id),
            state(ready),
            json!({"provider":row["provider_id"],"eligible":eligible,"ready":ready}),
            links,
        ));
    }
    Ok(())
}
async fn machines(h: &SessionHost<'_>, s: &mut Snapshot) -> Result<()> {
    let rows = h
        .state
        .machine_snapshots
        .load()
        .await
        .map_err(refusal(UNAVAILABLE))?;
    let placement = h.state.project_placement.snapshot();
    for m in rows {
        let id = &m.id;
        s.insert(card("machine",id,&m.display_name,state(m.connected),json!({"connected":m.connected,"schedulable":m.schedulable,"sessions":m.active_sessions}),vec![]));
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
            if let Some(rev) = m.workspace_revision.as_deref() {
                attach(
                    s,
                    &mut v,
                    "projects",
                    json!({"id":w.id,"machine":id}),
                    Some(rev),
                );
            }
            s.insert(v);
        }
    }
    Ok(())
}
fn safe_config(v: &crate::config::Value) -> Value {
    use crate::config::Value as V;
    match v {
        V::Bool(b) => json!(b),
        V::Integer(i) => json!(i),
        V::Choice(c) => json!(c),
        V::Duration(_) | V::Bytes(_) => json!(v.to_toml().trim_matches('"')),
        V::Path(_) | V::Machine(_) | V::Patterns(_) => json!("[redacted]"),
    }
}
async fn service(h: &SessionHost<'_>, s: &mut Snapshot) {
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
        sections.entry(section).or_insert_with(|| json!({}))[key] = json!({"effective":safe_config(value),"persisted":declared,"activation":format!("{:?}",surface.activation)});
    }
    v["rev"] = json!(short(&json!(sections)));
    for (key, data) in sections {
        attach(s, &mut v, key, data, None)
    }
    s.insert(v)
}
async fn session_cards(h: &SessionHost<'_>, s: &mut Snapshot, p: &Plan, scope: &str) -> Result<()> {
    let owner = h.meta.owner_user_id.as_deref();
    for m in h.state.hub.session_list_filtered(|o| o == owner) {
        if m.system || m.closing || m.owner_user_id.as_deref() != owner {
            continue;
        }
        let Some(info) = h.state.hub.session_info(&m.id).filter(|i| {
            !i.meta.system && !i.meta.closing && i.meta.owner_user_id.as_deref() == owner
        }) else {
            continue;
        };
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
            let binding = digest(&json!([scope, p.hash, v["ref"], v["view_rev"]]));
            let cursor = eval::resume(p, &binding)?;
            let (low, last) = db
                .card_event_bounds(&m.id)
                .await
                .map_err(refusal(UNAVAILABLE))?;
            let (first, last) = (low.unwrap_or(1) as u64, last.unwrap_or(0) as u64);
            s.stream_bounds = Some((first, last));
            let (after, high) = cursor.unwrap_or((
                p.q["since"].as_u64().unwrap_or(first.saturating_sub(1)),
                last,
            ));
            if high > last || after.saturating_add(1) < first {
                return Err("position_expired");
            }
            let rows = db
                .card_positions(
                    &m.id,
                    i64::try_from(after).map_err(refusal(INVALID))?,
                    high as i64,
                    p.take as i64,
                )
                .await
                .map_err(refusal(UNAVAILABLE))?;
            let data = rows
                .into_iter()
                .map(|seq| json!({"position":seq,"status":"recorded"}))
                .collect::<Vec<_>>();
            attach(s, &mut v, "stream", json!(data), None);
        }
        s.insert(v);
    }
    Ok(())
}
async fn bindings(h: &SessionHost<'_>, s: &mut Snapshot, owner: &str) -> Result<()> {
    let data = agents::card_candidates(h.state, owner)
        .await
        .map_err(refusal(UNAVAILABLE))?;
    let mut runtimes = BTreeMap::new();
    for row in data["agents"].as_array().ok_or(UNAVAILABLE)? {
        let id = row["id"].as_str().ok_or(UNAVAILABLE)?;
        let runtime = row["runtime"].as_str().ok_or(UNAVAILABLE)?;
        let usable = row["usable"] == true && row["agent_initiated"] == true;
        let mut links = vec![format!("runtime:{runtime}")];
        if let Some(a) = row["account_id"].as_str() {
            links.push(format!("account:{a}"))
        }
        *runtimes.entry(runtime).or_insert(false) |= usable;
        let reason = row["unusable_reason"].as_str();
        s.evidence.insert(format!("agent:{id}"),json!({
            "external_unavailability": matches!(reason,Some("account_unavailable"|"preset_unavailable"|"unavailable")),
            "policy_narrowing":reason==Some("runtime_policy")||row["agent_initiated"]==false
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
    let mut docs = BTreeMap::new();
    for row in rows.iter().take_while(|r| r.0 <= end) {
        let doc: Value = serde_json::from_str(&row.1).map_err(refusal(UNAVAILABLE))?;
        if doc["kind"] == format!("{k}s") {
            docs.insert(doc["id"].as_str().ok_or(UNAVAILABLE)?.to_owned(), doc);
        }
    }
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
async fn snapshot(h: &SessionHost<'_>, p: &Plan, scope: &str) -> Result<Snapshot> {
    let owner = h.meta.owner_user_id.as_deref().ok_or("not_found")?;
    let mut s = Snapshot::default();
    let kinds = &p.cost.kinds;
    if kinds.contains("session") {
        session_cards(h, &mut s, p, scope).await?
    }
    if kinds.contains("agent") || kinds.contains("runtime") {
        bindings(h, &mut s, owner).await?
    }
    if kinds.contains("route") {
        let db = h.state.store.as_ref().ok_or(UNAVAILABLE)?;
        for id in db
            .card_route_ids(owner)
            .await
            .map_err(refusal(UNAVAILABLE))?
        {
            let route = db
                .agent_route(owner, &id)
                .await
                .map_err(refusal(UNAVAILABLE))?
                .ok_or(UNAVAILABLE)?;
            let mut v = card(
                "route",
                &id,
                &id,
                "ok",
                json!({"candidates":route.agent_ids.len()}),
                route
                    .agent_ids
                    .iter()
                    .map(|a| format!("agent:{a}"))
                    .collect(),
            );
            v["rev"] = json!(short(&json!(route.agent_ids)));
            s.insert(v)
        }
    }
    if kinds.contains("service") {
        service(h, &mut s).await
    }
    if kinds.contains("machine") || kinds.contains("workspace") {
        machines(h, &mut s).await?
    }
    if kinds
        .iter()
        .any(|k| matches!(*k, "identity" | "account" | "entitlement"))
    {
        accounts(h, &mut s).await?
    }
    if kinds.contains("call") {
        for r in h.ledger.list(None).await.map_err(refusal(UNAVAILABLE))? {
            s.insert(card(
                "call",
                &r.call_id,
                &r.call_id,
                "ok",
                json!({"runtime":r.provider,"status":r.state}),
                vec![format!("session:{}", h.meta.id)],
            ));
        }
    }
    if kinds.contains("model") {
        let data: Value =
            serde_json::from_str(include_str!("../../../../../../models/models.json"))
                .map_err(refusal(UNAVAILABLE))?;
        for (id, m) in data["models"].as_object().ok_or(UNAVAILABLE)? {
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
pub(super) async fn load(h: &SessionHost<'_>, p: &Plan, scope: &str) -> Result<Vec<Snapshot>> {
    let mut out: Vec<Snapshot> = vec![];
    let sources = p.q["diff"]
        .as_array()
        .map_or(std::slice::from_ref(&p.q["source"]), Vec::as_slice);
    let mut history_rows = vec![];
    let mut status = (false, false);
    if sources.iter().any(|source| source != "live") {
        let db = h.state.store.as_ref().ok_or(UNAVAILABLE)?;
        let owner = h.meta.owner_user_id.as_deref().ok_or("not_found")?;
        status = db.exporter_state();
        history_rows = db.card_history(owner).await.map_err(refusal(UNAVAILABLE))?;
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
            out.push(snapshot(h, p, scope).await?)
        } else {
            let mut view = Snapshot::default();
            history(
                &history_rows,
                status,
                source.as_str().ok_or(INVALID)?,
                p.kind.name,
                &mut view,
            )?;
            out.push(view);
        }
    }
    Ok(out)
}

//! Populate only from owner-filtered reads. Never copy an upstream object.
//! Bounded keys are counted before anything is opened, so that the budget
//! refuses an overfull source as a whole and a total is never partial.
use super::{eval::Snapshot, *};
use crate::{
    host::mcp::{reads, sessions},
    join::calls::managed,
};
use std::sync::LazyLock;

mod catalog;
const OWNER_CATALOG: &[&str] = &[
    "agent",
    "route",
    "provider",
    "skill",
    "mcp_server",
    "service",
    "runtime",
];
const UNAVAILABLE: &str = "source_unavailable";

/// The person of this worker, and what they may read. The person who owns
/// the service sees every kind; another one has sessions, calls and models.
pub(super) fn profile(door: &Door) -> Option<(String, Profile)> {
    let owner = door
        .root
        .journal()
        .read_with(|tx| sessions::caller(tx, &door.binding))
        .ok()??;
    let all = owner == door.sources.owner;
    let mut names = cards::VERIFIED.to_vec();
    if door.sources.resources {
        names.extend_from_slice(OWNER_CATALOG);
    }
    Some((owner, Profile::verified(&names).scoped(all)))
}

pub(super) struct Reader<'a> {
    pub(super) door: &'a Door,
    pub(super) owner: String,
}

#[derive(Default)]
pub(super) struct Inputs {
    pub sessions: Vec<String>,
    pub calls: Vec<String>,
    catalog: Vec<Value>,
    machines: Vec<Value>,
    automations: Vec<Automation>,
}
#[derive(Clone)]
struct Automation {
    id: String,
    title: String,
    revision: u64,
    state: String,
}

impl Reader<'_> {
    pub(super) fn session(&self) -> &str {
        &self.door.binding.launch.session_id
    }
    fn read<T>(
        &self,
        read: impl FnOnce(&rusqlite::Transaction<'_>) -> anyhow::Result<T>,
    ) -> Result<T> {
        self.door
            .root
            .journal()
            .read_with(read)
            .map_err(refusal(UNAVAILABLE))
    }
    fn sessions<T>(
        &self,
        read: impl FnOnce(&sessions::Reader<'_>) -> anyhow::Result<T>,
    ) -> Result<T> {
        let owner = self.owner.clone();
        self.read(|tx| read(&sessions::Reader { tx, owner }))
    }
    /// The calls of this session, with the Provider of the child.
    fn calls(&self) -> Result<Vec<(String, String)>> {
        self.read(|tx| {
            let mut found = tx.prepare(
                "SELECT c.call,json_extract(CAST(s.registration AS TEXT),'$.provider')
                 FROM agent_calls c JOIN service_sessions s ON s.session=c.child
                 WHERE c.caller=? ORDER BY c.rowid LIMIT 4097",
            )?;
            Ok(found
                .query_map([self.session()], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?)
        })
    }
    fn automations(&self) -> Result<Vec<Automation>> {
        self.read(|tx| {
            let mut found = tx.prepare(
                "SELECT id,title,revision,state FROM automations WHERE owner=? ORDER BY id LIMIT 301",
            )?;
            Ok(found
                .query_map([&self.owner], |r| {
                    Ok(Automation {
                        id: r.get(0)?,
                        title: r.get(1)?,
                        revision: r.get(2)?,
                        state: r.get(3)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?)
        })
    }
}

impl Plan {
    pub(super) fn pin(&mut self, h: &Reader<'_>) -> Result<()> {
        if self.q.get("describe").is_some() || self.q["explain"] == true {
            return Ok(());
        }
        let mut reads = 0;
        let mut inputs = Inputs::default();
        let sources = &h.door.sources;
        let has = |name| self.cost.kinds.contains(name);
        if OWNER_CATALOG.iter().copied().any(has) {
            inputs.catalog = catalog::collect(h, &self.cost.kinds)?;
            reads += inputs.catalog.len() + sources.accounts.len();
        }
        if has("machine") || has("workspace") {
            let peers = h.door.peers.upgrade().ok_or(UNAVAILABLE)?;
            inputs.machines = peers.observed_machines().map_err(refusal(UNAVAILABLE))?;
            reads += inputs.machines.len();
            if has("workspace") {
                reads += sources.projects.len();
            }
        }
        if has("account") {
            // Registry plus label, sign-in and quota group per Account.
            reads += 1 + sources.accounts.len() * 7;
        }
        if has("automation") {
            let found = h.automations()?;
            if found.len() > 300 {
                return Err(EXPENSIVE);
            }
            let ids = self.direct("automation");
            inputs.automations = found
                .into_iter()
                .filter(|a| ids.as_ref().is_none_or(|ids| ids.contains(&a.id)))
                .collect();
            reads += inputs.automations.len();
        }
        if has("model") {
            reads += self.take;
        }
        if has("session") && !self.index_find("session") {
            let own = || vec![h.session().to_owned()];
            inputs.sessions = self.direct("session").unwrap_or_else(own);
            reads += inputs.sessions.len();
        }
        if has("call") && !self.index_find("call") {
            inputs.calls = self.direct("call").unwrap_or_default();
            // The record and its state.
            reads += inputs.calls.len() * 2;
        }
        if self.kind.name == "account" {
            reads += self.refs.len();
        }
        self.cost.nodes = self.cost.nodes.max(
            reads
                + self.cost.expanded
                + if self.q["facet"] == "stream" {
                    self.take
                } else {
                    self.cost.heavy
                },
        );
        self.inputs = inputs;
        Ok(())
    }
}

fn sensitive(s: &str) -> bool {
    static PATTERN: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)(-----BEGIN [A-Z ]*PRIVATE KEY|\$\{|\{\{|<placeholder>|change[_-]?me|bearer\s+\S+|sk-[A-Za-z0-9_-]{8,}|gh[pousr]_|github_pat_|AKIA[A-Z0-9]{16}|(?:password|secret|api[_-]?key|token)\s*[:=]|://[^/\s]+:[^/\s]+@)").expect("fixed pattern")
    });
    PATTERN.is_match(s)
}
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
fn bounded<T>(rows: Vec<T>) -> Result<Vec<T>> {
    if rows.len() > 4096 {
        Err(EXPENSIVE)
    } else {
        Ok(rows)
    }
}
/// A row of an index needs neither the details of a session nor of a call.
fn insert(s: &mut Snapshot, k: &str, id: &str, state: &str, runtime: &str, links: Vec<String>) {
    let r = format!("{k}:{id}");
    let runtime = adapters::safe(runtime).then_some(runtime);
    let rev = short(&json!([r, id, null, runtime, null, null, null]));
    s.insert(json!({"ref":r,"kind":k,"state":state,"name":id,"rev":rev,"summary":format!("{k} {state}"),"links":links}));
}

fn find(h: &Reader<'_>, p: &Plan, s: &mut Snapshot) -> Result<()> {
    match p.kind.name {
        "session" => {
            for (id, runtime, machine, paused) in bounded(h.sessions(|r| r.index(4097))?)? {
                let state = if paused { "degraded" } else { "ok" };
                let links = vec![format!("machine:{machine}"), format!("runtime:{runtime}")];
                insert(s, "session", &id, state, &runtime, links)
            }
        }
        "call" => {
            for (id, runtime) in bounded(h.calls()?)? {
                let links = vec![format!("session:{}", h.session())];
                insert(s, "call", &id, "ok", &runtime, links)
            }
        }
        _ => {}
    }
    Ok(())
}

fn session_cards(
    h: &Reader<'_>,
    s: &mut Snapshot,
    p: &Plan,
    scope: &str,
    profile: Profile,
) -> Result<()> {
    for id in &p.inputs.sessions {
        let found = h.sessions(|r| {
            Ok(if r.visible(id)? {
                Some(r.info(id, false)?)
            } else {
                None
            })
        })?;
        let Some(info) = found else { continue };
        let (machine, runtime) = (&info["machine"], &info["provider"]);
        let mut v = card(
            "session",
            id,
            id,
            if info["paused"] == true {
                "degraded"
            } else {
                "ok"
            },
            json!({"runtime":runtime,"status":info["status"],"queued":info["queued"]}),
            vec![
                format!("machine:{}", machine.as_str().unwrap_or_default()),
                format!("runtime:{}", runtime.as_str().unwrap_or_default()),
            ],
        );
        if p.q["facet"] == "stream" && v["ref"] == p.q["ref"] {
            scope_links(&mut v, profile);
            let binding = digest(&json!([scope, p.hash, v["ref"], v["view_rev"]]));
            let cursor = eval::resume(p, &binding)?;
            let (low, last) = h.sessions(|r| r.event_bounds(id))?;
            let (first, last) = (low.unwrap_or(1), last.unwrap_or(0));
            s.stream_bounds = Some((first, last));
            let after = cursor.map(|c| c.0).or_else(|| p.q["since"].as_u64());
            let high = cursor.map_or(last, |c| c.1);
            if high > last || after.is_some_and(|n| n.saturating_add(1) < first) {
                return Err("position_expired");
            }
            let from = after.map_or(first, |n| n.saturating_add(1));
            let rows = h.sessions(|r| r.event_positions(id, from, high, p.take))?;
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

fn call_cards(h: &Reader<'_>, s: &mut Snapshot, p: &Plan) -> Result<()> {
    if p.inputs.calls.is_empty() {
        return Ok(());
    }
    let own = h.calls()?;
    for id in &p.inputs.calls {
        if !own.iter().any(|(call, _)| call == id) {
            continue;
        }
        let r = managed::summary(&h.door.root, h.session(), id).map_err(refusal(UNAVAILABLE))?;
        s.insert(card(
            "call",
            id,
            id,
            "ok",
            json!({"runtime":r["provider"],"status":r["state"]}),
            vec![format!("session:{}", h.session())],
        ));
    }
    Ok(())
}

fn machines(h: &Reader<'_>, s: &mut Snapshot, p: &Plan) {
    let sources = &h.door.sources;
    for m in &p.inputs.machines {
        let id = m["id"].as_str().unwrap_or_default();
        let connected = m["connected"] == true;
        s.insert(card(
            "machine",
            id,
            sources.machine_name(m),
            state(connected),
            json!({"connected":connected,"schedulable":m["schedulable"],"sessions":m["active_sessions"]}),
            vec![],
        ));
        if !p.cost.kinds.contains("workspace") {
            continue;
        }
        for w in sources.projects.iter().filter(|w| w["machine"] == id) {
            let name = w["project"].as_str().unwrap_or_default();
            s.insert(card(
                "workspace",
                &format!("{id}:{name}"),
                name,
                state(connected),
                json!({"available":connected}),
                vec![format!("machine:{id}")],
            ));
        }
    }
}

fn models() -> Result<&'static serde_json::Map<String, Value>> {
    // Family and vendor from models/models.json of the old tree.
    static MODELS: LazyLock<Option<Value>> =
        LazyLock::new(|| serde_json::from_str(include_str!("models.json")).ok());
    MODELS
        .as_ref()
        .and_then(Value::as_object)
        .ok_or(UNAVAILABLE)
}

pub(super) fn load(h: &Reader<'_>, p: &Plan, scope: &str, profile: Profile) -> Result<Snapshot> {
    let mut s = Snapshot::default();
    for row in &p.inputs.catalog {
        s.insert(row.clone());
    }
    let kinds = &p.cost.kinds;
    if p.index_find(p.kind.name) {
        find(h, p, &mut s)?;
    }
    session_cards(h, &mut s, p, scope, profile)?;
    call_cards(h, &mut s, p)?;
    if kinds.contains("account") {
        for (id, a) in &h.door.sources.accounts {
            let (label, ready, eligible) = reads::accounts::state(&h.door.sources, id, a);
            s.insert(card(
                "account",
                id,
                label,
                state(ready),
                json!({"provider":a.provider,"eligible":eligible,"ready":ready}),
                vec![],
            ));
        }
    }
    machines(h, &mut s, p);
    for a in &p.inputs.automations {
        // An edited one waits for its approval and nothing older runs.
        let revision = a.revision.to_string();
        let pending = a.state == "pending";
        let (active, waiting) = if pending {
            (None, Some(&revision))
        } else {
            (Some(&revision), None)
        };
        let mut row = card(
            "automation",
            &a.id,
            &a.title,
            match a.state.as_str() {
                "active" => "ok",
                "archived" => "archived",
                _ => "blocked",
            },
            json!({"status":a.state,"active_revision":active,"pending_revision":waiting,"approval_pending":pending}),
            vec![],
        );
        row["rev"] = json!(short(&json!([a.id, active, waiting])));
        s.insert(row);
    }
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

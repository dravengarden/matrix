//! The remaining reads of the old catalogue: what one session has behind it,
//! the folders, the Machines, the projects and the settings. They answer from
//! what the page and the other reads show, to the same person.
use super::{
    Door, Operation, accounts,
    copies::reading,
    errors::{Error, argument, only_keys, text},
    page::{self, Answer, Ask, Read, limit, query, read},
    through,
};
use crate::{
    host::mcp::reads::{configuration, usage},
    join::calls::managed,
};
use serde_json::{Value, json};
use service_core::host::{
    account_names::Names,
    mcp::reads::{accounts::state as sign_in, machines},
};
use service_wire::preferences::ToolRead;
use sha2::{Digest, Sha256};

macro_rules! looks {
    ($name:literal, $input:literal, $answer:expr) => {
        (read($name, $input), |door: Door, input: Value| -> Answer {
            Box::pin(async move { $answer(&door, &input).await })
        })
    };
}

pub(super) const READS: &[(Operation, Read)] = &[
    looks!("agents.get", "{id:string}; inspect an owned Agent", agent),
    looks!(
        "sessions.reload_plan",
        "{session_id:string}; update is the installed release that the session does not run yet, with whether it is scheduled; null: none. automatic is its own choice of sessions.update_policy, null: the one for all",
        reload_plan
    ),
    looks!(
        "sessions.config_revert",
        "{session_id:string}; values: what the worker still uses of the settings that were changed since the last sent message; empty once a message is sent. sessions.config_revert_restore sets them back",
        replaced
    ),
    looks!(
        "sessions.context",
        "{session_id:string}; context links, revision, pending fresh-agent selection and last send receipt; no worker starts",
        context
    ),
    looks!(
        "sessions.lineage",
        "{session_id:string}; ordered ancestor lineage hops, nearest first, each with its session and how this one came from it (copy, continuation, call), and the sessions that came from this one",
        lineage
    ),
    looks!(
        "sessions.questions",
        "{session_id:string,query?:{before?:number,limit?:number}}; index of the messages of the conversation, newest first, default 50, at most 200; page is the number for sessions.question and next the one for before, null at the first message. The numbers have gaps",
        questions
    ),
    looks!(
        "sessions.question",
        "{session_id:string,page:string}; one message of that index with its text and what became of it. The answer is in sessions.history",
        question
    ),
    looks!(
        "sessions.calls",
        "{session_id:string,query?:{before?:string}}; its calls and reviews, newest first, 100 on a page, with the state, preset and usage of each. before is next_before of the page before. Their text is in sessions.history(child)",
        calls
    ),
    looks!("sessions.call", "{session_id:string,call:string}", call),
    looks!(
        "sessions.sol_delegation",
        "{session_id:string}; retired read-only compatibility view of the calling session; no new Sol preference or prompt guidance",
        sol
    ),
    looks!(
        "tools.defaults",
        "{}; what the owner chose for all sessions of an agent: calls and memory",
        defaults
    ),
    looks!(
        "tools.session",
        "{session_id:string}; override: its own rules, which can only take away from defaults",
        tools
    ),
    looks!(
        "tools.capabilities",
        "{session_id:string}; access mode and the switches of the old Matrix that exist here",
        capabilities
    ),
    looks!(
        "tools.resources",
        "{}; the Skills and MCP servers shared between agents, and which agent has them. There are none of these here",
        resources
    ),
    looks!(
        "plugins.installations",
        "{machine:string}; the components that the Machine last reported",
        installations
    ),
    looks!(
        "plugins.catalog",
        "{}; the component release of this service and every component that a Machine reported, with its Machines. on_offer has the releases that plugins.install takes (its digest is artifact_digest), authentications which account of a provider is signed in",
        components
    ),
    looks!("folders.list", "{}", folders),
    looks!(
        "sync.read",
        "{state:'title'|'order'|'workspace-order'|'folders'}; the titles, one of the orders or the folders as sync.apply changes them. The queue of a session is in sessions.queue",
        super::sync::read
    ),
    looks!("folders.defaults", "{folder:string}", folder),
    looks!(
        "machines.health",
        "{machine:string}; the connection, its release and its load",
        health
    ),
    looks!(
        "machines.durable_state",
        "{machine:string}; the sessions of the Machine and whether they have a worker",
        durable
    ),
    looks!(
        "machines.maintenance",
        "{}; the Machines with release and load. Service configuration decides on sleep and updates for all of them, see configuration.service",
        maintenance
    ),
    looks!(
        "projects.policies",
        "{}; a session works on the Machine of its project. Nothing else can be chosen",
        policies
    ),
    looks!("projects.placements", "{machine:string}", placements),
    looks!(
        "configuration.service",
        "{}; persisted Service file: revision for configuration.service_set and its values; fields are the values in effect and where each comes from",
        service
    ),
    looks!(
        "usage.activity",
        "{account:string,query?:{window?:string,model?:string,agent?:string,from_ms?:number,to_ms?:number}}; what the turns of the account used since its present sign-in. window 1h..30d, default 24h, or an exact range of at most 30 days; by hour up to a day, else by day. agent is a comma-separated filter and accepts the Agent of the account. The model of a turn is not recorded for an account, so a model filter is refused. latest has the last report and the fixed windows, as usage.read(account,{section:'activity'})",
        activity
    ),
    looks!(
        "usage.logs",
        "{}; the last and the next read of the limits of each account, and whether it failed. Earlier reads and the resets of an account are not kept as a log",
        logs
    ),
    looks!(
        "documents.history",
        "{id:string}; metadata index; content only through history_snapshot",
        history
    ),
    looks!(
        "documents.history_snapshot",
        "{id:string,revision:string}",
        snapshot
    ),
];

async fn agent(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["id"])?;
    let id = text(input, "id")?;
    let caller = &door.binding.launch.session_id;
    let all = door.root.own_agents(caller).map_err(|_| "unavailable")?;
    all.into_iter()
        .find(|agent| agent["id"] == id)
        .ok_or_else(|| "not_found".into())
}

/// The rows of the list and the one that is meant.
async fn named(door: &Door, input: &Value) -> Result<(Value, Vec<Value>), Error> {
    let session = text(input, "session_id")?;
    let all = page::sessions(door).await?;
    let row = all.iter().find(|s| s["session"] == session).cloned();
    Ok((row.ok_or("not_found")?, all))
}

async fn reload_plan(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["session_id"])?;
    let (row, _) = named(door, input).await?;
    let update = &row["update"];
    Ok(json!({"session_id":row["session"],"update":update,
        "upgrade_available":!update.is_null(),"target_version":update["version"],"target_digest":update["target"],
        "automatic":row["automatic"],"activity":row["activity"],"start":row["start"]}))
}

/// The worker takes a choice over only before its next prompt. Until then the
/// value it reports is the one before the change.
async fn replaced(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["session_id"])?;
    let (row, _) = named(door, input).await?;
    Ok(json!({"revision":row["order"].as_u64().unwrap_or(0),"values":before(&row)}))
}

fn before(row: &Value) -> Value {
    let options = row["options"].as_array().into_iter().flatten();
    let changed = options.filter_map(|option| {
        let (id, now) = (option["id"].as_str()?, &option["currentValue"]);
        let wish = match id {
            "mode" => &row["mode"],
            _ => &option["nextValue"],
        };
        (!now.is_null() && !wish.is_null() && now != wish).then(|| (id.to_owned(), now.clone()))
    });
    Value::Object(changed.collect())
}

#[test]
fn only_what_waits_for_the_next_prompt_can_be_set_back() {
    let row = json!({"mode":"read-only","options":[{"id":"mode","currentValue":"default"},
        {"id":"model","currentValue":"small","nextValue":"large"},
        {"id":"reasoning_effort","currentValue":"low","nextValue":"low"},{"id":"other","currentValue":"x"}]});
    assert_eq!(before(&row), json!({"mode":"default","model":"small"}));
    assert_eq!(before(&Value::Null), json!({}));
}

async fn context(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["session_id"])?;
    let (row, _) = named(door, input).await?;
    let session = row["session"].as_str().unwrap_or_default();
    let now = door.root.hand_over(reading(session), None).await;
    let now = now.map_err(|_| "unavailable")?;
    let mut now = serde_json::to_value(now).map_err(|_| "unavailable")?;
    let links = door.root.links(session).map_err(|_| "unavailable")?;
    now["links"] =
        json!({"sources":links.sources,"waiting":!links.claimed && !links.sources.is_empty()});
    Ok(now)
}

/// The session from which this one came, and how.
fn origin(row: &Value) -> Option<(&str, &str)> {
    [
        (&row["forked"]["session"], "copy"),
        (&row["continued_from"], "continuation"),
        (&row["parent"], "call"),
    ]
    .into_iter()
    .find_map(|(id, how)| Some((id.as_str()?, how)))
}

async fn lineage(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["session_id"])?;
    let (row, all) = named(door, input).await?;
    let find = |id: &str| all.iter().find(|s| s["session"] == id);
    let (mut hops, mut now) = (Vec::new(), &row);
    while let Some((from, how)) = origin(now) {
        let known = find(from);
        hops.push(
            json!({"session_id":from,"how":how,"available":known.is_some(),
            "before_seq":now["forked"]["before"],"title":known.map(|s| &s["title"])}),
        );
        match known {
            // A circle cannot be made, but an answer has an end in any case.
            Some(next) if hops.len() < 64 => now = next,
            _ => break,
        }
    }
    let children: Vec<_> = all
        .iter()
        .filter_map(|s| {
            let (from, how) = origin(s)?;
            (row["session"] == from)
                .then(|| json!({"session_id":s["session"],"how":how,"title":s["title"]}))
        })
        .collect();
    Ok(json!({"session_id":row["session"],"ancestors":hops,"children":children}))
}

/// Away from the network thread, in the name of the owner of this session.
async fn rows<T: Send + 'static>(
    door: &Door,
    look: impl FnOnce(&crate::join::Joined, &str) -> anyhow::Result<T> + Send + 'static,
) -> Result<T, Error> {
    page::owner(door)?;
    let (root, caller) = (door.root.clone(), door.binding.launch.session_id.clone());
    let found = accounts::aside(move || look(&root, &caller)).await;
    found.map_err(|error| match error.to_string().as_str() {
        "missing session" => "not_found".into(),
        _ => "unavailable".into(),
    })
}

async fn questions(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["session_id", "query"])?;
    let wrapped = match input.get("query") {
        Some(query) => json!({"query":query}),
        None => json!({}),
    };
    let q = query(&wrapped, &["before", "limit"])?;
    let limit = limit(&q, 50, 200)?;
    let before = match q.get("before") {
        None => None,
        Some(n) => Some(
            n.as_u64()
                .ok_or_else(|| argument("before must be a page number"))?,
        ),
    };
    let session = text(input, "session_id")?.to_owned();
    let (found, next) = rows(door, move |root, caller| {
        root.numbered_before(caller, &session, before, limit)
    })
    .await?;
    let pages: Vec<_> = found
        .into_iter()
        .map(|(n, entry)| {
            let text: String = entry.text.chars().take(160).collect();
            let state = serde_json::to_value(&entry.state).unwrap_or_default();
            json!({"page":n.to_string(),"prompt":entry.prompt,"state":state["tag"],"text":text})
        })
        .collect();
    Ok(json!({"pages":pages,"next":next,"next_before_seq":next}))
}

async fn question(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["session_id", "page"])?;
    let n: u64 = text(input, "page")?
        .parse()
        .map_err(|_| argument("page must be a page number of sessions.questions"))?;
    let session = text(input, "session_id")?.to_owned();
    let found = rows(door, move |root, caller| root.numbered(caller, &session, n)).await?;
    let entry = found.ok_or("not_found")?;
    serde_json::to_value(entry).map_err(|_| "unavailable".into())
}

async fn calls(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["session_id", "query"])?;
    let query = input.get("query").cloned().unwrap_or_else(|| json!({}));
    only_keys(&query, &["before"])?;
    let before = query.get("before").map(|_| text(&query, "before"));
    let before = before.transpose()?.map(str::to_owned);
    let (row, all) = named(door, input).await?;
    let (root, parent) = (
        door.root.clone(),
        row["session"].as_str().unwrap_or_default().to_owned(),
    );
    let page = move || managed::page(&root, &parent, before.as_deref(), 100);
    let page = tasks::blocking(page).await;
    let mut page = page.map_err(|_| "unavailable")?.map_err(|_| "not_found")?;
    for call in page["calls"].as_array_mut().into_iter().flatten() {
        let child = all
            .iter()
            .find(|s| s["session"] == call["child_session_id"]);
        call["title"] = child.map_or(Value::Null, |s| s["title"].clone());
        call["notice_delivery"] = child.map_or(Value::Null, |s| s["call"]["notice"].clone());
    }
    page["schema"] = json!(1);
    Ok(page)
}

async fn call(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["session_id", "call"])?;
    let id = text(input, "call")?.to_owned();
    let (row, all) = named(door, input).await?;
    let (root, parent) = (
        door.root.clone(),
        row["session"].as_str().unwrap_or_default().to_owned(),
    );
    let read = move || managed::summary(&root, &parent, &id);
    let mut call = tasks::blocking(read)
        .await
        .map_err(|_| "unavailable")?
        .map_err(|_| "not_found")?;
    let child = all
        .iter()
        .find(|s| s["session"] == call["child_session_id"]);
    call["title"] = child.map_or(Value::Null, |s| s["title"].clone());
    let notice = child.map_or(Value::Null, |s| s["call"]["notice"].clone());
    Ok(json!({"schema":1,"call":call,"notice_delivery":notice}))
}

async fn sol(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["session_id"])?;
    if text(input, "session_id")? != door.binding.launch.session_id {
        return Err("not_owner".into());
    }
    Ok(json!({"enabled":false,"revision":0,"retired":true}))
}

async fn defaults(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &[])?;
    let caller = &door.binding.launch.session_id;
    let all = door.root.shared_tools(caller).map_err(|_| "unavailable")?;
    Ok(json!({"agents":all}))
}

async fn tools(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["session_id"])?;
    let (row, _) = named(door, input).await?;
    let caller = &door.binding.launch.session_id;
    let ask = ToolRead {
        session: row["session"].as_str().unwrap_or_default().into(),
        change: None,
    };
    let own = door.root.session_tools(caller, ask, None);
    let own = own.map_err(|_| "not_found")?;
    let all = door.root.shared_tools(caller).map_err(|_| "unavailable")?;
    let base = all.into_iter().find(|base| base.provider == own.provider);
    Ok(json!({"session_id":own.session,"provider":own.provider,
        "revision":own.revision,"override":own.rules,"defaults":base}))
}

async fn capabilities(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["session_id"])?;
    let (row, _) = named(door, input).await?;
    Ok(
        json!({"session_id":row["session"],"mode":row["mode"],"revision":0,
        "effective":{"swarm":false,"code_reads":false,"code_extras":false,"post_edit":"off"}}),
    )
}

async fn folders(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &[])?;
    let all = page::get(door, "/v1/folders").await?;
    Ok(json!({"revision":all["revision"],"folders":all["folders"],"places":all["places"]}))
}

async fn folder(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["folder"])?;
    let id = text(input, "folder")?;
    let all = page::get(door, "/v1/folders").await?;
    let all = all["folders"].as_array().cloned().unwrap_or_default();
    let find = |id: &str| all.iter().find(|folder| folder["id"] == id);
    let first = find(id).ok_or("not_found")?;
    // The nearest folder that says something about a field counts.
    let mut values = serde_json::Map::new();
    let (mut now, mut steps) = (Some(first), 0);
    while let Some(folder) = now.filter(|_| steps < 64) {
        for one in folder["defaults"].as_array().into_iter().flatten() {
            let field = one["field"].as_str().unwrap_or_default();
            values
                .entry(field)
                .or_insert_with(|| json!({"value":one["value"],"folder":folder["id"]}));
        }
        steps += 1;
        now = folder["parent"].as_str().and_then(find);
    }
    Ok(json!({"folder":id,"own":first["defaults"],"effective":values}))
}

async fn machine_rows(door: &Door) -> Result<Vec<Value>, Error> {
    let mut all = page::get(door, "/v1/settings/machines").await?;
    match all["machines"].take() {
        Value::Array(rows) => Ok(rows),
        _ => Err("unavailable".into()),
    }
}

async fn machine_row(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["machine"])?;
    let id = text(input, "machine")?;
    let mut rows = machine_rows(door).await?.into_iter();
    rows.find(|row| row["machine"] == id)
        .ok_or_else(|| "not_found".into())
}

async fn health(door: &Door, input: &Value) -> Result<Value, Error> {
    let row = machine_row(door, input).await?;
    let ask = json!({"id":row["machine"],"section":"resources","path":"","limit":200});
    let seen = through(door, &machines::FAMILY, "machines.read", ask).await;
    Ok(
        json!({"machine":row["machine"],"connected":row["connected"],
        "since_ms":row["since_ms"],"release":row["version"],"generation":row["generation"],
        "workers":{"used":row["used"],"maximum":row["maximum"]},
        "resources":seen.map(|seen| seen["page"]["data"].clone()).unwrap_or_default()}),
    )
}

async fn durable(door: &Door, input: &Value) -> Result<Value, Error> {
    let row = machine_row(door, input).await?;
    let id = row["machine"].as_str().unwrap_or_default();
    let sessions: Vec<_> = page::sessions(door)
        .await?
        .into_iter()
        .filter(|s| {
            let session = s["session"].as_str().unwrap_or_default();
            door.root.machine_at(session).ok().flatten().as_deref() == Some(id)
        })
        .map(|s| {
            json!({"session_id":s["session"],"activity":s["activity"],"start":s["start"],
                "queued":s["queued"],"worker":s["worker"]["state"]})
        })
        .collect();
    Ok(json!({"machine":id,"connected":row["connected"],"sessions":sessions}))
}

async fn maintenance(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &[])?;
    Ok(json!({"machines":machine_rows(door).await?,"overrides":{}}))
}

async fn policies(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &[])?;
    let mut all = std::collections::BTreeMap::<&str, Vec<&Value>>::new();
    for project in &door.sources.projects {
        let machine = project["machine"].as_str().unwrap_or_default();
        all.entry(machine).or_default().push(&project["project"]);
    }
    let rows: Vec<_> = all
        .into_iter()
        .map(|(machine, projects)| {
            json!({"machine":machine,"projects":projects,
                "policy":{"agent_mode":"local","hosts_projects":true,"remote_targets":[]}})
        })
        .collect();
    Ok(json!({"policies":rows}))
}

async fn placements(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["machine"])?;
    let machine = text(input, "machine")?;
    let rows: Vec<_> = door
        .sources
        .projects
        .iter()
        .filter(|p| p["machine"] == machine)
        .map(|p| {
            json!({"project":p["project"],"cwd":p["path"],"machine_id":machine,
                "runtime_machine_id":machine})
        })
        .collect();
    if rows.is_empty() {
        return Err("not_found".into());
    }
    Ok(json!({"placements":rows}))
}

async fn resources(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &[])?;
    let caller = &door.binding.launch.session_id;
    let agents = door.root.own_agents(caller).map_err(|_| "unavailable")?;
    let bindings: serde_json::Map<_, _> = agents
        .iter()
        .filter_map(|agent| {
            let id = agent["id"].as_str()?.to_owned();
            Some((id, json!({"revision":agent["revision"],"resources":[]})))
        })
        .collect();
    Ok(json!({"resources":[],"bindings":bindings}))
}

async fn installations(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["machine"])?;
    let machine = text(input, "machine")?;
    let peers = door.peers.upgrade().ok_or("unavailable")?;
    match peers.components().remove(machine) {
        None => Err("not_found".into()),
        // It never connected since the service started.
        Some(None) => Err("unavailable".into()),
        Some(Some(rows)) => Ok(json!(rows)),
    }
}

async fn components(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &[])?;
    let peers = door.peers.upgrade().ok_or("unavailable")?;
    let about = page::get(door, "/v1/settings/upgrades").await?;
    let about = about["about"].as_str().unwrap_or_default();
    let (version, digest) = about.split_once(' ').ok_or("unavailable")?;
    let mut plugins = std::collections::BTreeMap::new();
    let mut silent = Vec::new();
    for (machine, rows) in peers.components() {
        let Some(rows) = rows else {
            silent.push(machine);
            continue;
        };
        for row in rows {
            let key = (row.plugin_id.clone(), row.generation_digest.clone());
            let entry = plugins.entry(key).or_insert_with(|| {
                json!({"plugin_id":row.plugin_id,"plugin_version":row.plugin_version,
                    "plugin_kind":row.plugin_kind,"generation_digest":row.generation_digest,
                    "contract_fingerprint":row.contract_fingerprint,"machines":[]})
            });
            if let Some(machines) = entry["machines"].as_array_mut() {
                machines.push(json!({"machine":machine,"state":row.state}));
            }
        }
    }
    let names = Names::now(&door.root).map_err(|_| "unavailable")?;
    let sign_ins: Vec<_> = door
        .sources
        .accounts
        .iter()
        .map(|(id, account)| {
            json!({"provider_id":account.provider,"account_id":id,
                "account_label":door.sources.label(&names, id),"ready":sign_in(account).0})
        })
        .collect();
    Ok(
        json!({"component_release":format!("Service sha256:{digest}"),"service_version":version,
        "plugins":plugins.into_values().collect::<Vec<_>>(),"machines_without_report":silent,
        "on_offer":peers.extensions_on_offer(),"authentications":sign_ins}),
    )
}

async fn service(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &[])?;
    let ask = json!({"scope":"service","path":"/fields","limit":200});
    let now = through(door, &configuration::FAMILY, "configuration.read", ask).await?;
    let sources = door.sources.clone();
    let file = tasks::blocking(move || sources.service_file())
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or("unavailable")?;
    Ok(json!({"revision":file["revision"],"values":file["values"],"fields":now["page"]["data"]}))
}

async fn activity(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["account", "query"])?;
    let account = text(input, "account")?;
    let nothing = json!({});
    let q = match &input["query"] {
        Value::Null => &nothing,
        q => q,
    };
    only_keys(q, &["window", "model", "agent", "from_ms", "to_ms"])?;
    let known = door.sources.accounts.get(account).ok_or("not_found")?;
    let agents = page::filter(q, "agent", &[known.provider.as_str()])?;
    if page::filter(q, "model", &[])?.is_some() {
        return Err(argument(
            "the model of a turn is not recorded for an account; sessions.cache_metrics has by_model for one session",
        ));
    }
    let time = page::span(q, "24h", 60, 30 * 1440)?;
    let ask = json!({"account":account,"section":"activity","path":"","limit":200});
    let latest = through(door, &usage::FAMILY, "usage.read", ask).await?;
    let mut all = used(door, account, &time).await?;
    all["account"] = json!(account);
    all["window"] = time.window;
    all["filters"] = json!({"agents":agents.unwrap_or_default(),"models":[]});
    all["latest"] = latest["page"]["data"].clone();
    Ok(all)
}

/// What the turns of an account used within a time.
pub(super) async fn used(door: &Door, account: &str, time: &page::Span) -> Result<Value, Error> {
    let asked = Ask {
        path: "/v1/settings/usage-range".into(),
        body: None,
        reads: "",
        headers: vec![
            (service_core::http::READS, account.to_owned()),
            ("matrix-range", format!("{}-{}", time.from, time.to)),
        ],
    };
    page::with(door, asked).await
}

async fn logs(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &[])?;
    let asked = Ask {
        path: "/v1/settings/usage".into(),
        body: None,
        reads: "",
        headers: vec![
            ("matrix-refresh", "state".into()),
            ("matrix-quota", "limits".into()),
        ],
    };
    let all = page::with(door, asked).await?;
    let rows: Vec<_> = all["usage"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| json!({"account":row["label"],"refresh":row["refresh"]}))
        .collect();
    Ok(json!({"accounts":rows}))
}

/// A document of the owner. The page names the person beside its request.
async fn library(door: &Door, path: String) -> Result<Value, Error> {
    let owner = page::owner(door)?;
    let name = Sha256::digest(format!("matrix.gui.off:{owner}"));
    let asked = Ask {
        path,
        body: None,
        reads: "",
        headers: vec![("matrix-library", format!("{name:x}"))],
    };
    page::with(door, asked).await
}

/// An id that is one part of a path.
fn part<'a>(input: &'a Value, key: &str) -> Result<&'a str, Error> {
    let id = text(input, key)?;
    if crate::id(key, id).is_err() {
        return Err(argument(format!("{key} must be an id string")));
    }
    Ok(id)
}

async fn history(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["id"])?;
    let id = part(input, "id")?;
    let base = format!("/v1/drafts/library/{id}");
    library(door, base.clone()).await?;
    let all = library(door, format!("{base}/history/index")).await?;
    Ok(json!({"id":id,"revisions":all}))
}

async fn snapshot(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["id", "revision"])?;
    let id = part(input, "id")?;
    let rev: u64 = text(input, "revision")?
        .parse()
        .map_err(|_| argument("revision must be a number of documents.history, as a string"))?;
    library(door, format!("/v1/drafts/library/{id}/history/{rev}")).await
}

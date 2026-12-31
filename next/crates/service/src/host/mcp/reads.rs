//! Observations only. Revalidate the worker and the owner inside the read.
use super::{
    Ask, Door, Family, Mode, answer,
    calls::window::{arg_chars, arg_str, arg_u64, explicit_arg, only_keys, page_limit},
    help::Topic,
};
use machine_link::{Session, View};
use rusqlite::{OptionalExtension, Transaction};
use serde_json::{Value, json};

mod json_reads;

type Read = Result<Value, String>;
struct Reader<'a> {
    door: &'a Door,
    owner: &'a str,
    tx: &'a Transaction<'a>,
    machines: Vec<Value>,
    refresh: usage::Schedules,
}
fn answer(door: Door, ask: Ask, read: fn(&Reader, &str, &Value) -> Read) -> Value {
    if ask.operation.is_some() {
        return answer::no("invalid_operation");
    }
    let db = door.root.journal();
    if db.needs_review() {
        return answer::no("unavailable");
    }
    // Never take a Machine or account lock under the ledger lock.
    let machines = if ask.action.starts_with("machines.")
        || ask.action == "usage.diagnostics"
        || (ask.action == "preferences.get"
            && ask.arguments["scope"] == "about"
            && door.sources.about)
    {
        let Some(rows) = door
            .peers
            .upgrade()
            .and_then(|peers| peers.observed_machines().ok())
        else {
            return answer::no("unavailable");
        };
        rows
    } else {
        Vec::new()
    };
    let refresh = usage::schedules(&door.sources, &ask);
    let result = db.read_with(|tx| {
        let Some(owner) = caller(tx, &door.binding)? else {
            return Ok(Err("permission_denied".into()));
        };
        if owner != door.sources.owner {
            return Ok(Err("permission_denied".into()));
        }
        let reader = Reader {
            door: &door,
            owner: &owner,
            machines,
            refresh,
            tx,
        };
        Ok(read(&reader, &ask.action, &ask.arguments))
    });
    match result {
        Ok(Ok(value)) => answer::ok(value),
        Ok(Err(message)) => {
            answer::refused(message.split(':').next().unwrap_or("unavailable"), &message)
        }
        Err(_) => answer::no("unavailable"),
    }
}
#[derive(Default)]
pub(super) struct Sources {
    pub(super) owner: String,
    pub(super) image_preparation: tokio::sync::Mutex<()>,
    pub(super) image_generations: std::collections::BTreeSet<String>,
    names: Value,
    pins: bool,
    pub(super) resources: bool,
    pub(super) layout_write: bool,
    layout_accounts: Vec<String>,
    pub(super) drafts: bool,
    about: bool,
    code: bool,
    pub(super) projects: Vec<Value>,
    service: Value,
    everyday: crate::host::everyday::Everyday,
    usage: bool,
    quotas: Option<std::sync::Weak<crate::host::storage::Quotas>>,
    pub(super) accounts: std::collections::BTreeMap<String, accounts::Account>,
}
impl Sources {
    pub(super) fn image_login(
        &self,
        scope: &str,
    ) -> Option<std::sync::Arc<crate::host::storage::login::Login>> {
        let account = self.accounts.get(scope)?;
        if !account.enabled || account.provider != "codex" {
            return None;
        }
        account.login.as_ref()?.upgrade()
    }

    pub(super) fn machine_name<'a>(&'a self, m: &'a Value) -> &'a str {
        let id = m["id"].as_str().unwrap_or("");
        self.names["machines"][id]
            .as_str()
            .or(m["name"].as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(id)
    }
    pub(super) fn new(
        cfg: &super::Config,
        routes: &std::collections::BTreeMap<String, crate::host::storage::Route>,
        quotas: Option<std::sync::Weak<crate::host::storage::Quotas>>,
    ) -> Self {
        Self {
            owner: cfg.signin.owner.clone(),
            quotas,
            image_preparation: Default::default(),
            image_generations: cfg.image_generations.clone(),
            accounts: cfg
                .accounts
                .iter()
                .chain(cfg.account.iter().map(|a| (&cfg.scope, a)))
                .map(|(id, a)| {
                    let (provider, admitted) = a.public_state();
                    let login = routes.get(id).and_then(|route| route.current_login());
                    (
                        id.clone(),
                        accounts::Account {
                            provider: provider.into(),
                            enabled: admitted && login.is_some(),
                            login,
                            primary: *id == cfg.scope,
                        },
                    )
                })
                .collect(),
            resources: cfg.agent_resources,
            layout_write: cfg.agent_resources
                && cfg.agent_layout
                && cfg.settings_about
                && cfg.settings_layout,
            layout_accounts: cfg
                .accounts
                .iter()
                .chain(cfg.account.iter().map(|a| (&cfg.scope, a)))
                .filter(|(id, a)| {
                    !a.another_place(id)
                        && match a.public_state().0 {
                            "codex" => true,
                            "antigravity" => cfg.settings_usage && cfg.settings_quota,
                            _ => false,
                        }
                })
                .map(|(id, _)| id.clone())
                .collect(),
            drafts: cfg.draft_library,
            pins: cfg.message_pins,
            about: cfg.settings_about && cfg.settings_layout,
            code: cfg.folders && cfg.folder_defaults,
            projects: cfg
                .projects
                .iter()
                .map(|p| {
                    json!({
                        "directory":format!("workspace::{}::{}",p.machine,p.name),
                        "machine":p.machine,"project":p.name,"path":p.source_path
                    })
                })
                .collect(),
            everyday: cfg.everyday.clone(),
            service: json!({
                "idle_hibernate_ms":cfg.idle_hibernate_ms,
                "session_options":cfg.session_options,"message_pins":cfg.message_pins,
                "draft_library":cfg.draft_library,"folders":cfg.folders
            }),
            usage: cfg.settings_usage,
            names: json!(cfg.display_names),
        }
    }
}

macro_rules! family {
 ($name:literal, [$($op:literal),+], $open:expr, $sdk:expr) => {
 pub(in crate::host::mcp) const FAMILY: Family=Family{
 operations:&[$($op),+],receipts:None,open:|door|door.policy.mode!=Mode::List && ($open)(door),
 answer:|door,ask|Box::pin(async move {answer(door,ask,read)}),
 };
 pub(in crate::host::mcp) const TOPIC:Topic=Topic{name:$name,open:FAMILY.open,value:|_|json!({"types":$sdk}),actions:|_|String::new(),cards:&[]};
 }
}
// Families
pub(super) mod accounts;
pub(super) mod automations;
pub(super) mod configuration;
pub(super) mod docs;
pub(super) mod documents;
pub(super) mod machines;
pub(super) mod models;
pub(super) mod preferences;
pub(super) mod skills;
pub(super) mod usage;
fn binding(tx: &Transaction<'_>, id: &str) -> anyhow::Result<Option<View>> {
    let raw: Option<Vec<u8>> = tx
        .query_row("SELECT body FROM link_views WHERE session=?", [id], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(raw.map(|b| serde_json::from_slice(&b)).transpose()?)
}

// As in the old system, neither a mute nor an open issue refuses a read.
// The caller also checks ownership and system status.
fn registration(tx: &Transaction<'_>, id: &str) -> anyhow::Result<Option<Value>> {
    let raw: Option<Vec<u8>> = tx
        .query_row(
            "SELECT registration FROM service_sessions WHERE session=?1
        AND NOT EXISTS(SELECT 1 FROM service_trash WHERE session=?1)",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw.map(|b| serde_json::from_slice(&b)).transpose()?)
}

pub(super) fn caller(tx: &Transaction<'_>, worker: &Session) -> anyhow::Result<Option<String>> {
    let id = &worker.launch.session_id;
    let Some(v) = binding(tx, id)? else {
        return Ok(None);
    };
    if v.binding != *worker
        || worker.worker.is_none()
        || worker.launch.system
        || v.exited
        || v.held
        || v.crashed
        || v.worker_fault
        || v.unreachable
        || v.uncertain_effect
    {
        return Ok(None);
    }
    let mut ending = tx.prepare(
        "SELECT 1 FROM service_ends WHERE session=?1 AND epoch=?2
         UNION ALL SELECT 1 FROM service_cleared WHERE session=?1 AND epoch=?2 AND done=0",
    )?;
    if ending.exists((id, worker.epoch))? {
        return Ok(None);
    }
    let Some(reg) = registration(tx, id)? else {
        return Ok(None);
    };
    if reg["provider"] != worker.launch.provider {
        return Ok(None);
    }
    Ok(reg["owner"]["Person"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 512)
        .map(str::to_owned))
}

fn optional_bool(args: &Value, key: &str) -> Result<bool, String> {
    match args.get(key) {
        None => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(format!("invalid_argument: {key} must be a boolean")),
    }
}
fn after_id(args: &Value) -> Result<Option<&str>, String> {
    args.get("after")
        .map(|_| arg_str(args, "after"))
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::mcp::sessions::tests::{fixture_of, invoke};

    // The person is asked to look at an open issue. The agent reads on.
    #[tokio::test]
    async fn a_mute_or_an_open_issue_refuses_no_read_and_trash_does() -> anyhow::Result<()> {
        let (_dir, mut door) = fixture_of("n-parent")?;
        door.sources = std::sync::Arc::new(Sources {
            owner: "me".into(),
            about: true,
            ..Default::default()
        });
        door.root.journal().write_with(|tx| {
            tx.execute_batch(
                "INSERT INTO service_muted VALUES('n-parent');
                 INSERT INTO service_unbound VALUES(1,'n-parent','w',1);
                 INSERT INTO service_answer_refusals(session,worker,position)
                  VALUES('n-parent','w',1);",
            )?;
            Ok(())
        })?;
        let reads = [
            ("accounts.list", json!({})),
            ("configuration.read", json!({"scope":"mcp"})),
            ("preferences.schema", json!({})),
        ];
        for (op, args) in &reads {
            let read = invoke(&door, op, args.clone()).await;
            assert_eq!(read["state"], "ok", "{op} {read}");
        }
        door.root.journal().write_with(|tx| {
            tx.execute("INSERT INTO service_trash VALUES('n-parent',1)", [])?;
            Ok(())
        })?;
        for (op, args) in &reads {
            let read = invoke(&door, op, args.clone()).await;
            assert_eq!(read["error"]["code"], "permission_denied", "{op} {read}");
        }
        Ok(())
    }
}

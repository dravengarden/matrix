//! Observations only. Revalidate the worker and the owner inside the read.
use super::{
    Ask, Door, Family, Mode, answer,
    calls::window::{arg_chars, arg_str, arg_u64, explicit_arg, only_keys, page_limit},
    help::Topic,
};
use crate::{host::account_names::Names, join::calls::images::Target};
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
    given: Names,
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
            given: Names::read(tx)?,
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
pub struct Sources {
    pub owner: String,
    pub image_preparation: tokio::sync::Mutex<()>,
    pub image_generations: std::collections::BTreeSet<String>,
    pub image_own_account: bool,
    names: Value,
    pins: bool,
    pub resources: bool,
    pub layout_write: bool,
    layout_accounts: Vec<String>,
    pub drafts: bool,
    about: bool,
    pub code: bool,
    pub projects: Vec<Value>,
    service: Value,
    everyday: crate::host::everyday::Everyday,
    usage: bool,
    quotas: Option<std::sync::Weak<crate::host::storage::Quotas>>,
    pub accounts: std::collections::BTreeMap<String, accounts::Account>,
}
impl Sources {
    #[cfg(feature = "mcp-fixture")]
    pub fn fixture(owner: &str, about: bool, service: Value) -> Self {
        Self {
            owner: owner.into(),
            about,
            service,
            ..Default::default()
        }
    }
    #[cfg(feature = "mcp-fixture")]
    pub fn reload(&self, change: &matrix_config::Report) -> bool {
        self.everyday.handle().reload(change).is_some()
    }

    /// The persisted Service file with its revision.
    pub fn service_file(&self) -> anyhow::Result<Value> {
        self.everyday.saved()
    }

    /// Change it. Both may wait for a file lock and belong on a blocking thread.
    pub fn change_service_file(
        &self,
        expected: &str,
        changes: &Value,
        allowed: impl FnOnce() -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        self.everyday.save(expected, changes, allowed)
    }

    fn image_login(
        &self,
        scope: &str,
    ) -> Option<std::sync::Arc<crate::host::storage::login::Login>> {
        let account = self.accounts.get(scope)?;
        if !account.enabled || account.provider != "codex" {
            return None;
        }
        account.login.as_ref()?.upgrade()
    }

    pub fn machine_name<'a>(&'a self, m: &'a Value) -> &'a str {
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
            image_own_account: cfg.image_own_account,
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
                            named: a.one_sign_in.clone().filter(|_| a.another_place(id)),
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
 pub const FAMILY: Family=Family{
 operations:&[$($op),+],receipts:None,open:|door|door.policy.mode!=Mode::List && ($open)(door),
 answer:|door,ask|Box::pin(async move {answer(door,ask,read)}),
 };
 pub const TOPIC:Topic=Topic{name:$name,open:FAMILY.open,value:|_|json!({"types":$sdk}),actions:|_|String::new(),cards:&[]};
 }
}
// Families
pub mod accounts;
pub mod automations;
pub mod calls;
pub mod configuration;
pub mod docs;
pub mod documents;
pub mod machines;
pub mod models;
pub mod preferences;
pub mod skills;
pub mod usage;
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

impl super::Door {
    /// The Codex account that draws for this worker. A Codex session has only
    /// its own one. For Antigravity it is the one Codex account with the same
    /// project on the same Machine. Accounts count before their sign-in does:
    /// another account never takes the place of one that is signed out.
    pub fn image_target(
        &self,
        rows: &[machine_wire::PluginInventory],
    ) -> Result<Target, &'static str> {
        const UNSUPPORTED: &str = "unsupported_capability";
        let launch = &self.binding.launch;
        let allowed = |generation: &str| self.sources.image_generations.contains(generation);
        if launch.provider == "codex" {
            let account = &self.binding.account;
            return (allowed(&launch.provider_generation_digest)
                && self
                    .sources
                    .image_login(account)
                    .is_some_and(|login| login.image_ready(&self.machine, launch, rows)))
            .then(|| Target {
                account: account.clone(),
                generation: launch.provider_generation_digest.clone(),
            })
            .ok_or(UNSUPPORTED);
        }
        let mut drawers = self.sources.accounts.keys().filter_map(|account| {
            let login = self.sources.image_login(account)?;
            (login.image_account(&self.machine) && self.root.draws_for(&launch.session_id, account))
                .then_some((account, login))
        });
        let (account, login) = drawers.next().ok_or(UNSUPPORTED)?;
        if drawers.next().is_some() {
            return Err("image_account_ambiguous");
        }
        let generation = login.image_target(&self.machine, rows)?;
        if !allowed(generation) {
            return Err(UNSUPPORTED);
        }
        Ok(Target {
            account: account.clone(),
            generation: generation.into(),
        })
    }
}

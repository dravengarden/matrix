//! A new session that another one asked for. It belongs to the person of the
//! caller, and starts like any program: with no more rights than the caller,
//! in the places and the pace of its account.
use super::*;

/// What the caller asked for, in the words of the old Matrix.
#[derive(Clone, Default)]
pub(crate) struct Wanted {
    pub delegation: Option<Delegation>,
    pub role: Option<String>,
    pub route_preset: Option<String>,
    pub risk: Option<String>,
    pub agent: Option<String>,
    pub effort: Option<String>,
    pub provider: Option<String>,
    pub account: Option<String>,
    pub preset: Option<String>,
    pub project: Option<String>,
    pub machine: Option<String>,
    pub runtime: Option<String>,
    /// Empty for the top level. Without it the session goes beside its caller.
    pub folder: Option<String>,
    pub title: Option<String>,
    pub sources: Option<Vec<String>>,
    pub first: Option<String>,
}

impl Wanted {
    // A present but empty field stops inheritance at that folder. Admission
    // below checks inherited values just like an explicit request.
    fn in_folder(&self, tx: &Transaction<'_>, folder: &str) -> Result<Self> {
        let mut fields = Vec::new();
        let mut next = Some(folder.to_owned());
        let mut seen = BTreeSet::new();
        while let Some(id) = next {
            ensure!(seen.insert(id.clone()), "cycle in folder defaults");
            next=tx.query_row("SELECT parent FROM service_folders WHERE id=? AND id NOT IN (SELECT folder FROM service_folder_trash)",[&id],|r|r.get(0)).optional()?.flatten();
            fields.extend(folder_defaults::read(tx, &id)?.unwrap_or_default());
        }
        let default = |field| {
            fields
                .iter()
                .find(|v| v.field == field)
                .and_then(|v| v.value.clone())
        };
        let mut w = self.clone();
        w.machine = w.machine.or_else(|| default(DefaultField::Machine));
        w.runtime = w.runtime.or_else(|| default(DefaultField::RuntimeMachine));
        w.project = w.project.or_else(|| default(DefaultField::Project));
        if w.agent.is_none() && w.preset.is_none() {
            if w.provider.is_none() && w.account.is_none() {
                w.agent = default(DefaultField::DefaultAgentId);
            }
            if w.agent.is_none() {
                w.provider = w.provider.or_else(|| default(DefaultField::Provider));
                w.preset = default(DefaultField::Preset).filter(|id| {
                    self.provider
                        .as_ref()
                        .is_none_or(|p| id.split_once('/').is_some_and(|(owner, _)| owner == p))
                });
            }
        }
        if w.agent.as_deref().is_some_and(|a| a.starts_with('@')) {
            w.route_preset = default(DefaultField::Preset);
        }
        Ok(w)
    }
}

/// Nothing was stored. A code of the old Matrix, and what is wrong here.
#[derive(Debug)]
pub(crate) struct No(pub &'static str, pub Option<String>);

impl std::fmt::Display for No {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for No {}

fn no<T>(code: &'static str, detail: impl Into<String>) -> Result<T> {
    Err(No(code, Some(detail.into())).into())
}

#[derive(Clone)]
pub(crate) enum Place {
    Delegate(Delegation),
    Beside,
    In(String),
}

#[derive(Clone)]
pub(crate) struct Ready {
    request: Create,
    route: Option<routes::Pin>,
    account: String,
    place: Place,
    machine: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Delegation {
    pub planner: String,
    pub provider: String,
    pub launch: Option<machine_wire::DelegationLaunch>,
    pub goal: Option<machine_wire::DelegationGoal>,
}

impl Ready {
    pub(crate) fn provider(&self) -> &str {
        &self.request.provider
    }

    /// The result in the receipt.
    pub(crate) fn result(&self) -> Value {
        let c = &self.request;
        json!({"session_id":c.session,"provider":c.provider,"provider_account_id":self.account,
            "agent_id":c.agent.as_ref().map(|a|&a.id),"agent_revision":c.agent.as_ref().map(|a|a.revision),
            "machine_id":self.machine,"initial_prompt_id":c.first.as_ref().map(|_|&c.operation)})
    }
}

/// The worker and what it runs with.
#[derive(Default)]
pub(super) struct Choice {
    pub(super) provider: String,
    pub(super) route: Option<routes::Pin>,
    pub(super) account: Option<String>,
    pub(super) model: Option<String>,
    pub(super) effort: Option<String>,
    pub(super) agent: Option<AgentRef>,
}

/// Astra efforts that never need the approval of a person.
const OPEN_EFFORTS: &[&str] = &["low", "medium", "high", "default", "none", "minimal"];

/// Retired models, and efforts that only a person may choose.
fn allowed(choice: &Choice) -> Result<()> {
    if choice.provider != "codex" {
        return Ok(());
    }
    let model = choice.model.as_deref();
    if model.is_some_and(|m| m.starts_with("gpt-6.2-")) {
        return Err(No("model_retired", None).into());
    }
    // Without a model Codex takes its default, which is Astra.
    if model.is_none_or(|m| m.ends_with("-astra"))
        && choice
            .effort
            .as_deref()
            .is_some_and(|e| !OPEN_EFFORTS.contains(&e))
    {
        return Err(No("astra_max_approval_required", None).into());
    }
    Ok(())
}

fn retired(id: &str) -> bool {
    id.contains("-6-2-") || matches!(id, "astra-medium" | "astra-max" | "luna-6-max")
}

fn preset(provider: Option<&str>, id: &str) -> Result<Choice> {
    let (provider, name) = match (id.split_once('/'), provider) {
        (Some((of, name)), given) if given.is_none_or(|given| given == of) => (of, name),
        (None, Some(provider)) => (provider, id),
        _ => return no("invalid_preset", "give preset as provider/preset"),
    };
    let mut choice = Choice {
        provider: provider.into(),
        ..Choice::default()
    };
    let known = call_presets::presets(provider).iter();
    if let Some(p) = known.clone().find(|p| p.id == name) {
        (choice.model, choice.effort) = (Some(p.model.into()), Some(p.effort.into()));
        return Ok(choice);
    }
    if provider == "codex" && retired(name) {
        return Err(No("model_retired", None).into());
    }
    // The calls do not offer the levels above.
    if provider == "codex"
        && let Some(effort) = name.strip_prefix("astra-6-3-")
        && matches!(effort, "high" | "xhigh" | "max" | "ultra")
    {
        choice.model = Some(call_presets::MEDIUM.model.into());
        choice.effort = Some(effort.into());
        return Ok(choice);
    }
    let mut names: Vec<_> = known.map(|p| p.id).collect();
    if provider == "codex" {
        names.push("astra-6-3-high");
    }
    no(
        "agent_not_found",
        format!("presets of {provider} are {}", names.join(", ")),
    )
}

impl Joined {
    pub(crate) fn creates_sessions(&self) -> bool {
        self.offers.agent_create
    }

    /// The title of the calling session, for the one it delegates to.
    pub(crate) fn own_title(&self, session: &str) -> Result<String> {
        self.db.read_with(|tx| {
            Ok(tx
                .query_row(
                    "SELECT title FROM service_activity WHERE session=?",
                    [session],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or_default())
        })
    }

    /// The presets that the owner of the caller chose for ordinary work, the
    /// first one first.
    pub(crate) fn standard_executors(&self, caller: &str) -> Result<Vec<String>> {
        let Principal::Person(owner) = self.registration(caller)?.owner else {
            bail!("person required")
        };
        let (_, configs) = self.db.read_with(|tx| skills::read(tx, &owner))?;
        let standard = configs.delegation.executors.standard;
        Ok(standard
            .iter()
            .filter_map(|c| Some(format!("{}/{}", c.provider, route_review::choice(c)?.id)))
            .collect())
    }

    fn chosen_agent(&self, owner: &str, w: &Wanted) -> Result<Choice> {
        if let Some(name) = &w.agent {
            if w.provider.is_some() || w.account.is_some() || w.preset.is_some() {
                return no(
                    "invalid_argument",
                    "agent excludes provider, provider_account_id and preset",
                );
            }
            if name.starts_with('@') {
                if !self.agent_profiles {
                    return Err(No("route_not_found", None).into());
                }
                return self.db.read_with(|tx| routes::choose(tx, owner, name, w));
            }
            let found = self
                .db
                .read_with(|tx| profiles::find(tx, owner, name))?
                .filter(|_| self.agent_profiles);
            let Some(p) = found else {
                return no("agent_not_found", "no agent of yours has this id or slug");
            };
            if w.effort.is_some() && !p.overridable() {
                return Err(No("override_denied", None).into());
            }
            let (provider, account, model, effort) = p.runs();
            return Ok(Choice {
                provider,
                route: None,
                account: Some(account),
                model,
                effort: w.effort.clone().or(effort),
                agent: Some(p.key()),
            });
        }
        if w.effort.is_some() {
            return no("invalid_argument", "overrides needs agent");
        }
        let mut choice = match (&w.preset, &w.provider) {
            (Some(id), provider) => preset(provider.as_deref(), id)?,
            (None, Some(provider)) => Choice {
                provider: provider.clone(),
                ..Choice::default()
            },
            (None, None) => {
                return no("invalid_argument", "give agent, preset or provider");
            }
        };
        choice.account = w.account.clone();
        Ok(choice)
    }

    /// Decides everything before the first write. `id` is the number of the
    /// operation at the new session, so a repeat makes no second one.
    pub(crate) fn prepare_session(&self, caller: &str, id: &str, w: &Wanted) -> Result<Ready> {
        let reg = self.registration(caller)?;
        let Principal::Person(owner) = &reg.owner else {
            return Err(No("permission_denied", None).into());
        };
        let mut resolved;
        let w = if self.offers.folder_defaults
            && w.folder.is_none()
            && w.agent.as_deref().is_some_and(|a| a.starts_with('@'))
        {
            resolved = w.clone();
            resolved.route_preset = self.db.read_with(|tx| {
                let home = folders::home(tx, caller)?;
                Ok(w.in_folder(tx, &home)?.route_preset)
            })?;
            &resolved
        } else if self.offers.folder_defaults
            && let Some(folder) = w.folder.as_deref().filter(|id| !id.is_empty())
        {
            resolved = self.db.read_with(|tx| w.in_folder(tx, folder))?;
            &resolved
        } else {
            w
        };
        let own = self.db.read_with(|tx| placed(tx, caller))?;
        let machine = w.machine.clone().or_else(|| own.clone());
        let Some(machine) = machine
            .filter(|machine| reaches(&self.offers.reach, own.as_deref(), Some(machine.as_str())))
        else {
            return Err(No(ELSEWHERE, None).into());
        };
        if w.runtime
            .as_ref()
            .is_some_and(|runtime| *runtime != machine)
        {
            return no(
                "runtime_policy",
                "an agent runs on the Machine of its checkout here; omit runtime_machine_id",
            );
        }
        let choice = self.chosen_agent(owner, w)?;
        if choice.provider.starts_with("claude") || self.person_only_account(&choice.provider) {
            return Err(No(PERSON_ONLY, None).into());
        }
        allowed(&choice)?;
        let single = self.members.is_empty() && self.catalog.pin(&choice.provider).is_ok();
        let all = self
            .members
            .values()
            .map(|(provider, service)| (provider.as_str(), service))
            .chain(single.then_some((choice.provider.as_str(), self)));
        let Some(cwd) = w.project.as_deref().or_else(|| reg.project()) else {
            return no("unknown_workspace", "give cwd, the name of a project");
        };
        let here: Vec<_> = all
            .filter_map(|(provider, service)| {
                let mut projects = service.projects.as_ref()?.values();
                let project = projects
                    .find(|p| p.machine == machine && (p.name == cwd || p.source_path == cwd))?;
                Some((provider, service, project.name.clone()))
            })
            .collect();
        if here.is_empty() {
            return no("unknown_workspace", "cwd is no project on this Machine");
        }
        let of: Vec<_> = here
            .iter()
            .filter(|(provider, ..)| *provider == choice.provider)
            .collect();
        if of.is_empty() {
            return Err(No("provider_not_installed", None).into());
        }
        let wanted = choice.account.as_deref().or_else(|| {
            let own = reg.account().unwrap_or(&self.original);
            of.iter().any(|(_, s, _)| s.scope == own).then_some(own)
        });
        let found = match wanted {
            Some(account) => of.iter().find(|(_, s, _)| s.scope == account),
            None if of.len() == 1 => of.first(),
            None => {
                return no(
                    "named_account_required",
                    "several accounts can run this; give provider_account_id",
                );
            }
        };
        let Some((_, service, project)) = found else {
            return no(
                "unavailable",
                "this account does not run the project on this Machine",
            );
        };
        let title = w.title.as_deref().map(str::trim);
        if title == Some("") {
            return no("invalid_argument", "title must not be empty");
        }
        let request = Create {
            tag: CreateTag::Create,
            title: title.map(str::to_owned),
            agent: choice.agent,
            sources: w.sources.clone().filter(|s| !s.is_empty()),
            operation: id.into(),
            session: session_id(id),
            provider: choice.provider.clone(),
            project: Some(project.clone()),
            first: w.first.clone(),
            model: choice.model,
            effort: choice.effort,
            mode: None,
        };
        if Request::Create(request.clone()).validate().is_err() {
            return no(
                "invalid_argument",
                "a value of body is too long or not accepted",
            );
        }
        Ok(Ready {
            request,
            route: choice.route,
            account: service.scope.clone(),
            place: match &w.delegation {
                Some(d) if d.planner == caller && d.provider == choice.provider => {
                    Place::Delegate(d.clone())
                }
                Some(_) => return no("unavailable", "delegation target changed"),
                None => w.folder.clone().map_or(Place::Beside, Place::In),
            },
            machine,
        })
    }

    /// Stores the session, its first prompt, its place and the receipt in one
    /// transaction. Its worker starts when the account has room for it.
    pub(crate) async fn create_session(&self, ready: &Ready, order: &Order) -> Result<()> {
        ensure!(!(self.full)(), present::NoRoom);
        let order = Order {
            place: Some(ready.place.clone()),
            route: ready.route.clone(),
            ..order.clone()
        };
        let by = Principal::Agent(order.caller.clone());
        let request = Request::Create(ready.request.clone());
        let service = if self.members.is_empty() {
            self.clone()
        } else {
            self.selected(&ready.account).select_account(&request)?
        };
        let _guard = service
            .entering(&by, &request)
            .map_err(|_| anyhow::anyhow!(BUSY))?;
        service
            .accept_all(by, &request, None, None, None, Some(order))
            .await?;
        Ok(())
    }
}

/// Short, because it names a checkout too.
fn session_id(operation: &str) -> String {
    let id = operation.strip_prefix(PREFIX).unwrap_or(operation);
    format!("n-{}", id.get(..32).unwrap_or(id))
}

#[test]
fn a_preset_is_known_retired_or_for_a_person() {
    let said = |provider: Option<&str>, id: &str| {
        let choice = preset(provider, id).and_then(|c| {
            allowed(&c)?;
            Ok(c)
        });
        match choice {
            Ok(c) => format!("{} {}", c.model.unwrap(), c.effort.unwrap()),
            Err(error) => error.to_string(),
        }
    };
    for (provider, id, expected) in [
        (None, "codex/astra-6-3-medium", "gpt-6.3-astra medium"),
        (Some("codex"), "astra-6-3-high", "gpt-6.3-astra high"),
        (Some("codex"), "codex/luna-6-low", "gpt-6-luna low"),
        (None, "antigravity/gemini-neon-low", "gemini-4-neon low"),
        (None, "codex/astra-6-3-max", "astra_max_approval_required"),
        (None, "codex/sol-6-2-high", "model_retired"),
        (None, "codex/astra-max", "model_retired"),
        (None, "codex/nothing", "agent_not_found"),
        (None, "astra-6-3-low", "invalid_preset"),
        (Some("antigravity"), "codex/astra-6-3-low", "invalid_preset"),
    ] {
        assert_eq!(said(provider, id), expected, "{id}");
    }
}

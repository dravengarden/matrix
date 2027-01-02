use crate::join::ProviderKind;
use actor_contract::EffectClass;
use anyhow::{Context, Result, ensure};
use pack_host::{Catalog, Directory, Limits, Runtime, Sample};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Absent, this is the one service, as it always was.
    #[serde(default)]
    pub(super) role: super::node::Role,
    pub(super) link: Option<crate::generated::LinkBounds>,
    /// Answers of the two large reads go out packed. Needs `link`.
    #[serde(default)]
    pub(super) pack_reads: bool,
    #[serde(default)]
    pub(super) extension_catalog: Vec<super::extension::Pin>,
    #[serde(default)]
    pub(super) uploads: bool,
    #[serde(default)]
    pub(super) pi_openai: bool,
    #[serde(default)]
    pub(super) pi_anthropic: bool,
    pub(super) push: Option<session_push::Config>,
    pub(super) agent_calls: Option<super::calls::Policy>,
    #[serde(skip)]
    pub(super) everyday: super::everyday::Everyday,
    #[serde(default)]
    pub(super) reviews: bool,
    #[serde(default)]
    pub(super) activity: bool,
    #[serde(default)]
    pub(super) worker_subagents: bool,
    #[serde(default)]
    pub(super) side_questions: bool,
    #[serde(default)]
    pub(super) message_pins: bool,
    #[serde(default)]
    pub(super) message_document: bool,
    #[serde(default)]
    pub(super) conversation_pages: bool,
    #[serde(default)]
    pub(super) conversation_branches: bool,
    #[serde(default)]
    pub(super) work_tabs: bool,
    #[serde(default)]
    pub(super) documents: bool,
    #[serde(default)]
    pub(super) call_stop: bool,
    #[serde(default)]
    pub(super) call_clear: bool,
    pub listen: SocketAddr,
    pub ledger: PathBuf,
    /// Where the credentials of accounts with one sign-in are kept, below a
    /// directory `account-vault`. A copy of it never holds a `vault.key`
    /// together with the credentials that it opens.
    pub(super) account_vault: Option<PathBuf>,
    /// Exact enrolled Machine IDs allowed to receive additional shared providers.
    #[serde(default)]
    pub(super) shared_provider_machines: BTreeSet<String>,
    pub backup: PathBuf,
    pub witness: PathBuf,
    pub public_name: String,
    #[serde(default)]
    pub(super) additional_origins: Vec<String>,
    pub(super) service_id: String,
    pub page: PathBuf,
    #[serde(skip)]
    pub(super) assets: Option<super::page::Index>,
    pub signin: signin::Config,
    pub scope: String,
    #[serde(default)]
    pub(super) session_options: bool,
    #[serde(default)]
    pub(super) access_modes: bool,
    #[serde(default)]
    pub(super) session_info: bool,
    #[serde(default)]
    pub(super) hibernate: bool,
    #[serde(default)]
    pub(super) session_reload: bool,
    #[serde(default)]
    pub(super) session_provider_update: bool,
    #[serde(default)]
    pub(super) session_replace: bool,
    #[serde(default)]
    pub(super) fork_target: bool,
    #[serde(default)]
    pub(super) checkpoint: bool,
    #[serde(default)]
    pub(super) delivery_steer: bool,
    #[serde(default)]
    pub(super) automatic_updates: bool,
    #[serde(default)]
    pub(super) session_memory: bool,
    #[serde(default)]
    pub(super) memory_home: Option<String>,
    /// Ask the memory backend from this host. It goes before a home Machine.
    pub(super) memory_backend: Option<super::machine::memory::Backend>,
    /// The owner's memory switches by provider, until the owner chooses.
    #[serde(default)]
    memory_defaults: BTreeMap<String, crate::join::memory::Standing>,
    #[serde(default)]
    pub(super) mute: bool,
    /// Folders and the order of the session list.
    #[serde(default)]
    pub(super) folders: bool,
    #[serde(default)]
    pub(super) folder_defaults: bool,
    #[serde(default)]
    pub(super) trash_children: bool,
    #[serde(default)]
    pub(super) folder_trash: bool,
    #[serde(default)]
    pub(super) sidebar_detach: bool,
    #[serde(default)]
    pub(super) fork: bool,
    #[serde(default)]
    pub(super) review_explain: bool,
    #[serde(default)]
    pub(super) selection_review: BTreeSet<String>,
    /// Machines whose package has the sandbox for the read programs of agents.
    #[serde(default)]
    pub(super) agent_programs: BTreeSet<String>,
    /// A session may write to others of its owner on its own Machine.
    #[serde(default)]
    pub(super) agent_messages: bool,
    /// Additional owner-scoped MCP resources, draft and automation operations.
    #[serde(default)]
    pub(super) agent_resources: bool,
    /// Allow only cosmetic About layout changes from an authorized worker.
    #[serde(default)]
    pub(super) agent_layout: bool,
    /// Signed Codex generations verified for the native image profile. Empty disables it.
    #[serde(default)]
    pub(super) image_generations: BTreeSet<String>,
    /// A Codex session may also draw on its own account. As in the old system
    /// only other agents may ask Codex for pictures until a person allows it.
    #[serde(default)]
    pub(super) image_own_account: bool,
    /// A session may publish widgets in its own conversation.
    #[serde(default)]
    pub(super) agent_widgets: bool,
    /// Machines whose sessions may write to sessions on every Machine, as
    /// those on the host of the old Controller. Others stay on their own.
    #[serde(default)]
    pub(super) agent_reach: BTreeSet<String>,
    /// A session may cancel, wake, hibernate and trash others of its owner.
    #[serde(default)]
    pub(super) agent_sessions: bool,
    /// Whether a session may create others through control.apply.
    #[serde(default)]
    pub(super) agent_create: bool,
    /// Each device can choose which notifications it gets.
    #[serde(default)]
    pub(super) notification_choices: bool,
    #[serde(default)]
    pub(super) rename: bool,
    #[serde(default)]
    pub(super) trash: bool,
    /// A person can delete a session in Trash for good. It cannot come back.
    #[serde(default)]
    pub(super) delete_permanently: bool,
    /// The same for all of Trash, and by itself after the chosen days.
    #[serde(default)]
    pub(super) empty_trash: bool,
    /// The page can take back its own last changes.
    #[serde(default)]
    pub(super) undo: bool,
    #[serde(default)]
    pub(super) queue_control: bool,
    #[serde(default)]
    pub(super) queue_lease: bool,
    #[serde(default)]
    pub(super) steer_source: bool,
    #[serde(default)]
    pub(super) send_first: bool,
    #[serde(default)]
    pub(super) create_context: bool,
    #[serde(default)]
    pub(super) drafts: bool,
    #[serde(default)]
    pub(super) draft_order: bool,
    #[serde(default)]
    pub(super) delivery_policy: bool,
    #[serde(default)]
    pub(super) move_draft: bool,
    #[serde(default)]
    pub(super) schedule_draft: bool,
    #[serde(default)]
    pub(super) settings_automations: bool,
    #[serde(default)]
    pub(super) draft_library: bool,
    /// The exact context figures a worker reports.
    #[serde(default)]
    pub(super) context: bool,
    #[serde(default)]
    pub(super) compact: bool,
    #[serde(default)]
    pub(super) clear_conversation: bool,
    /// A long conversation whose prompt cache expired starts fresh.
    #[serde(default)]
    pub(super) cache_renewal: bool,
    #[serde(default)]
    pub(super) steer: bool,
    #[serde(default)]
    pub(super) slash_commands: bool,
    #[serde(default)]
    pub(super) settings_sign_out_all: bool,
    #[serde(default)]
    pub(super) settings_upgrades: bool,
    #[serde(default)]
    pub(super) settings_maintenance: bool,
    #[serde(default)]
    pub(super) settings_observability: bool,
    /// The OTLP socket of the collector on this host. Without it nothing is
    /// measured, here or in the page.
    pub(super) timings: Option<PathBuf>,
    #[serde(default)]
    pub(super) settings_evals: bool,
    #[serde(default)]
    pub(super) settings_security: bool,
    #[serde(default)]
    pub(super) settings_experiments: bool,
    #[serde(default)]
    pub(super) settings_about: bool,
    #[serde(default)]
    pub(super) settings_layout: bool,
    #[serde(default)]
    pub(super) settings_agents: bool,
    #[serde(default)]
    pub(super) agent_profiles: bool,
    #[serde(default)]
    pub(super) review_routing: bool,
    #[serde(default)]
    pub(super) settings_integration: bool,
    /// Read apart: a fault in here only turns translation off.
    pub(super) settings_translation: Option<serde_json::Value>,
    #[serde(default)]
    pub(super) settings_capacity: bool,
    #[serde(default)]
    pub(super) settings_machines: bool,
    #[serde(default)]
    pub(super) settings_providers: bool,
    #[serde(default)]
    pub(super) settings_login: bool,
    #[serde(default)]
    pub(super) session_login: bool,
    #[serde(default)]
    pub(super) session_tools: bool,
    #[serde(default)]
    pub(super) session_tiers: bool,
    #[serde(default)]
    pub(super) settings_logout: BTreeSet<String>,
    #[serde(default)]
    pub(super) settings_usage: bool,
    #[serde(default)]
    pub(super) settings_quota: bool,
    /// A person can spend a banked reset of a Codex account.
    #[serde(default)]
    pub(super) settings_reset: bool,
    /// The calls of a session are shown beside it.
    #[serde(default)]
    pub(super) call_view: bool,
    #[serde(default)]
    pub(super) answer_history: bool,
    /// The words of a whole conversation can be searched.
    #[serde(default)]
    pub(super) transcript_search: bool,
    /// An open conversation is sent as it grows.
    #[serde(default)]
    pub(super) transcript_follow: bool,
    /// Machines which have the file search program.
    #[serde(default)]
    pub(super) file_search: BTreeSet<String>,
    /// The Machine where an account scope opens its browser. The Machine needs
    /// no sign-in, worker or project of that account.
    #[serde(default)]
    pub(super) machine_browsers: BTreeMap<String, String>,
    /// Machines whose program also shows directories and files.
    #[serde(default)]
    pub(super) file_view: BTreeSet<String>,
    /// Machines whose program also shows changes. It needs Git there.
    #[serde(default)]
    pub(super) change_view: BTreeSet<String>,
    /// Machines with the isolated check runner installed.
    #[serde(default)]
    pub(super) project_checks: BTreeSet<String>,
    /// Machines with a checkout reader that supports commit history.
    #[serde(default)]
    pub(super) repository_view: BTreeSet<String>,
    /// Machines with the signed workspace extension adapter.
    #[serde(default)]
    pub(super) extension_view: BTreeSet<String>,
    /// Machines for which an agent may ask a person for an extension.
    #[serde(default)]
    pub(super) extension_requests: BTreeSet<String>,
    /// Pull discovery and revision-bound review reads.
    #[serde(default)]
    pub(super) pull_view: BTreeSet<String>,
    /// Include the person's prepared checkouts in the repository snapshot.
    #[serde(default)]
    pub(super) worktree_view: BTreeSet<String>,
    pub(super) idle_hibernate_ms: Option<u64>,
    #[serde(default)]
    pub(super) projects: Vec<crate::join::project::Project>,
    #[serde(default)]
    pub(super) floors: BTreeMap<String, FloorPolicy>,
    pub(super) execution: Option<crate::execution::Target>,
    /// Machines which run the programs of some providers for projects on other
    /// Machines. They hold no project and are never offered as a place for one.
    #[serde(default)]
    pub(super) heads: BTreeMap<String, Head>,
    #[serde(default)]
    pub(super) accounts: BTreeMap<String, super::storage::Account>,
    pub machines: BTreeMap<String, String>,
    /// What a person reads instead of a Machine ID or an account scope.
    #[serde(default)]
    pub(super) display_names: DisplayNames,
    pub(super) account: Option<super::storage::Account>,
    pub(super) component_updates: Option<PathBuf>,
    plugins: Vec<Plugin>,
    #[serde(default)]
    provider_kinds: BTreeMap<String, ConfiguredKind>,
}

/// What a worker Machine without files serves, and where its commands run.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Head {
    pub(super) providers: BTreeSet<String>,
    /// The executor digest of each Machine with files.
    pub(super) hands: BTreeMap<String, String>,
}

/// The name that `workspaces.py` gives a source on its Machine.
fn workspace_id(source: &str) -> String {
    use sha2::{Digest as _, Sha256};
    let hash = format!("{:x}", Sha256::digest(source.as_bytes()));
    format!("root-{}", &hash[..24])
}

impl Config {
    /// Every project on a Machine with files, once for each worker Machine.
    pub(super) fn head_targets(&self) -> Vec<crate::execution::Target> {
        self.heads
            .iter()
            .flat_map(|(worker, head)| {
                self.projects.iter().filter_map(move |p| {
                    Some(crate::execution::Target {
                        service: self.service_id.clone(),
                        worker: worker.clone(),
                        code: p.machine.clone(),
                        workspace: workspace_id(&p.source_path),
                        source_path: p.source_path.clone(),
                        executor_digest: head.hands.get(&p.machine)?.clone(),
                        worker_service: None,
                    })
                })
            })
            .collect()
    }

    fn check_heads(&self) -> Result<()> {
        if self.heads.is_empty() {
            return Ok(());
        }
        ensure!(
            self.execution.is_none(),
            "heads and a dedicated execution Machine exclude each other"
        );
        for (worker, head) in &self.heads {
            ensure!(
                self.machines.contains_key(worker)
                    && !head.providers.is_empty()
                    && head
                        .providers
                        .iter()
                        .all(|p| matches!(p.as_str(), "codex" | "antigravity" | "claude-code")),
                "a head needs a configured Machine and supported providers"
            );
            ensure!(
                !head.hands.is_empty()
                    && head
                        .hands
                        .keys()
                        .all(|m| { self.machines.contains_key(m) && !self.heads.contains_key(m) }),
                "hands need configured Machines that are no head"
            );
            ensure!(
                self.projects.iter().all(|p| p.machine != *worker),
                "a head holds no project"
            );
            // Anything else there would run beside no files at all.
            ensure!(
                self.account
                    .iter()
                    .chain(self.accounts.values())
                    .filter(|a| a.place().machine == *worker)
                    .all(|a| head.providers.contains(a.public_state().0)),
                "a head runs only the accounts of its providers"
            );
        }
        let targets = self.head_targets();
        ensure!(
            !targets.is_empty() && targets.iter().all(crate::execution::Target::valid),
            "invalid head placement"
        );
        Ok(())
    }

    /// Whether the program of this account runs away from its files.
    pub(super) fn is_head(&self, machine: &str) -> bool {
        self.heads.contains_key(machine)
    }
}

#[derive(Clone, Default, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DisplayNames {
    #[serde(default)]
    machines: BTreeMap<String, String>,
    #[serde(default)]
    pub(super) accounts: BTreeMap<String, String>,
}

/// One short line without invisible characters or a change of direction.
fn readable(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 64 && !name.chars().any(|c| {
        c.is_control()
            || matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                    | '\u{2060}'..='\u{206f}' | '\u{feff}')
    })
}

impl DisplayNames {
    pub(super) fn is_empty(&self) -> bool {
        self.machines.is_empty() && self.accounts.is_empty()
    }

    /// Names are labels only. Two Machines with one name, or one with the ID of
    /// another, would still mislead a person.
    fn check(&self, machines: &BTreeMap<String, String>, scopes: &BTreeSet<&str>) -> Result<()> {
        ensure!(
            self.machines.iter().all(|(id, name)| {
                machines.contains_key(id)
                    && readable(name)
                    && (name == id || !machines.contains_key(name))
            }) && self.machines.values().collect::<BTreeSet<_>>().len() == self.machines.len(),
            "a Machine display name needs its own name of at most 64 bytes and a configured Machine"
        );
        ensure!(
            self.accounts
                .iter()
                .all(|(scope, name)| scopes.contains(scope.as_str()) && readable(name)),
            "an account display name needs a configured account and at most 64 bytes"
        );
        Ok(())
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FloorPolicy {
    #[serde(default)]
    pub anthropic: bool,
    pub path: PathBuf,
    pub digest: String,
}

// This is the operator's allowlist. The join also knows about providers
// which the installed service must not admit before cutover.
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum ConfiguredKind {
    #[serde(rename = "matrix-pi-openai")]
    PiOpenAi,
    #[serde(rename = "matrix-pi-anthropic")]
    PiAnthropic,
    Codex,
    DeepSeek,
    Grok,
    Antigravity,
    #[cfg(feature = "claude-open")]
    Claude,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Plugin {
    directory: PathBuf,
    digest: String,
    #[serde(default)]
    effects: BTreeMap<String, EffectClass>,
    #[serde(default)]
    targets: BTreeSet<String>,
    replay: Option<PathBuf>,
}

fn digest(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn service_id(text: &str) -> bool {
    text.strip_prefix("svc-").is_some_and(|id| {
        id.len() == 32
            && id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

impl Config {
    pub(super) fn memory_defaults(&self) -> crate::join::memory::Defaults {
        crate::join::memory::Defaults {
            owner: self.signin.owner.clone(),
            providers: self.memory_defaults.clone(),
        }
    }

    pub(super) fn offers(&self) -> crate::join::manage::Offers {
        crate::join::manage::Offers {
            info: self.session_info,
            hibernate: self.hibernate,
            session_reload: self.session_reload,
            session_replace: self.fork
                && self.fork_target
                && self.create_context
                && self.session_options
                && self.session_replace,
            fork_target: self.fork
                && self.fork_target
                && self.create_context
                && self.session_options,
            checkpoint: self.steer && self.delivery_steer && self.checkpoint,
            delivery_steer: self.steer && self.delivery_steer,
            mute: self.mute,
            folders: self.folders,
            folder_defaults: self.folder_defaults,
            trash_children: self.trash && self.trash_children,
            folder_trash: self.folders && self.trash && self.folder_trash,
            sidebar_detach: self.sidebar_detach,
            fork: self.fork,
            rename: self.rename,
            trash: self.trash,
            delete_permanently: self.trash && self.delete_permanently,
            empty_trash: self.trash && self.empty_trash,
            draft_library: self.draft_library,
            queue_control: self.queue_control,
            queue_lease: self.queue_lease,
            steer_source: self.steer && self.delivery_steer && self.steer_source,
            send_first: self.send_first,
            create_context: self.create_context,
            session_login: self.session_login && self.settings_login && self.settings_providers,
            drafts: self.drafts,
            delivery_policy: self.delivery_policy,
            schedule_draft: self.drafts && self.schedule_draft,
            automations: self.settings_automations && self.access_modes,
            clear: self.clear_conversation,
            renewal: self.cache_renewal,
            history_tools: self
                .agent_calls
                .is_some_and(|p| p.mode != super::calls::Mode::List),
            commands: self.slash_commands,
            usage: self.settings_usage,
            quota: self.settings_usage && self.settings_quota,
            calls: self.call_view,
            subagents: self.worker_subagents,
            answer_history: self.answer_history,
            transcript_search: self.transcript_search,
            transcript_follow: self.transcript_follow,
            files: self.file_search.clone(),
            tree: self.file_view.clone(),
            changes: self.change_view.clone(),
            selection: self.selection_review.clone(),
            reach: self.agent_reach.clone(),
            agent_messages: self.agent_messages,
            image_generations: self.image_generations.clone(),
            agent_widgets: self.agent_widgets,
            agent_sessions: self.agent_sessions,
            agent_create: self.agent_create,
            pulls: self.pull_view.clone(),
            extensions: self.extension_view.clone(),
            installs: !self.extension_requests.is_empty(),
            project_checks: self.project_checks.clone(),
            repository: self.repository_view.clone(),
            worktrees: self.worktree_view.clone(),
        }
    }

    /// For the operator, before an installation: names also what a start would
    /// only report and go on without.
    pub fn check(path: &Path) -> Result<()> {
        let cfg = Self::read(path)?;
        super::everyday::Everyday::read(&cfg.ledger)?;
        if let Some(raw) = &cfg.settings_translation {
            super::translation::Settings::read(raw)?;
        }
        Ok(())
    }

    pub(super) fn browser_accounts(
        &self,
    ) -> impl Iterator<Item = (&str, &str, &machine_wire::ProviderAccountId)> {
        self.machine_browsers.iter().filter_map(|(scope, machine)| {
            let account = if *scope == self.scope {
                self.account.as_ref()
            } else {
                self.accounts.get(scope)
            }?;
            Some((scope.as_str(), machine.as_str(), account.browser_id()))
        })
    }

    pub fn read(path: &Path) -> Result<Self> {
        let mut cfg: Self = serde_json::from_slice(&fs::read(path)?)
            .map_err(|_| anyhow::anyhow!("missing or invalid configuration field"))?;
        ensure!(
            !cfg.pack_reads || cfg.link.is_some(),
            "pack_reads needs link"
        );
        if let Some(bounds) = &cfg.link {
            let policy = super::link::table(bounds);
            ensure!(policy.min <= policy.max, "invalid link bounds");
        }
        ensure!(
            !cfg.pi_anthropic,
            "Pi Anthropic requires an accepted release"
        );
        ensure!(service_id(&cfg.service_id), "invalid service id");
        ensure!(
            cfg.signin.public_origin == format!("https://{}", cfg.public_name)
                && cfg.signin.state_dir.is_absolute()
                && cfg.signin.client_secret_file.is_absolute(),
            "invalid sign-in origin or paths"
        );
        cfg.signin.check_origins(&cfg.additional_origins)?;
        let name = cfg.public_name.parse::<axum::http::uri::Authority>()?;
        ensure!(
            !name.host().is_empty()
                && !cfg.public_name.contains('@')
                && !cfg.scope.trim().is_empty(),
            "invalid public name or scope"
        );
        ensure!(
            cfg.ledger.is_absolute() && cfg.witness.is_absolute() && cfg.page.is_absolute(),
            "absolute paths required"
        );
        ensure!(
            !cfg.plugins.is_empty() && !cfg.machines.is_empty(),
            "missing plugins or Machines"
        );
        ensure!(
            cfg.provider_kinds.keys().all(|key| digest(key)),
            "invalid provider digest"
        );
        ensure!(cfg.listen.ip().is_loopback(), "listen must be loopback");
        {
            let dir = &cfg.backup;
            ensure!(
                dir.is_absolute() && dir.is_dir(),
                "invalid backup directory"
            );
            let path = dir.canonicalize()?;
            ensure!(
                !path.starts_with(cfg.page.canonicalize()?)
                    && !path.starts_with(
                        cfg.ledger
                            .canonicalize()
                            .unwrap_or_else(|_| cfg.ledger.clone())
                    )
                    && cfg
                        .witness
                        .parent()
                        .context("invalid witness")?
                        .canonicalize()?
                        != path,
                "backup requires a separate directory"
            );
        }
        let mut used = BTreeSet::new();
        ensure!(
            cfg.floors
                .iter()
                .all(|(id, p)| cfg.machines.contains_key(id)
                    && p.path.is_absolute()
                    && digest(&p.digest)),
            "invalid Machine floor placement"
        );
        anthropic_machine(&cfg.floors)?;
        ensure!(
            !cfg.session_tiers || (cfg.tools_enabled() && cfg.session_options),
            "session tiers require tools and worker options"
        );
        ensure!(
            !cfg.session_memory
                || (cfg.tools_enabled()
                    && match (&cfg.memory_backend, &cfg.memory_home) {
                        (Some(backend), _) => backend.fits(&cfg.machines),
                        (None, Some(home)) => cfg.machines.contains_key(home),
                        (None, None) => false,
                    }),
            "memory needs tools and either a configured home Machine or a backend on this host"
        );
        ensure!(
            cfg.memory_defaults.is_empty()
                || cfg.session_memory
                    && (cfg.memory_defaults.keys())
                        .all(|p| matches!(p.as_str(), "codex" | "antigravity" | "claude-code")),
            "memory defaults need memory and a provider that has it"
        );
        for (id, token) in &cfg.machines {
            ensure!(
                crate::id("machine", id).is_ok() && digest(token) && used.insert(token),
                "invalid Machine or repeated token digest"
            );
        }
        cfg.display_names.check(
            &cfg.machines,
            &std::iter::once(cfg.scope.as_str())
                .chain(cfg.accounts.keys().map(String::as_str))
                .collect(),
        )?;
        ensure!(
            (cfg.file_search.iter())
                .chain(&cfg.file_view)
                .chain(cfg.machine_browsers.values())
                .chain(&cfg.change_view)
                .chain(&cfg.project_checks)
                .chain(&cfg.repository_view)
                .chain(&cfg.extension_view)
                .chain(&cfg.extension_requests)
                .chain(&cfg.agent_programs)
                .all(|id| cfg.machines.contains_key(id)),
            "unknown Machine for file search or browser"
        );
        ensure!(
            cfg.browser_accounts().count() == cfg.machine_browsers.len(),
            "unknown account for a Machine browser"
        );
        ensure!(
            cfg.agent_reach
                .iter()
                .all(|id| cfg.machines.contains_key(id)),
            "unknown Machine in agent_reach"
        );
        ensure!(
            cfg.worktree_view.is_subset(&cfg.repository_view),
            "worktrees need repository history"
        );
        ensure!(
            cfg.pull_view.is_subset(&cfg.extension_view),
            "pull requests require extensions"
        );
        ensure!(
            cfg.selection_review.is_empty()
                || (cfg.selection_review.is_subset(&cfg.worktree_view)
                    && cfg.fork
                    && cfg.review_explain
                    && cfg.call_view
                    && cfg.access_modes
                    && super::reviews::enabled(&cfg)),
            "selection review requires worktrees, review forks, access modes and review calls"
        );
        cfg.assets = Some(super::page::index(&cfg.page)?);
        let mut projects = BTreeSet::new();
        for p in &cfg.projects {
            ensure!(
                crate::id("project", &p.name).is_ok()
                    && projects.insert(&p.name)
                    && cfg.machines.contains_key(&p.machine)
                    && crate::join::project::project_path(&p.source_path),
                "invalid project or duplicate project name"
            );
        }
        if let Some(t) = &cfg.execution {
            ensure!(
                cfg.account
                    .iter()
                    .chain(cfg.accounts.values())
                    .any(|a| a.uses_relay(t))
                    && cfg.machines.contains_key(&t.code)
                    && t.service == cfg.service_id
                    && t.worker != t.code
                    && t.worker_service
                        .as_deref()
                        .is_none_or(|id| service_id(id) && id != cfg.service_id)
                    && t.valid(),
                "invalid execution route"
            );
        }
        cfg.check_heads()?;
        ensure!(
            !cfg.accounts.contains_key(&cfg.scope),
            "duplicate account scope"
        );
        let mut names = BTreeSet::new();
        for (scope, account) in cfg
            .account
            .iter()
            .map(|a| (&cfg.scope, a))
            .chain(&cfg.accounts)
        {
            if !cfg.projects.is_empty() || scope != &cfg.scope || !cfg.accounts.is_empty() {
                ensure!(
                    !scope.is_empty()
                        && scope.len() <= 48
                        && scope
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c)),
                    "invalid account scope"
                );
            }
            account.validate(&cfg)?;
            if account.fresh() {
                ensure!(
                    cfg.offers().session_login
                        && (cfg.is_head(&account.place.machine)
                            || (cfg.execution.as_ref())
                                .is_some_and(|t| t.worker_service.is_none()))
                        && !scope.is_empty()
                        && (cfg.machine_browsers.get(scope)).is_none_or(|machine| {
                            // A head has no screen of its own: the operator
                            // names the browser Machine of the same host.
                            machine == &account.place.machine || cfg.is_head(&account.place.machine)
                        }),
                    "fresh subscription requires a named account and its own service Machine"
                );
            }
            ensure!(
                names.insert(account.uuid()) || account.another_place(scope),
                "repeated named account"
            );
        }
        super::storage::one_sign_in(&cfg)?;
        Ok(cfg)
    }

    pub(super) fn provider_kinds(&self) -> impl Iterator<Item = (String, ProviderKind)> {
        self.provider_kinds
            .iter()
            .filter(|(_, kind)| self.pi_anthropic || !matches!(kind, ConfiguredKind::PiAnthropic))
            .filter(|(_, kind)| self.pi_openai || !matches!(kind, ConfiguredKind::PiOpenAi))
            .map(|(digest, kind)| {
                let kind = match kind {
                    ConfiguredKind::PiAnthropic => ProviderKind::PiAnthropic,
                    ConfiguredKind::PiOpenAi => ProviderKind::PiOpenAi,
                    ConfiguredKind::Grok => ProviderKind::Grok,
                    ConfiguredKind::DeepSeek => ProviderKind::DeepSeek,
                    #[cfg(feature = "claude-open")]
                    ConfiguredKind::Claude => ProviderKind::Claude,
                    ConfiguredKind::Codex => ProviderKind::Codex,
                    ConfiguredKind::Antigravity => ProviderKind::Antigravity,
                };
                (digest.clone(), kind)
            })
    }

    pub async fn catalog(&self) -> Result<Catalog> {
        let catalog = Catalog::default();
        let mut provider = false;
        for plugin in &self.plugins {
            ensure!(
                plugin.directory.is_absolute() && digest(&plugin.digest),
                "invalid plugin location or digest"
            );
            let directory = Directory::read(&plugin.directory)?;
            let manifest = directory.manifest();
            if manifest.id == "session" {
                ensure!(
                    manifest.actors.iter().any(|a| a == "session"),
                    "missing session actor"
                );
            }
            provider |= manifest.machine_program.is_some();
            plugin
                .load(&catalog, directory, &plugin.digest, None)
                .await?;
        }
        catalog.pin("session")?;
        ensure!(provider, "no Machine program");
        Ok(catalog)
    }
}

// A service with no Anthropic placement can still serve other vendors.
pub(super) fn anthropic_machine(floors: &BTreeMap<String, FloorPolicy>) -> Result<Option<&str>> {
    let mut ids = floors
        .iter()
        .filter(|(_, p)| p.anthropic)
        .map(|(id, _)| id.as_str());
    let first = ids.next();
    ensure!(ids.next().is_none(), "Only one Machine may serve Anthropic");
    Ok(first)
}

#[test]
fn anthropic_placement_is_unique() {
    let policy = |anthropic| FloorPolicy {
        path: "/fixture".into(),
        digest: "a".repeat(64),
        anthropic,
    };
    let mut floors = BTreeMap::from([("first".into(), policy(false))]);
    assert_eq!(anthropic_machine(&floors).unwrap(), None);
    floors.insert("second".into(), policy(true));
    assert_eq!(anthropic_machine(&floors).unwrap(), Some("second"));
    floors.insert("third".into(), policy(true));
    assert!(anthropic_machine(&floors).is_err());
}

impl Config {
    pub(super) fn session_plugin(&self, current: &str) -> Result<Plugin> {
        self.plugins
            .iter()
            .find(|p| p.digest == current)
            .cloned()
            .context("missing session Pack")
    }
}

impl Plugin {
    async fn load(
        &self,
        catalog: &Catalog,
        directory: Directory,
        approved: &str,
        current: Option<&str>,
    ) -> Result<()> {
        let mut samples = Vec::new();
        if let Some(path) = &self.replay {
            ensure!(path.is_absolute(), "absolute replay path required");
            let data = fs::read_to_string(path)?;
            let mut lines = data.lines();
            while let Some(input) = lines.next() {
                samples.push(Sample {
                    input: input.as_bytes().to_vec(),
                    answer: lines
                        .next()
                        .context("unpaired replay input")?
                        .as_bytes()
                        .to_vec(),
                });
            }
        }
        let runtime = Runtime::pinned()
            .await?
            .with_rights(self.effects.clone())
            .with_targets(self.targets.clone());
        catalog
            .install(
                directory,
                approved,
                current,
                runtime,
                Limits::default(),
                &samples,
            )
            .await?;
        Ok(())
    }

    pub(super) async fn switch(
        &self,
        catalog: &Catalog,
        selection: Option<(&Path, &str)>,
    ) -> Result<()> {
        let (path, approved) = selection.unwrap_or((&self.directory, &self.digest));
        let old = catalog.pin("session")?;
        if old.digest() == approved {
            return Ok(());
        }
        let directory = Directory::read(path)?;
        let a = old.manifest();
        let b = directory.manifest();
        ensure!(
            a.id == b.id
                && a.actors == b.actors
                && a.contract_version == b.contract_version
                && a.requested_rights == b.requested_rights
                && a.settings_schema == b.settings_schema
                && a.machine_program.is_none()
                && b.machine_program.is_none(),
            "different session contract"
        );
        self.load(catalog, directory, approved, Some(old.digest()))
            .await
    }
}
impl Config {
    pub(super) fn tools_enabled(&self) -> bool {
        self.session_tools
            && self.settings_agents
            && self
                .agent_calls
                .is_some_and(|p| p.mode != super::calls::Mode::List && p.limits.open > 0)
    }
}

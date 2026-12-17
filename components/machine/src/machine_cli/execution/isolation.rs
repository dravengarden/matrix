//! Which files a session may reach, decided before its keeper starts.
//!
//! The Machine's own configuration owns every list. A project's document only
//! picks names from it and adds directories inside storage it allows. The
//! decision is stored with the session: a keeper that recovery creates uses it
//! whatever the configuration says by then.

use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context as _, Result, ensure};
use serde::Deserialize;

use super::{MachineWorkspace, Manager, environment};
use crate::background_commands::SessionView;
use crate::execution_environment::BindingV1;
use crate::execution_host::view::{self, Isolation, Mount, View};
use crate::execution_protocol::LaunchContract;
use crate::machine_protocol::execution::{Refusal, Response};
use crate::project_environment::{Profile, Refused, Selection};
use crate::session_workspace::WorktreeRoots;

/// Admitted access by session, beside the sessions. The name is no session ID.
const ADMITTED: &str = ".access";
/// Private storage of sessions, inside the temporary directory they would
/// otherwise share.
const SCRATCH: &str = "matrix-sessions";
const NO_ENVIRONMENT: &str = "the project has no environment on this Machine";
const MAX_POLICY_BYTES: u64 = 256 * 1024;

/// The Machine's isolation settings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    schema: u16,
    /// Workspace IDs whose new sessions are isolated; `*` is every one.
    #[serde(default)]
    projects: BTreeSet<String>,
    /// Build and package caches.
    #[serde(default)]
    writable: BTreeSet<PathBuf>,
    /// Credentials, and sockets that would lead outside.
    #[serde(default)]
    hidden: BTreeSet<PathBuf>,
    /// Further directories each session gets of its own, such as its runtime
    /// directory.
    #[serde(default)]
    private: BTreeSet<PathBuf>,
    /// Host files shown with other content.
    #[serde(default)]
    replace: BTreeMap<PathBuf, PathBuf>,
    #[serde(default)]
    devices: BTreeSet<PathBuf>,
    /// What each grantable name opens.
    #[serde(default)]
    access: BTreeMap<String, Grant>,
    /// Storage in which a project may ask for writable directories.
    #[serde(default)]
    write_roots: BTreeSet<PathBuf>,
    /// The directory holding each project's task worktrees.
    #[serde(default)]
    task_worktrees: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    #[serde(default)]
    readable: BTreeSet<PathBuf>,
    #[serde(default)]
    writable: BTreeSet<PathBuf>,
}

impl Policy {
    /// Read the settings. A Machine that cannot read them does not start, so
    /// that no session silently runs without isolation.
    ///
    /// # Errors
    /// An unreadable file, or a path that is not absolute and plain.
    pub fn read(path: &Path) -> Result<Self> {
        let metadata = std::fs::metadata(path).context("reading the isolation policy")?;
        ensure!(
            metadata.is_file() && metadata.len() <= MAX_POLICY_BYTES,
            "invalid isolation policy file"
        );
        let policy: Self =
            serde_json::from_slice(&std::fs::read(path)?).context("invalid isolation policy")?;
        ensure!(policy.schema == 1, "unsupported isolation policy schema");
        let grants = policy
            .access
            .values()
            .flat_map(|grant| grant.readable.iter().chain(&grant.writable));
        for path in policy
            .writable
            .iter()
            .chain(&policy.hidden)
            .chain(&policy.private)
            .chain(&policy.devices)
            .chain(&policy.write_roots)
            .chain(&policy.task_worktrees)
            .chain(policy.replace.iter().flat_map(|(to, from)| [to, from]))
            .chain(grants)
        {
            ensure!(
                path.is_absolute()
                    && path
                        .components()
                        .all(|part| matches!(part, Component::RootDir | Component::Normal(_))),
                "isolation policy path must be absolute and plain: {}",
                path.display()
            );
        }
        Ok(policy)
    }

    fn covers(&self, project: &str) -> bool {
        self.projects.contains("*") || self.projects.contains(project)
    }

    /// Whether this Machine can give `selection` the access it asks for.
    fn check(
        &self,
        selection: &Selection,
        machine_state: &Path,
        worktrees: &WorktreeRoots,
        workspaces: &[MachineWorkspace],
    ) -> Result<(), Refused> {
        let source = workspaces
            .iter()
            .find(|workspace| workspace.id == selection.project)
            .map(|workspace| Path::new(&workspace.canonical_path));
        if let Some(unknown) = selection
            .access
            .iter()
            .find(|name| !self.access.contains_key(*name))
        {
            return Err(Refused::new(
                "access",
                format!("names `{unknown}`, which this Machine does not define"),
            ));
        }
        for entry in &selection.write {
            let path = Path::new(entry);
            let refuse =
                |why: &str| Err(Refused::new("write", format!("cannot open {entry}: {why}")));
            if path.canonicalize().ok().as_deref() != Some(path) {
                return refuse("it does not exist here or its path contains a link");
            }
            if !path.is_dir() {
                return refuse("it is not a directory");
            }
            let inside = |root: &PathBuf| real(root).is_some_and(|root| path.starts_with(root));
            if !self.write_roots.iter().any(inside) {
                return refuse("it is outside the storage this Machine opens to projects");
            }
            let overlaps = |other: &Path| path.starts_with(other) || other.starts_with(path);
            if self
                .hidden
                .iter()
                .filter_map(|hidden| real(hidden))
                .any(|hidden| overlaps(&hidden))
                || overlaps(machine_state)
            {
                return refuse("it holds credentials or system state");
            }
            // Broad storage of the project may hold its own sessions' root,
            // which stays closed inside; nothing at or beneath one may open.
            if worktrees
                .all()
                .filter_map(real)
                .any(|root| path.starts_with(root))
            {
                return refuse("it holds sessions' checkouts");
            }
            let foreign = workspaces
                .iter()
                .filter(|workspace| workspace.id != selection.project)
                .filter_map(|workspace| real(Path::new(&workspace.canonical_path)))
                .chain(worktrees.others(source).filter_map(real))
                .chain(self.task_worktrees.iter().filter_map(|root| real(root)))
                .any(|checkout| overlaps(&checkout));
            if foreign {
                return refuse("it overlaps another project's checkout");
            }
        }
        Ok(())
    }

    /// Everything that differs from a read-only host for one session.
    fn resolve(
        &self,
        contract: &LaunchContract,
        directory: &Path,
        machine_state: &Path,
        worktrees: &WorktreeRoots,
        access: &BTreeSet<String>,
        write: &BTreeSet<String>,
    ) -> Result<View> {
        let binding = &contract.binding;
        let managed = contract.managed.as_ref();
        let mut mounts = BTreeMap::new();
        let mut machine_writable = 0;
        if managed.is_none() {
            let caches = ["GOCACHE", "BUN_INSTALL_CACHE_DIR", "CARGO_BUILD_BUILD_DIR"]
                .iter()
                .filter_map(|name| contract.environment.get(*name))
                // Cargo's setting may end in a template.
                .filter_map(|value| value.split('{').next())
                .map(PathBuf::from)
                .filter(|path| path.is_absolute() && path.parent().is_some());
            for path in self.writable.iter().cloned().chain(caches) {
                if let Some(path) = real(&path) {
                    machine_writable += usize::from(mounts.insert(path, Mount::Writable).is_none());
                }
            }
            for path in write {
                let path = Path::new(path);
                ensure!(
                    real(path).as_deref() == Some(path),
                    "opening {}: it changed since it was checked",
                    path.display()
                );
                mounts.insert(path.to_owned(), Mount::Writable);
            }
            self.own_checkouts(binding, &mut mounts)?;
            // Other sessions' checkouts stay closed inside a writable storage
            // directory, also those created later.
            let roots = worktrees.all().chain(self.task_worktrees.as_deref());
            for root in roots.filter_map(real) {
                let above = root.ancestors().find_map(|above| mounts.get(above));
                if above == Some(&Mount::Writable) && !mounts.contains_key(&root) {
                    mounts.insert(root, Mount::ReadOnly);
                }
            }
        }
        let mut closed: BTreeSet<PathBuf> = self.hidden.iter().map(|path| resolved(path)).collect();
        // Every session's contract.
        closed.insert(resolved(machine_state));
        for grant in access {
            let grant = self
                .access
                .get(grant)
                .with_context(|| format!("granting {grant}: this Machine does not define it"))?;
            for path in grant.readable.iter().chain(&grant.writable) {
                closed.remove(&resolved(path));
            }
            for path in grant.readable.iter().filter_map(|path| real(path)) {
                mounts.insert(path, Mount::ReadOnly);
            }
            for path in grant.writable.iter().filter_map(|path| real(path)) {
                let mount = if managed.is_some() {
                    Mount::ReadOnly
                } else {
                    Mount::Writable
                };
                mounts.insert(path, mount);
            }
        }
        mounts.extend(closed.into_iter().map(|path| (path, Mount::Hidden)));
        for path in &self.devices {
            mounts.insert(path.clone(), Mount::Device);
        }
        for (path, source) in &self.replace {
            if let Some(path) = real(path) {
                let source = source.clone();
                mounts.insert(path, Mount::Replaced { source });
            }
        }
        let temporary = contract
            .environment
            .get("TMPDIR")
            .map_or_else(|| PathBuf::from("/var/tmp"), PathBuf::from);
        let temporary = resolved(&temporary);
        let var_tmp = resolved(Path::new("/var/tmp"));
        // Commands beside the session see another `/tmp`; what closes a path
        // must be there for them too.
        let storage = if temporary.starts_with("/tmp") {
            &var_tmp
        } else {
            &temporary
        };
        let scratch = storage.join(SCRATCH).join(&contract.session_id);
        let private = [
            (temporary.clone(), "tmpdir".to_owned()),
            (resolved(Path::new("/tmp")), "tmp".to_owned()),
            (var_tmp.clone(), "var-tmp".to_owned()),
        ];
        let further = self.private.iter().enumerate();
        let further = further.map(|(index, path)| (resolved(path), format!("private-{index}")));
        for (path, name) in private.into_iter().chain(further) {
            mounts.insert(path, Mount::Private { name });
        }
        // Other sessions' connections to Matrix.
        let calls = crate::managed_calls::host::socket_root()?;
        let above = calls.ancestors().find_map(|above| mounts.get(above));
        if !matches!(above, Some(Mount::Private { .. })) {
            mounts.insert(calls, Mount::Hidden);
        }
        own_state(contract, directory, &mut mounts)?;
        Ok(View {
            access: access.clone(),
            write: write.clone(),
            machine_writable,
            scratch,
            mounts,
        })
    }

    /// The project's Git store and task worktrees, without its hooks: those
    /// run as the owner, outside any view.
    fn own_checkouts(
        &self,
        binding: &BindingV1,
        mounts: &mut BTreeMap<PathBuf, Mount>,
    ) -> Result<()> {
        if let Some(store) = git_store(Path::new(&binding.workspace.source_path)) {
            private_directory(&store.join("hooks"))?;
            for hooks in hook_directories(&store) {
                mounts.insert(hooks, Mount::ReadOnly);
            }
            mounts.insert(store, Mount::Writable);
        }
        let project = Path::new(&binding.workspace.id);
        let plain = matches!(
            project.components().collect::<Vec<_>>()[..],
            [Component::Normal(_)]
        );
        if let Some(root) = self.task_worktrees.as_ref().filter(|_| plain) {
            let own = root.join(project);
            private_directory(&own)?;
            // A link would open what it points to.
            let plain = real(root).map(|root| root.join(project));
            if let Some(own) = real(&own).filter(|own| Some(own) == plain.as_ref()) {
                mounts.insert(own, Mount::Writable);
            }
        }
        Ok(())
    }
}

/// The real location of a path that exists.
fn real(path: &Path) -> Option<PathBuf> {
    path.canonicalize().ok()
}

/// The real location, also of a path that does not exist yet.
fn resolved(path: &Path) -> PathBuf {
    path.ancestors()
        .find_map(|above| {
            let rest = path.strip_prefix(above).ok()?;
            let above = real(above)?;
            Some(if rest.as_os_str().is_empty() {
                above
            } else {
                above.join(rest)
            })
        })
        .unwrap_or_else(|| path.to_owned())
}

fn private_directory(path: &Path) -> Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .with_context(|| format!("creating {}", path.display()))
}

/// The shared Git directory of the checkout that holds `source`.
fn git_store(source: &Path) -> Option<PathBuf> {
    let entry = source
        .ancestors()
        .map(|above| above.join(".git"))
        .find(|entry| entry.exists())?;
    if entry.is_dir() {
        return real(&entry);
    }
    let text = std::fs::read_to_string(&entry).ok()?;
    let own = entry.parent()?.join(text.trim().strip_prefix("gitdir: ")?);
    let common = std::fs::read_to_string(own.join("commondir")).ok();
    real(&common.map_or(own.clone(), |common| own.join(common.trim())))
}

/// Hook directories of a Git store and of the submodules in it.
fn hook_directories(store: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut open = vec![(store.to_owned(), 0)];
    while let Some((directory, depth)) = open.pop() {
        if directory.join("HEAD").is_file() {
            found.extend(real(&directory.join("hooks")));
            open.push((directory.join("modules"), depth));
        } else if depth < 6 {
            // A submodule is stored by its path, which may have several parts.
            for entry in std::fs::read_dir(&directory)
                .into_iter()
                .flatten()
                .flatten()
            {
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    open.push((entry.path(), depth + 1));
                }
            }
        }
    }
    found
}

/// The caller's view for a managed call: the same paths closed, nothing
/// writable, and private storage of its own.
fn managed_view(
    caller: &View,
    contract: &LaunchContract,
    directory: &Path,
    machine_state: &Path,
) -> Result<View> {
    let machine_state = resolved(machine_state);
    let mut mounts: BTreeMap<PathBuf, Mount> = caller
        .mounts
        .iter()
        // What the caller itself needed from there is not the child's.
        .filter(|(path, _)| **path == machine_state || !path.starts_with(&machine_state))
        .map(|(path, mount)| {
            let mount = match mount {
                Mount::Writable => Mount::ReadOnly,
                other => other.clone(),
            };
            (path.clone(), mount)
        })
        .collect();
    if let Some(temporary) = contract.environment.get("TMPDIR") {
        let name = "tmpdir".to_owned();
        mounts.insert(resolved(Path::new(temporary)), Mount::Private { name });
    }
    own_state(contract, directory, &mut mounts)?;
    let storage = caller.scratch.parent().context("no private storage")?;
    Ok(View {
        access: caller.access.clone(),
        write: BTreeSet::new(),
        machine_writable: 0,
        scratch: storage.join(&contract.session_id),
        mounts,
    })
}

/// Open what the session itself needs from the Machine's state.
fn own_state(
    contract: &LaunchContract,
    directory: &Path,
    mounts: &mut BTreeMap<PathBuf, Mount>,
) -> Result<()> {
    let managed = contract.managed.as_ref();
    let own = directory.join("project-environment");
    private_directory(&own)?;
    for (path, mount) in [
        (Some(own), Mount::Writable),
        (Some(directory.join("executor-home")), Mount::Writable),
        (
            Some(PathBuf::from(&contract.binding.workspace.cwd)),
            if managed.is_some() {
                Mount::ReadOnly
            } else {
                Mount::Writable
            },
        ),
        (
            managed.and_then(|managed| Path::new(&managed.round_path).parent().map(Path::to_owned)),
            Mount::ReadOnly,
        ),
        (
            Path::new(&contract.executor.command)
                .parent()
                .and_then(Path::parent)
                .map(Path::to_owned),
            Mount::ReadOnly,
        ),
        (
            contract
                .agent_cli
                .as_ref()
                .and_then(|cli| Path::new(&cli.command).parent())
                .map(Path::to_owned),
            Mount::ReadOnly,
        ),
    ] {
        let Some(path) = path.map(|path| resolved(&path)) else {
            continue;
        };
        let above = path.ancestors().find_map(|above| mounts.get(above));
        if mount == Mount::Writable || above == Some(&Mount::Hidden) {
            mounts.insert(path, mount);
        }
    }
    Ok(())
}

fn admitted_path(root: &Path, session_id: &str) -> PathBuf {
    root.join(ADMITTED).join(format!("{session_id}.json"))
}

/// The access a session was admitted with; `None` when none is recorded.
pub(super) fn admitted(root: &Path, session_id: &str) -> Result<Option<Isolation>> {
    match std::fs::read(admitted_path(root, session_id)) {
        Ok(bytes) => {
            let isolation: Isolation =
                serde_json::from_slice(&bytes).context("invalid admitted access")?;
            ensure!(isolation.schema == 1, "unsupported admitted access");
            Ok(Some(isolation))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).context("reading the admitted access"),
    }
}

impl Manager {
    /// Read and follow the Machine's isolation settings.
    ///
    /// # Errors
    /// When the settings are unreadable.
    pub fn with_isolation(mut self, policy: Option<&Path>) -> Result<Self> {
        self.isolation = policy.map(Policy::read).transpose()?;
        Ok(self)
    }

    fn machine_state(&self) -> &Path {
        &self.state_dir
    }

    /// Refuse a session whose access this Machine does not define, or whose
    /// isolation it cannot enforce.
    pub(super) async fn check_isolation(
        &self,
        session_id: &str,
        selection: &Selection,
        workspaces: &[MachineWorkspace],
    ) -> Result<(), Refused> {
        let unavailable =
            |step: &str| Refused::new("isolation", format!("cannot be enforced here: {step}"));
        let stored = admitted(&self.root, session_id)
            .map_err(|cause| unavailable(&format!("the session's stored access: {cause:#}")))?;
        let isolated = if let Some(stored) = stored {
            stored.view.is_some()
        } else if self.root.join(session_id).exists() {
            // Started before this Machine knew isolation.
            false
        } else {
            // Without settings nothing can be granted, and nobody is isolated.
            let none = Policy::default();
            let policy = self.isolation.as_ref().unwrap_or(&none);
            policy.check(selection, self.machine_state(), &self.worktrees, workspaces)?;
            policy.covers(&selection.project) && selection.profile != Profile::HostAdmin
        };
        if isolated {
            if !self.project_environments.covers(&selection.project) {
                return Err(unavailable(NO_ENVIRONMENT));
            }
            self.probe_sandbox()
                .await
                .map_err(|step| unavailable(&step))?;
        }
        Ok(())
    }

    /// Create an empty view once; only success is remembered.
    async fn probe_sandbox(&self) -> Result<(), String> {
        self.sandbox_works
            .get_or_try_init(|| async {
                let sandbox = self
                    .configuration
                    .as_ref()
                    .and_then(|configuration| configuration.sandbox.as_ref())
                    .ok_or("this release has no sandbox program")?;
                let view = View {
                    access: BTreeSet::new(),
                    write: BTreeSet::new(),
                    machine_writable: 0,
                    scratch: PathBuf::new(),
                    mounts: BTreeMap::new(),
                };
                let probe = tokio::process::Command::new(sandbox)
                    .args(view.arguments(None, Path::new("/")))
                    .args([sandbox.as_os_str(), "--version".as_ref()])
                    .stdin(std::process::Stdio::null())
                    .kill_on_drop(true)
                    .output();
                let output = tokio::time::timeout(std::time::Duration::from_secs(10), probe)
                    .await
                    .map_err(|cause| format!("creating a view took too long: {cause}"))?
                    .map_err(|cause| format!("the sandbox program does not start: {cause}"))?;
                if output.status.success() {
                    return Ok(());
                }
                let error = String::from_utf8_lossy(&output.stderr);
                let line: String = error
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .take(200)
                    .collect();
                Err(format!("creating a view failed: {line}"))
            })
            .await
            .copied()
    }

    /// Store what the keeper in `directory` may reach. The first decision for
    /// a session stays, also for a keeper that recovery creates.
    pub(super) fn admit_isolation(
        &self,
        directory: &Path,
        contract: &LaunchContract,
    ) -> Result<()> {
        let path = directory.join(view::FILE);
        if path.exists() {
            return Ok(());
        }
        let session_id = &contract.session_id;
        let isolation = match admitted(&self.root, session_id)? {
            Some(isolation) => isolation,
            None => Isolation::new(self.decide(directory, contract)?),
        };
        if self.isolation.is_none() && isolation.view.is_none() {
            // Exactly the files of earlier releases.
            return Ok(());
        }
        private_directory(&self.root.join(ADMITTED))?;
        environment::write(&admitted_path(&self.root, session_id), &isolation)?;
        environment::write(&path, &isolation)?;
        Ok(())
    }

    fn decide(&self, directory: &Path, contract: &LaunchContract) -> Result<Option<View>> {
        let parent = contract.binding.managed.as_ref();
        let parent = parent.map(|managed| managed.parent_session_id.as_str());
        if let Some(stored) = parent
            .map(|parent| admitted(&self.root, parent))
            .transpose()?
        {
            // A managed call sees what its caller sees, whatever the settings
            // are by now.
            if let Some(Isolation { view, .. }) = stored {
                return view
                    .map(|view| managed_view(&view, contract, directory, self.machine_state()))
                    .transpose();
            }
        }
        let Some(policy) = &self.isolation else {
            return Ok(None);
        };
        // A session from before isolation keeps what it had.
        if self
            .root
            .join("recoveries")
            .join(&contract.session_id)
            .exists()
        {
            return Ok(None);
        }
        let project = &contract.binding.workspace.id;
        let none = BTreeSet::new();
        let resolve = |access: &BTreeSet<String>, write: &BTreeSet<String>| {
            policy
                .resolve(
                    contract,
                    directory,
                    self.machine_state(),
                    &self.worktrees,
                    access,
                    write,
                )
                .map(Some)
        };
        if !policy.covers(project) || parent.is_some_and(|parent| self.root.join(parent).exists()) {
            return Ok(None);
        }
        if parent.is_some() {
            return resolve(&none, &none);
        }
        ensure!(self.project_environments.covers(project), NO_ENVIRONMENT);
        let selection = environment::selected(directory, project)?
            .unwrap_or_else(|| Selection::default_for(project));
        if selection.profile == Profile::HostAdmin {
            return Ok(None);
        }
        resolve(&selection.access, &selection.write)
    }

    /// The view that everything run for the session outside its keeper needs.
    ///
    /// # Errors
    /// Why it cannot be told; nothing may then run for the session.
    pub fn session_view(&self, session_id: &str) -> Result<Option<SessionView>, String> {
        if !crate::execution_protocol::valid_operation_id(session_id) {
            return Ok(None);
        }
        let Some(view) = admitted(&self.root, session_id)
            .map_err(|error| format!("{error:#}"))?
            .and_then(|isolation| isolation.view)
        else {
            return Ok(None);
        };
        let sandbox = self
            .configuration
            .as_ref()
            .and_then(|configuration| configuration.sandbox.clone())
            .ok_or("this release has no sandbox program")?;
        Ok(Some(view.for_commands(sandbox)))
    }

    /// Whether the keeper runs in the mode that was stored for it.
    pub(super) fn isolation_confirmed(
        &self,
        directory: &Path,
        initialization: &serde_json::Value,
    ) -> bool {
        let Ok(stored) = view::read(directory) else {
            return false;
        };
        let reported = &initialization[view::INITIALIZATION_KEY]["isolated"];
        stored.is_some() == (*reported == true)
    }

    /// Why a keeper did not start: the step that failed, when isolation did.
    pub(super) fn not_started(&self, session_id: &str, reason: Refusal) -> Response {
        std::fs::read_to_string(self.root.join(session_id).join(view::FAILURE)).map_or(
            Response::Refused { reason },
            |step| Response::EnvironmentRefused {
                refused: Refused::new("isolation", format!("could not be set up: {step}")),
            },
        )
    }

    /// The session is gone: drop its private storage, then what it was
    /// admitted with. The record stays when something could not be removed.
    pub(super) fn forget_isolation(&self, session_id: &str) {
        let record = admitted_path(&self.root, session_id);
        let Ok(Some(isolation)) = admitted(&self.root, session_id) else {
            return;
        };
        let session_id = session_id.to_owned();
        let remove = move || {
            let owned = isolation.view.as_ref().is_none_or(|view| {
                view.scratch.file_name().and_then(std::ffi::OsStr::to_str) == Some(&session_id)
            });
            let removed = match &isolation.view {
                Some(view) if owned => view::remove_scratch(&view.scratch),
                _ => Ok(()),
            };
            match removed {
                Ok(()) => drop(std::fs::remove_file(record)),
                Err(error) => {
                    tracing::warn!(%session_id, %error, "private session storage not removed");
                }
            }
        };
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => drop(runtime.spawn_blocking(remove)),
            Err(_) => remove(),
        }
    }
}

#[cfg(test)]
#[path = "isolation/tests.rs"]
mod tests;

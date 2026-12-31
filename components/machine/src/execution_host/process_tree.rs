//! Every native start runs in a cgroup of its own, so a stop ends its whole tree.
//!
//! The pinned executor stops a process by killing its process group, and only
//! while it has not seen the process exit. Once the command's shell is gone,
//! `process/terminate` answers `running: false` and kills nothing, yet the
//! descendants it left (a `just` waiting on a hung test, a `server &`) keep the
//! process's output pipes open, so the executor never reports it closed. Its
//! stop then stays unconfirmed on every turn and the tree runs indefinitely.
//! Descendants that start their own process group or session escape the
//! executor's group kill as well.
//!
//! The keeper therefore creates a child cgroup of its own (verified delegated)
//! cgroup for each newly admitted start and has the executor launch the
//! command through `<keeper> __enter-cgroup <cgroup.procs> <arg0> <argv...>`,
//! which joins that cgroup and execs the command (same PID, group, session,
//! environment and exit status). A stop captures, in admission order, the
//! trees of the starts admitted before it; once the executor has answered the
//! stop, the keeper writes `cgroup.kill` to each, which the kernel applies
//! atomically to every member, forks and detached descendants included, and
//! then removes each emptied tree. A launch that had not joined yet finds its
//! tree gone and does not run. Trees hold no descriptor of their own: each is
//! reopened beneath the keeper's one scope descriptor and checked by inode.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};

/// The hidden keeper subcommand a wrapped start runs first.
pub const ENTER_CGROUP: &str = "__enter-cgroup";
/// What a wrapped launch exits with when its tree was stopped before it ran.
pub const STOPPED_BEFORE_START: i32 = 137;
/// Tracked trees; beyond it new starts run unwrapped rather than evicting.
const MAX_TREES: usize = 4096;
/// Argument bytes a wrapped start may carry.
const MAX_WRAPPED_ARGV_BYTES: usize = 1 << 20;
#[cfg(target_os = "linux")]
const TREE_PREFIX: &str = "exec-";

/// The process id a native `process/start` or `process/terminate` names.
pub(super) fn process_id(params: &Value) -> Option<&str> {
    params
        .get("processId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
}

/// Native `process/start` params whose command first enters `procs`, or
/// `None` for params that are not wrapped: a non-string argv, or an explicit
/// dynamic-loader setting (in `env` or `envPolicy.set`) that must apply only
/// to the requested program.
pub(super) fn wrap_start(params: &Value, helper: &Path, procs: &Path) -> Option<Value> {
    let sets_loader = |env: Option<&Value>| {
        env.and_then(Value::as_object)
            .is_some_and(|env| env.keys().any(|name| name.starts_with("LD_")))
    };
    if sets_loader(params.get("env")) || sets_loader(params.pointer("/envPolicy/set")) {
        return None;
    }
    let argv: Vec<&str> = params
        .get("argv")?
        .as_array()?
        .iter()
        .map(Value::as_str)
        .collect::<Option<_>>()?;
    let program = *argv.first()?;
    // Wrapping adds the helper, the tree and a copy of argv[0]: keep the frame
    // far below the native limit; an outsized start runs unwrapped.
    if argv.iter().map(|arg| arg.len()).sum::<usize>() + 2 * program.len() > MAX_WRAPPED_ARGV_BYTES
    {
        return None;
    }
    let arg0 = match params.get("arg0") {
        None | Some(Value::Null) => program,
        Some(Value::String(arg0)) => arg0.as_str(),
        Some(_) => return None,
    };
    let mut wrapped = vec![
        helper.to_str()?.to_owned(),
        ENTER_CGROUP.to_owned(),
        procs.to_str()?.to_owned(),
        arg0.to_owned(),
    ];
    wrapped.extend(argv.iter().map(|arg| (*arg).to_owned()));
    let mut params = params.clone();
    let object = params.as_object_mut()?;
    object.insert("argv".into(), json!(wrapped));
    object.insert("arg0".into(), Value::Null);
    Some(params)
}

/// `__enter-cgroup <cgroup.procs> <arg0> <program> [args...]`: join the tree,
/// then become the command. A tree that no longer exists, was renamed or was
/// removed while being joined (`ENOENT`, `ENODEV`) was stopped before the
/// launch joined it: the command does not run. Any other failure to join
/// (an executor sandbox without cgroupfs access) runs it unwrapped; its stop
/// is then the executor's alone. Returns only when the command does not run.
#[cfg(unix)]
pub fn enter_and_exec(args: &[std::ffi::OsString]) -> (i32, std::io::Error) {
    use std::os::unix::process::CommandExt as _;
    let [procs, arg0, program, rest @ ..] = args else {
        return (
            126,
            std::io::Error::other("usage: __enter-cgroup <procs> <arg0> <program> [args...]"),
        );
    };
    #[cfg(target_os = "linux")]
    if let Err(error) = linux::join(Path::new(procs))
        && (error.kind() == std::io::ErrorKind::NotFound
            || error.raw_os_error() == Some(rustix::io::Errno::NODEV.raw_os_error()))
    {
        return (STOPPED_BEFORE_START, error);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = procs;
    let error = std::process::Command::new(program)
        .arg0(arg0)
        .args(rest)
        .exec();
    let code = if error.kind() == std::io::ErrorKind::NotFound {
        127
    } else {
        126
    };
    (code, error)
}

struct Entry {
    id: u64,
    #[cfg(target_os = "linux")]
    name: String,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    inode: u64,
    /// The native process; `None` is the keeper's own project shell, which no
    /// caller-chosen process ID can name and a gone worker does not end.
    process: Option<String>,
    /// The executor accepted the start (`Some(true)`) or refused it.
    started: Option<bool>,
    /// The executor reported this start's process closed.
    closed: bool,
    /// `process/closed` arrived before the start's reply.
    closed_early: bool,
    /// A user MCP server's exit arrived before its start's reply.
    ended_early: bool,
    /// A kill was requested (stop, refusal, ended server, lost ownership):
    /// every member is killed, repeatedly, until the tree is gone.
    kill: bool,
    /// The last kill could not be written.
    kill_failed: bool,
}

impl Entry {
    /// Removable once empty: its process closed or its tree was killed.
    fn retiring(&self) -> bool {
        self.kill || self.closed
    }
}

/// The trees of a keeper's admitted starts, in admission order. Recorded and
/// captured under the ledger lock.
pub(super) struct Trees {
    #[cfg(target_os = "linux")]
    scope: Option<linux::Scope>,
    entries: Vec<Entry>,
    /// Native start request id to its tree id.
    starts: HashMap<u64, u64>,
    #[cfg(target_os = "linux")]
    next: u64,
    /// Out-of-memory kills of removed trees, by process; only nonzero ones.
    out_of_memory: HashMap<String, u64>,
    /// A limited cgroup for starts that get no tree of their own.
    shared: Option<PathBuf>,
    /// `kill_all` ran: nothing may outlive the keeper.
    ended: bool,
}

impl Trees {
    /// A keeper's trees; a read-only managed environment runs unwrapped.
    pub(super) fn for_keeper(read_only: bool) -> Self {
        if read_only {
            Self::disabled()
        } else {
            Self::own()
        }
    }

    /// Trees under this keeper's own cgroup, once it proved it can create,
    /// freeze, kill and remove one there.
    pub(super) fn own() -> Self {
        Self {
            #[cfg(target_os = "linux")]
            scope: linux::Scope::own(),
            ..Self::disabled()
        }
    }

    /// Trees beneath `workload`, a cgroup this keeper created and limited.
    #[cfg(target_os = "linux")]
    pub(super) fn within(workload: &super::limits::Workload) -> Self {
        Self {
            scope: linux::Scope::at(workload.path.clone()),
            shared: Some(workload.shared.clone()),
            ..Self::disabled()
        }
    }

    /// Processes the kernel killed for lack of memory in the trees of
    /// `process`. Nonzero only where the trees have a memory controller.
    pub(super) fn out_of_memory(&self, process: &str) -> u64 {
        #[cfg(target_os = "linux")]
        let live: u64 = self.scope.as_ref().map_or(0, |scope| {
            self.entries
                .iter()
                .filter(|entry| entry.process.as_deref() == Some(process))
                .map(|entry| scope.oom_kills(&entry.name, entry.inode))
                .sum()
        });
        #[cfg(not(target_os = "linux"))]
        let live = 0;
        live + self.out_of_memory.get(process).copied().unwrap_or(0)
    }

    /// Whether a start can get a cgroup at all.
    pub(super) fn usable(&self) -> bool {
        #[cfg(target_os = "linux")]
        return self.scope.is_some();
        #[cfg(not(target_os = "linux"))]
        false
    }

    /// The tree of the project shell, which lives as long as the keeper.
    pub(super) fn admit_project_shell(&mut self) -> Option<PathBuf> {
        self.admit(None)
            .map(|(_, procs)| procs)
            .or_else(|| self.shared_procs())
    }

    fn shared_procs(&self) -> Option<PathBuf> {
        Some(self.shared.as_ref()?.join("cgroup.procs"))
    }

    /// Kill the shared cgroup's members; whether it still has any.
    fn kill_shared(&self) -> bool {
        self.shared.as_ref().is_some_and(|shared| {
            let _ = std::fs::write(shared.join("cgroup.kill"), "1");
            std::fs::read_to_string(shared.join("cgroup.procs"))
                .is_ok_and(|members| !members.trim().is_empty())
        })
    }

    /// No trees: every start runs unwrapped.
    pub(super) fn disabled() -> Self {
        Self {
            #[cfg(target_os = "linux")]
            scope: None,
            entries: Vec::new(),
            starts: HashMap::new(),
            #[cfg(target_os = "linux")]
            next: 1,
            out_of_memory: HashMap::new(),
            shared: None,
            ended: false,
        }
    }

    /// Create the tree of newly admitted start `id` of `process`, returning
    /// its `cgroup.procs`; `None` runs the start unwrapped.
    pub(super) fn admit_start(&mut self, process: &str, id: u64) -> Option<PathBuf> {
        let (tree, procs) = self.admit(Some(process))?;
        self.starts.insert(id, tree);
        Some(procs)
    }

    fn admit(&mut self, process: Option<&str>) -> Option<(u64, PathBuf)> {
        if self.entries.len() >= MAX_TREES {
            tracing::warn!(
                event_name = signal_codes::SignalCode::CowboyExecutionTreeCapacity.as_str(),
                "too many tracked process trees; this start runs without one"
            );
            return None;
        }
        #[cfg(target_os = "linux")]
        {
            let scope = self.scope.as_ref()?;
            match scope.create() {
                Ok((name, inode)) => {
                    let procs = scope.path.join(&name).join("cgroup.procs");
                    let tree = self.next;
                    self.next += 1;
                    self.entries.push(Entry {
                        id: tree,
                        name,
                        inode,
                        process: process.map(str::to_owned),
                        started: None,
                        closed: false,
                        closed_early: false,
                        ended_early: false,
                        kill: false,
                        kill_failed: false,
                    });
                    Some((tree, procs))
                }
                Err(error) => {
                    tracing::warn!(
                        event_name = signal_codes::SignalCode::CowboyExecutionTreeUnavailable.as_str(),
                        %error,
                        "a start runs without a process tree"
                    );
                    None
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = process;
            None
        }
    }

    /// Forget the tree of start `id` whose frame was never sent.
    pub(super) fn abandon(&mut self, id: u64) {
        if let Some(tree) = self.starts.remove(&id) {
            self.kill(&[tree]);
        }
    }

    fn entry(&mut self, tree: u64) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|entry| entry.id == tree)
    }

    /// The trees of every start of `process` admitted so far.
    pub(super) fn of(&self, process: &str) -> Vec<u64> {
        self.entries
            .iter()
            .filter(|entry| entry.process.as_deref() == Some(process))
            .map(|entry| entry.id)
            .collect()
    }

    /// Every tree not already being killed: a gone worker's processes.
    pub(super) fn unkilled(&self) -> Vec<u64> {
        self.entries
            .iter()
            .filter(|entry| !entry.kill && entry.process.is_some())
            .map(|entry| entry.id)
            .collect()
    }

    /// A user MCP server `process` exited: the tree of its accepted start
    /// that has not closed, or else, for a start still awaiting its reply,
    /// the exit is remembered and its tree is killed once accepted.
    pub(super) fn ended(&mut self, process: &str) -> Option<u64> {
        if let Some(entry) = self.entries.iter().find(|entry| {
            entry.process.as_deref() == Some(process)
                && entry.started == Some(true)
                && !entry.closed
                && !entry.kill
        }) {
            return Some(entry.id);
        }
        if let Some(entry) = self.entries.iter_mut().find(|entry| {
            entry.process.as_deref() == Some(process)
                && entry.started.is_none()
                && !entry.ended_early
        }) {
            entry.ended_early = true;
        }
        None
    }

    /// The executor answered native request `id`: settle a start's outcome.
    /// A refused start never ran: its tree is killed (a launch racing the
    /// refusal). An accepted start applies a close or a server exit that
    /// arrived before its reply.
    pub(super) fn replied(&mut self, id: u64, succeeded: bool) {
        let Some(tree) = self.starts.remove(&id) else {
            return;
        };
        let Some(entry) = self.entry(tree) else {
            return;
        };
        entry.started = Some(succeeded);
        let kill = !succeeded || entry.ended_early;
        if succeeded && entry.closed_early {
            entry.closed = true;
        }
        if kill {
            self.kill(&[tree]);
        }
    }

    /// The executor reported `process` closed. Its closes arrive in start
    /// order, one per accepted start: the earliest accepted start not yet
    /// closed, whether or not its tree was stopped, or else the start still
    /// awaiting its reply. A normal close kills nothing: members that no
    /// longer hold the output keep running, and the tree is removed once
    /// empty.
    pub(super) fn closed(&mut self, process: &str) {
        if let Some(entry) = self.entries.iter_mut().find(|entry| {
            entry.process.as_deref() == Some(process)
                && entry.started == Some(true)
                && !entry.closed
        }) {
            entry.closed = true;
        } else if let Some(entry) = self.entries.iter_mut().find(|entry| {
            entry.process.as_deref() == Some(process)
                && entry.started.is_none()
                && !entry.closed_early
        }) {
            entry.closed_early = true;
        }
    }

    /// Fence and kill trees: each is frozen first, so a launch that joins
    /// later is frozen before it runs anything, then every member is killed.
    /// False if any kill could not be written (the reaper retries).
    pub(super) fn kill(&mut self, trees: &[u64]) -> bool {
        let mut all = true;
        #[cfg(target_os = "linux")]
        let scope = self.scope.as_ref();
        for entry in &mut self.entries {
            if !trees.contains(&entry.id) {
                continue;
            }
            entry.kill = true;
            #[cfg(target_os = "linux")]
            if let Some(scope) = scope {
                entry.kill_failed = !scope.kill(&entry.name, entry.inode);
            }
            all &= !entry.kill_failed;
        }
        if !all {
            tracing::warn!(
                event_name = signal_codes::SignalCode::CowboyExecutionTreeKillFailed.as_str(),
                "a process tree could not be killed; retrying"
            );
        }
        all
    }

    /// Kill every tree: the keeper's ownership of its processes ends.
    pub(super) fn kill_all(&mut self) {
        let trees: Vec<u64> = self.entries.iter().map(|entry| entry.id).collect();
        self.kill(&trees);
        self.ended = true;
    }

    /// Kill again what is being killed (a launch that joined late, a failed
    /// kill), and remove retiring trees that are empty, only `trees` when
    /// given. Returns how many retiring trees among those considered remain.
    pub(super) fn reap(&mut self, trees: Option<&[u64]>) -> usize {
        #[cfg(target_os = "linux")]
        let scope = self.scope.as_ref();
        let mut remaining = 0;
        #[cfg(target_os = "linux")]
        let out_of_memory = &mut self.out_of_memory;
        self.entries.retain_mut(|entry| {
            if !entry.retiring() || trees.is_some_and(|trees| !trees.contains(&entry.id)) {
                return true;
            }
            #[cfg(target_os = "linux")]
            let gone = scope.is_none_or(|scope| {
                if entry.kill {
                    entry.kill_failed = !scope.kill(&entry.name, entry.inode);
                }
                let kills = scope.oom_kills(&entry.name, entry.inode);
                let removed = scope.remove(&entry.name, entry.inode);
                if removed
                    && kills > 0
                    && out_of_memory.len() < MAX_TREES
                    && let Some(process) = &entry.process
                {
                    *out_of_memory.entry(process.clone()).or_default() += kills;
                }
                removed
            });
            #[cfg(not(target_os = "linux"))]
            let gone = true;
            remaining += usize::from(!gone);
            !gone
        });
        let live: std::collections::HashSet<u64> =
            self.entries.iter().map(|entry| entry.id).collect();
        self.starts.retain(|_, tree| live.contains(tree));
        if self.ended && trees.is_none() {
            remaining += usize::from(self.kill_shared());
        }
        remaining
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }
}

/// A stopped tree is removed as soon as it empties, within this bound; the
/// reaper's tick retries what remains.
const TREE_SETTLE_ATTEMPTS: usize = 40;
const TREE_SETTLE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);

impl super::Host {
    /// For newly admitted start `id`: its native params running in a new
    /// tree of its own, or `None` to send them unchanged.
    /// An isolated session's start is always replaced: it runs only once the
    /// keeper has placed it.
    pub(super) fn start_in_tree(&self, process: &str, id: u64, native: &Value) -> Option<Value> {
        let helper = self.tree_helper.as_deref()?;
        if let Some(view) = self.view.as_ref().filter(|_| !self.read_only) {
            // Without a tree of its own a stop could not end it: it then fails.
            let procs = self.trees.lock().admit_start(process, id);
            return Some(view.starts.start(native, helper, procs.as_deref()));
        }
        // Only params that will be wrapped get a tree.
        wrap_start(native, helper, Path::new(""))?;
        let procs = {
            let mut trees = self.trees.lock();
            trees
                .admit_start(process, id)
                .or_else(|| trees.shared_procs())
        }?;
        let wrapped = wrap_start(native, helper, &procs);
        if wrapped.is_none() {
            self.trees.lock().abandon(id);
        }
        wrapped
    }

    /// The backend is gone: no outcome can be observed any more, and the
    /// keeper's ownership of every process it started ends.
    pub(super) fn lose_backend(&self) {
        self.ledger.lock().lose();
        self.user_mcp.lock().on_backend_lost();
        if let Some(project) = &self.project {
            project.stop();
        }
        self.trees.lock().kill_all();
    }

    /// Remove every retiring tree once empty, within the settle bound.
    /// Records whether every tree is gone: only then is a shutdown closed.
    pub(super) async fn settle_trees(&self) {
        for _ in 0..TREE_SETTLE_ATTEMPTS {
            if self.trees.lock().reap(None) == 0 {
                self.trees_settled
                    .store(true, std::sync::atomic::Ordering::Release);
                return;
            }
            tokio::time::sleep(TREE_SETTLE_INTERVAL).await;
        }
        tracing::warn!(
            event_name = signal_codes::SignalCode::CowboyExecutionTreesUnsettled.as_str(),
            "process trees remain after the backend stopped"
        );
    }

    /// Whether every tree is gone since the backend stopped; a tree that took
    /// longer than the settle bound is rechecked here, on a shutdown retry.
    pub(super) fn trees_gone(&self) -> bool {
        use std::sync::atomic::Ordering;
        if self.trees_settled.load(Ordering::Acquire) {
            return true;
        }
        let gone = self.trees.lock().reap(None) == 0;
        if gone {
            self.trees_settled.store(true, Ordering::Release);
        }
        gone
    }

    /// Fence and kill `trees` now, then remove them as soon as they empty.
    /// False if a kill could not be written.
    pub(super) fn kill_trees(&self, trees: Vec<u64>) -> bool {
        if trees.is_empty() {
            return true;
        }
        let killed = self.trees.lock().kill(&trees);
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return killed;
        };
        let registry = Arc::clone(&self.trees);
        runtime.spawn(async move {
            for _ in 0..TREE_SETTLE_ATTEMPTS {
                if registry.lock().reap(Some(&trees)) == 0 {
                    return;
                }
                tokio::time::sleep(TREE_SETTLE_INTERVAL).await;
            }
        });
        killed
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::fs::File;
    use std::io::{Read as _, Write as _};
    use std::path::{Path, PathBuf};

    use rustix::fs::{
        AtFlags, Dir, FileType, Mode, OFlags, ResolveFlags, fstat, fstatfs, mkdirat, open, openat,
        openat2, unlinkat,
    };

    use super::TREE_PREFIX;

    const DIRECTORY: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);
    /// Bound of the nested cgroups removed beneath one tree per pass; a
    /// deeper or wider subtree is removed over several passes.
    const NESTED_BUDGET: usize = 256;
    const NESTED_DEPTH: u32 = 256;

    /// Join the cgroup whose `cgroup.procs` is `procs`.
    pub(in crate::execution_host) fn join(procs: &Path) -> std::io::Result<()> {
        let file: File = open(
            procs,
            OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?
        .into();
        (&file).write_all(b"0")
    }

    /// The keeper's own non-root cgroup v2 directory: one descriptor for
    /// every tree beneath it.
    pub(super) struct Scope {
        pub(super) path: PathBuf,
        directory: File,
    }

    impl Scope {
        pub(super) fn own() -> Option<Self> {
            Self::at(super::super::limits::own_cgroup()?)
        }

        /// The delegated cgroup `path`, once it proved usable.
        pub(super) fn at(path: PathBuf) -> Option<Self> {
            let directory: File = open(&path, DIRECTORY, Mode::empty()).ok()?.into();
            if fstatfs(&directory).ok()?.f_type != libc::CGROUP2_SUPER_MAGIC {
                return None;
            }
            let scope = Self { path, directory };
            // Delegation is proven, not assumed: create, freeze and kill, remove.
            let (name, inode) = scope.create().ok()?;
            let usable = scope.kill(&name, inode);
            (scope.remove(&name, inode) && usable).then_some(scope)
        }

        pub(super) fn create(&self) -> std::io::Result<(String, u64)> {
            let name = format!("{TREE_PREFIX}{}", uuid::Uuid::new_v4());
            mkdirat(&self.directory, name.as_str(), Mode::from_raw_mode(0o755))?;
            match self.open(&name, None) {
                Ok(directory) => Ok((name, fstat(&directory)?.st_ino)),
                Err(error) => {
                    let _ = unlinkat(&self.directory, name.as_str(), AtFlags::REMOVEDIR);
                    Err(error)
                }
            }
        }

        /// The tree directory `name`, only if it is still the one created.
        fn open(&self, name: &str, inode: Option<u64>) -> std::io::Result<File> {
            let directory: File = openat2(
                &self.directory,
                name,
                DIRECTORY,
                Mode::empty(),
                ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
            )?
            .into();
            if inode
                .is_some_and(|inode| fstat(&directory).map(|stat| stat.st_ino).ok() != Some(inode))
            {
                return Err(std::io::Error::other("process tree replaced"));
            }
            Ok(directory)
        }

        /// Freeze tree `name`, so a launch joining later is frozen before it
        /// runs anything, then kill every member; true when both were
        /// written or the tree no longer exists.
        pub(super) fn kill(&self, name: &str, inode: u64) -> bool {
            let directory = match self.open(name, Some(inode)) {
                Ok(directory) => directory,
                Err(error) => return error.kind() == std::io::ErrorKind::NotFound,
            };
            let write = |file: &str, value: &[u8]| {
                member(&directory, file, OFlags::WRONLY).and_then(|mut file| file.write_all(value))
            };
            write("cgroup.freeze", b"1").is_ok() && write("cgroup.kill", b"1").is_ok()
        }

        /// Processes of tree `name` the kernel killed for lack of memory.
        pub(super) fn oom_kills(&self, name: &str, inode: u64) -> u64 {
            let mut events = String::new();
            self.open(name, Some(inode))
                .and_then(|directory| member(&directory, "memory.events", OFlags::RDONLY))
                .and_then(|file| file.take(4096).read_to_string(&mut events))
                .map_or(0, |_| super::super::limits::oom_kills(&events))
        }

        /// Remove tree `name` once empty, nested empty cgroups first; true
        /// once it no longer exists.
        pub(super) fn remove(&self, name: &str, inode: u64) -> bool {
            let directory = match self.open(name, Some(inode)) {
                Ok(directory) => directory,
                Err(error) => return error.kind() == std::io::ErrorKind::NotFound,
            };
            if populated(&directory) != Some(false) {
                return false;
            }
            let mut budget = NESTED_BUDGET;
            remove_children(&directory, 0, &mut budget)
                && unlinkat(&self.directory, name, AtFlags::REMOVEDIR).is_ok()
        }
    }

    fn member(directory: &File, name: &str, flags: OFlags) -> std::io::Result<File> {
        Ok(openat(
            directory,
            name,
            flags | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?
        .into())
    }

    fn populated(directory: &File) -> Option<bool> {
        let mut events = String::new();
        member(directory, "cgroup.events", OFlags::RDONLY)
            .ok()?
            .take(4096)
            .read_to_string(&mut events)
            .ok()?;
        match events
            .lines()
            .find_map(|line| line.strip_prefix("populated "))
        {
            Some("0") => Some(false),
            Some("1") => Some(true),
            _ => None,
        }
    }

    /// Remove the (empty) cgroups beneath `directory`, deepest first.
    fn remove_children(directory: &File, depth: u32, budget: &mut usize) -> bool {
        if depth > NESTED_DEPTH {
            return false;
        }
        let Ok(entries) = Dir::read_from(directory) else {
            return false;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                return false;
            };
            let name = entry.file_name();
            if name.to_bytes() == b"."
                || name.to_bytes() == b".."
                || entry.file_type() != FileType::Directory
            {
                continue;
            }
            if *budget == 0 {
                return false;
            }
            *budget -= 1;
            let Ok(child) = openat(directory, name, DIRECTORY, Mode::empty()) else {
                return false;
            };
            let child: File = child.into();
            if !remove_children(&child, depth + 1, budget)
                || unlinkat(directory, name, AtFlags::REMOVEDIR).is_err()
            {
                return false;
            }
        }
        true
    }

    #[cfg(test)]
    pub(in crate::execution_host) fn members(procs: &Path) -> Vec<u32> {
        std::fs::read_to_string(procs)
            .map(|content| {
                content
                    .lines()
                    .filter_map(|line| line.trim().parse().ok())
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[cfg(all(test, target_os = "linux"))]
pub(super) mod fixture {
    use std::os::unix::process::CommandExt as _;
    use std::path::Path;
    use std::process::{Child, Command, Stdio};
    use std::time::Duration;

    pub(in crate::execution_host) use super::linux::members;

    /// Run `script` the way a wrapped start does: join `procs` before exec.
    pub(in crate::execution_host) fn run_in(procs: &Path, script: &str) -> Child {
        let procs = procs.to_owned();
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(script)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // SAFETY: open and write only, between fork and exec.
        #[allow(unsafe_code)]
        unsafe {
            command.pre_exec(move || super::linux::join(&procs));
        }
        command.spawn().unwrap()
    }

    /// Wait until `procs` lists no member, or the limit passes.
    pub(in crate::execution_host) fn emptied_within(procs: &Path, limit: Duration) -> bool {
        let start = std::time::Instant::now();
        while start.elapsed() < limit {
            if members(procs).is_empty() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrapped_start_enters_its_tree_then_runs_the_same_command() {
        let helper = Path::new("/keeper/cowboy-execution-host");
        let procs = Path::new("/sys/fs/cgroup/k/exec-1/cgroup.procs");
        let wrapped = wrap_start(
            &json!({"processId": "p", "argv": ["bash", "-lc", "echo hi"], "arg0": null, "env": {"A": "1"}}),
            helper,
            procs,
        )
        .unwrap();
        assert_eq!(
            wrapped["argv"],
            json!([
                "/keeper/cowboy-execution-host",
                ENTER_CGROUP,
                "/sys/fs/cgroup/k/exec-1/cgroup.procs",
                "bash",
                "bash",
                "-lc",
                "echo hi"
            ])
        );
        assert_eq!(wrapped["arg0"], Value::Null);
        assert_eq!(wrapped["env"], json!({"A": "1"}));
        let named = wrap_start(
            &json!({"processId": "p", "argv": ["/bin/sh", "-c", "x"], "arg0": "-sh"}),
            helper,
            procs,
        )
        .unwrap();
        assert_eq!(named["argv"][3], "-sh");
        assert_eq!(named["argv"][4], "/bin/sh");
        assert!(wrap_start(&json!({"processId": "p", "argv": []}), helper, procs).is_none());
        assert!(wrap_start(&json!({"processId": "p", "argv": [1]}), helper, procs).is_none());
        assert!(
            wrap_start(
                &json!({"processId": "p", "argv": ["x"], "env": {"LD_LIBRARY_PATH": "/l"}}),
                helper,
                procs
            )
            .is_none(),
            "loader settings apply only to the requested program"
        );
        assert!(
            wrap_start(
                &json!({"processId": "p", "argv": ["x"], "env": {}, "envPolicy": {"set": {"LD_PRELOAD": "/l"}}}),
                helper,
                procs
            )
            .is_none()
        );
        let huge = "x".repeat(MAX_WRAPPED_ARGV_BYTES);
        assert!(
            wrap_start(&json!({"processId": "p", "argv": [huge]}), helper, procs).is_none(),
            "an outsized start runs unwrapped"
        );
        assert_eq!(process_id(&json!({"processId": ""})), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn no_process_id_names_the_project_shell() {
        let mut trees = Trees::own();
        if trees.admit_project_shell().is_none() {
            eprintln!("no delegated cgroup v2 scope; trees are disabled here");
            return;
        }
        assert!(trees.of("matrix-project-shell").is_empty());
        assert!(trees.unkilled().is_empty());
        trees.admit_start("matrix-project-shell", u64::MAX).unwrap();
        assert_eq!(trees.of("matrix-project-shell").len(), 1);
        assert_eq!(trees.unkilled(), trees.of("matrix-project-shell"));
        trees.kill_all();
        assert_eq!(trees.reap(None), 0);
    }

    /// The incident shape: the started shell is gone, and what it left runs
    /// in another session, reparented away from it. Only its own tree's kill
    /// ends it; a stopped tree is fenced against late joins and removed.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_tree_kill_ends_detached_descendants_and_spares_other_trees() {
        let mut trees = Trees::own();
        let (Some(left), Some(other)) = (trees.admit_start("p", 1), trees.admit_start("q", 2))
        else {
            eprintln!("no delegated cgroup v2 scope; trees are disabled here");
            return;
        };
        trees.replied(1, true);
        trees.replied(2, true);
        let mut shell = fixture::run_in(&left, "setsid sleep 300 </dev/null & exit 0");
        assert!(shell.wait().unwrap().success());
        let mut unrelated = fixture::run_in(&other, "exec sleep 300");
        assert!(
            !fixture::members(&left).is_empty(),
            "the detached descendant outlives its shell inside the tree"
        );
        let stop = trees.of("p");
        assert!(trees.kill(&stop));
        // A launch joining the stopped tree late is frozen before it runs.
        let marker = std::env::temp_dir().join(format!("cowboy-late-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        // Like the helper: join after exec, then become the command.
        let mut late = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg("echo 0 > \"$0\" && exec touch \"$1\"")
            .arg(&left)
            .arg(&marker)
            .spawn()
            .unwrap();
        assert_eq!(
            fixture::members(&other).len(),
            1,
            "another tree is untouched"
        );
        assert!(
            settle(&mut trees, Some(&stop)),
            "the stopped tree is removed"
        );
        let _ = late.wait();
        assert!(!marker.exists(), "the late launch never ran");
        // Probe in a child, never this test process: a launch after removal
        // finds its stopped tree gone.
        let probe = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg("echo 0 > \"$0\"")
            .arg(&left)
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(!probe.success(), "the removed tree cannot be joined");
        assert_eq!(trees.len(), 1);

        // Ownership ending kills what remains.
        trees.kill_all();
        let _ = unrelated.wait();
        assert!(settle(&mut trees, None));
        assert_eq!(trees.len(), 0);
    }

    #[cfg(target_os = "linux")]
    fn settle(trees: &mut Trees, only: Option<&[u64]>) -> bool {
        for _ in 0..200 {
            if trees.reap(only) == 0 {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        false
    }

    /// A normal close never kills: what the command left that no longer
    /// holds its output keeps running, and the tree is removed once empty.
    /// Closes arrive per accepted start in order, so a stopped start's late
    /// close never lands on a replacement awaiting its reply.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_normal_close_keeps_detached_work_and_closes_match_their_start() {
        let mut trees = Trees::own();
        let Some(first) = trees.admit_start("p", 1) else {
            eprintln!("no delegated cgroup v2 scope; trees are disabled here");
            return;
        };
        trees.replied(1, true);
        let mut shell = fixture::run_in(
            &first,
            "setsid sleep 300 </dev/null >/dev/null 2>&1 & exit 0",
        );
        assert!(shell.wait().unwrap().success());
        trees.closed("p");
        assert_eq!(trees.reap(None), 1, "a closed tree with members stays");
        assert_eq!(
            fixture::members(&first).len(),
            1,
            "and its member is not killed"
        );

        // A stop of the first start, then a replacement awaiting its reply:
        // the first start's close is the first's, not the replacement's.
        let stop = trees.of("p");
        assert!(trees.kill(&stop));
        let second = trees.admit_start("p", 2).unwrap();
        trees.closed("p");
        trees.replied(2, true);
        let mut replacement = fixture::run_in(&second, "exec sleep 300");
        assert!(settle(&mut trees, Some(&stop)));
        assert_eq!(trees.len(), 1, "the replacement is not retired");
        assert_eq!(fixture::members(&second).len(), 1);

        // A server exit before its start's reply kills the tree once accepted.
        let third = trees.admit_start("m", 3).unwrap();
        assert_eq!(trees.ended("m"), None);
        let mut server = fixture::run_in(&third, "exec sleep 300");
        trees.replied(3, true);
        let _ = server.wait();
        assert!(fixture::emptied_within(
            &third,
            std::time::Duration::from_secs(2)
        ));

        trees.kill_all();
        let _ = replacement.wait();
        assert!(settle(&mut trees, None));
        assert_eq!(trees.len(), 0);
    }
}

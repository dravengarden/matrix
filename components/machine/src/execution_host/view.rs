//! The file view of an isolated session.
//!
//! The Machine decides what a session may reach and stores it beside the
//! launch contract. The keeper starts the native executor inside that view:
//! its own mount, process and IPC namespaces, entered as the plain user. File
//! tools, commands and everything they leave running inherit it. The keeper
//! itself stays outside and runs no project code there.
//!
//! This stops accidents, not a deliberate attacker: the network is open and
//! SSH keys stay readable.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::placement::Starts;
use crate::background_commands::SessionView;

/// The file beside `contract.json`. Without it a keeper isolates nothing.
pub const FILE: &str = "isolation.json";
/// Why the keeper could not create the view, for the Machine to report.
pub const FAILURE: &str = "isolation-failure";
/// Key of the effective isolation in the keeper's initialization.
pub const INITIALIZATION_KEY: &str = "matrixIsolation";
/// Where a view shows what its keeper serves. Read-only inside.
pub const SHARED: &str = "/tmp/.matrix";
/// The hidden keeper subcommand that runs a program inside a running view.
pub const JOIN_VIEW: &str = "__join-view";
/// How a view closes a path.
pub const HIDDEN: &str = "hidden";
pub const READ_ONLY: &str = "read_only";
/// Path bytes a description may carry.
const MAX_DESCRIBED_BYTES: usize = 2048;

/// The access one session was admitted with, fixed for its lifetime.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Isolation {
    pub schema: u16,
    /// None: the session runs with everything the Machine's user may do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<View>,
}

impl Isolation {
    #[must_use]
    pub const fn new(view: Option<View>) -> Self {
        Self { schema: 1, view }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    /// Granted names and the project's own `write` entries.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub access: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub write: BTreeSet<String>,
    /// How many directories the Machine itself makes writable.
    pub machine_writable: usize,
    /// Storage of the session's private directories, removed with it.
    pub scratch: PathBuf,
    /// What differs from a read-only host, by real path. The deepest entry
    /// above a path decides.
    pub mounts: BTreeMap<PathBuf, Mount>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Mount {
    Writable,
    ReadOnly,
    /// Exists and cannot be opened.
    Hidden,
    /// The session's own directory of this name in its scratch storage.
    Private {
        name: String,
    },
    /// Another file or directory of the host shown here.
    Replaced {
        source: PathBuf,
    },
    Device,
}

/// Read the stored isolation. `None` starts the executor as before.
///
/// # Errors
/// A damaged file never means that nothing is isolated.
pub fn read(state_dir: &Path) -> Result<Option<View>> {
    let path = state_dir.join(FILE);
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("reading the admitted isolation"),
    };
    ensure!(
        metadata.is_file() && metadata.mode() & 0o077 == 0 && metadata.len() <= 1024 * 1024,
        "invalid isolation file"
    );
    let isolation: Isolation =
        serde_json::from_slice(&std::fs::read(&path)?).context("invalid isolation")?;
    ensure!(isolation.schema == 1, "unsupported isolation schema");
    Ok(isolation.view)
}

fn private_directory(path: &Path, mode: u32) -> Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .with_context(|| format!("creating {}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    Ok(())
}

impl View {
    /// The place on the host that the view shows at `path`, when that is one
    /// of the session's private directories.
    #[must_use]
    pub fn private(&self, path: &Path) -> Option<PathBuf> {
        path.ancestors()
            .find_map(|above| Some((above, self.mounts.get(above)?)))
            .and_then(|(above, mount)| match mount {
                Mount::Private { name } => {
                    Some(self.scratch.join(name).join(path.strip_prefix(above).ok()?))
                }
                _ => None,
            })
    }

    /// Create everything the view needs on the host.
    ///
    /// # Errors
    /// Names the directory or file that could not be created.
    pub fn prepare(&self) -> Result<()> {
        private_directory(&self.scratch, 0o700)?;
        for (path, mount) in &self.mounts {
            match mount {
                Mount::Private { name } => {
                    // The host's own temporary directories look like this.
                    let shared = path.starts_with("/tmp") || path.starts_with("/var/tmp");
                    let mode = if shared { 0o1777 } else { 0o700 };
                    private_directory(&self.scratch.join(name), mode)?;
                }
                Mount::Replaced { source } if source.is_file() => {
                    // Some tools trust only a file that root or the user owns,
                    // and root does not exist inside.
                    let copy = self.copy_of(path);
                    private_directory(copy.parent().context("copy has no directory")?, 0o700)?;
                    let _ = std::fs::remove_file(&copy);
                    std::fs::copy(source, &copy)
                        .with_context(|| format!("copying {}", source.display()))?;
                }
                _ => {}
            }
        }
        // Codex requires a real private directory here before it sandboxes.
        if let Some(tmp) = self.private(Path::new("/tmp")) {
            let uid = rustix::process::geteuid().as_raw();
            let daemon = tmp.join(format!("codex-daemon-{uid}"));
            private_directory(&daemon, 0o700)?;
            // It masks every name the mount table gives the directory, also
            // the one on the host, which must then exist inside as well.
            if let Some(alias) = self.private(&daemon) {
                private_directory(&alias, 0o700)?;
            }
        }
        private_directory(&self.closed_directory(), 0o000)?;
        let closed = self.closed_file();
        if !closed.exists() {
            std::fs::write(&closed, "")?;
        }
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000))?;
        Ok(())
    }

    fn closed_directory(&self) -> PathBuf {
        self.scratch.join(".closed").join("directory")
    }

    fn closed_file(&self) -> PathBuf {
        self.scratch.join(".closed").join("file")
    }

    fn copy_of(&self, path: &Path) -> PathBuf {
        let name: String = path
            .to_string_lossy()
            .chars()
            .map(|c| if c == '/' { '-' } else { c })
            .collect();
        self.scratch.join(".replaced").join(name)
    }

    /// Whether `path` can be mounted on: it exists, or lies in a directory
    /// that the view creates itself.
    fn mountable(&self, path: &Path) -> bool {
        path.symlink_metadata().is_ok()
            || path
                .ancestors()
                .skip(1)
                .any(|above| match self.mounts.get(above) {
                    Some(Mount::Private { .. }) => true,
                    Some(Mount::Hidden) => above.is_dir(),
                    _ => false,
                })
    }

    /// Arguments of the sandbox program up to the command it runs. `shared` is
    /// the keeper's directory shown at [`SHARED`], if any.
    #[must_use]
    pub fn arguments(&self, shared: Option<&Path>, cwd: &Path) -> Vec<OsString> {
        let mut arguments: Vec<OsString> = [
            "--die-with-parent",
            "--unshare-user",
            "--unshare-pid",
            "--unshare-ipc",
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
        ]
        .map(Into::into)
        .to_vec();
        let bind = |arguments: &mut Vec<OsString>, kind: &str, source: &Path, target: &Path| {
            arguments.extend([kind.into(), source.into(), target.into()]);
        };
        let mut reopened = Vec::new();
        // Paths sort before everything beneath them.
        for (path, mount) in &self.mounts {
            let target = path.as_path();
            match mount {
                Mount::Device => bind(&mut arguments, "--dev-bind-try", target, target),
                // Nothing can be mounted inside a closed directory.
                Mount::Hidden if self.closed_above(target) => {}
                _ if !self.mountable(target) => {}
                Mount::Writable | Mount::ReadOnly if target.symlink_metadata().is_err() => {}
                Mount::Writable => bind(&mut arguments, "--bind", target, target),
                Mount::ReadOnly => bind(&mut arguments, "--ro-bind", target, target),
                Mount::Private { name } => {
                    bind(&mut arguments, "--bind", &self.scratch.join(name), target);
                }
                Mount::Replaced { source } => {
                    let copy = self.copy_of(target);
                    let shown = if copy.exists() { &copy } else { source };
                    bind(&mut arguments, "--ro-bind", shown, target);
                }
                Mount::Hidden if self.opens_beneath(target) => {
                    // Passable but not listable, for the entries beneath it.
                    arguments.extend(["--perms", "0111", "--tmpfs"].map(OsString::from));
                    arguments.push(target.into());
                    reopened.push(target);
                }
                Mount::Hidden if target.is_dir() => {
                    bind(
                        &mut arguments,
                        "--ro-bind",
                        &self.closed_directory(),
                        target,
                    );
                }
                Mount::Hidden => {
                    bind(&mut arguments, "--ro-bind", &self.closed_file(), target);
                }
            }
        }
        if let Some(shared) = shared {
            bind(&mut arguments, "--ro-bind", shared, Path::new(SHARED));
        }
        for target in reopened {
            arguments.extend(["--remount-ro".into(), target.into()]);
        }
        arguments.extend(["--chdir".into(), cwd.into(), "--".into()]);
        arguments
    }

    /// The view for commands that run beside the session.
    #[must_use]
    pub fn for_commands(self, sandbox: PathBuf) -> SessionView {
        SessionView {
            sandbox,
            arguments: Arc::new(move |cwd| self.nested_arguments(cwd)),
        }
    }

    /// The same, for a command that already runs in a background command's
    /// containment. Its own `/tmp` stays, and what it masks is not there.
    fn nested_arguments(&self, cwd: &Path) -> Vec<OsString> {
        let mut inner = self.clone();
        inner.mounts.retain(|path, _| {
            !path.starts_with("/tmp")
                && !crate::background_commands::init::RUNTIME_DIRECTORIES
                    .iter()
                    .any(|masked| path.starts_with(masked))
        });
        inner.mounts.insert(PathBuf::from("/tmp"), Mount::Writable);
        let mut arguments = inner.arguments(None, cwd);
        let scratch = self.scratch.as_os_str().as_encoded_bytes();
        for index in 0..arguments.len().saturating_sub(1) {
            // What closes a path or keeps it private may never be skipped.
            if arguments[index + 1].as_encoded_bytes().starts_with(scratch) {
                continue;
            }
            // Values are absolute paths, modes or kinds: none of these.
            if arguments[index] == "--bind" {
                arguments[index] = "--bind-try".into();
            } else if arguments[index] == "--ro-bind" {
                arguments[index] = "--ro-bind-try".into();
            }
        }
        arguments
    }

    /// Whether the entry above `path` already closes everything beneath it.
    fn closed_above(&self, path: &Path) -> bool {
        path.ancestors()
            .skip(1)
            .find_map(|above| Some((above, self.mounts.get(above)?)))
            .is_some_and(|(above, mount)| *mount == Mount::Hidden && !self.opens_beneath(above))
    }

    fn opens_beneath(&self, path: &Path) -> bool {
        self.mounts
            .range::<Path, _>((std::ops::Bound::Excluded(path), std::ops::Bound::Unbounded))
            .take_while(|(below, _)| below.starts_with(path))
            .any(|(_, mount)| *mount != Mount::Hidden)
    }

    /// Whether the view closes `path`, and how: [`HIDDEN`] or [`READ_ONLY`].
    #[must_use]
    pub fn closes(&self, path: &Path) -> Option<&'static str> {
        match path.ancestors().find_map(|above| self.mounts.get(above)) {
            Some(Mount::Hidden) => Some(HIDDEN),
            Some(Mount::Writable | Mount::Private { .. } | Mount::Device) => None,
            Some(Mount::ReadOnly | Mount::Replaced { .. }) => Some(READ_ONLY),
            None if ["/dev", "/proc"].iter().any(|own| path.starts_with(own)) => None,
            None => Some(READ_ONLY),
        }
    }

    fn describe(&self) -> Value {
        let mut room = MAX_DESCRIBED_BYTES;
        let shown: Vec<&String> = self
            .write
            .iter()
            .take_while(|path| {
                let fits = path.len() <= room;
                room = room.saturating_sub(path.len());
                fits
            })
            .collect();
        let mut value = json!({
            "schema": 1,
            "isolated": true,
            "access": self.access,
            "write": shown,
            "machine_writable": self.machine_writable,
            "security_boundary": false,
        });
        if shown.len() < self.write.len() {
            value["write_total"] = json!(self.write.len());
        }
        value
    }
}

/// What an agent is told about a path its session's view closes.
pub(super) fn closed_event(path: &str, state: &str) -> Value {
    let what = if state == HIDDEN {
        format!("{path} exists, and this session may not open it.")
    } else {
        format!("{path} is read-only in this session.")
    };
    json!({
        "code": "path_closed_by_isolation",
        "what": what,
        "why": "Sessions of this project are isolated: they change only their own worktree, their project's task worktrees and Git store, caches and temporary files.",
        "fix": "Work in this session's worktree or $TMPDIR.",
        "needs_approval": "If the task needs this path, ask the owner to add it to the project environment (`write`, a name in `access`, or `host-admin`). It then applies to new sessions.",
    })
}

/// Say in the keeper's initialization whether it has a view. A keeper whose
/// Machine does not know isolation says nothing.
pub(super) fn annotate(initialization: &mut Value, view: Option<&Active>, state_dir: &Path) {
    let Some(object) = initialization.as_object_mut() else {
        return;
    };
    // Only the keeper may make this claim, never the executor.
    object.remove(INITIALIZATION_KEY);
    let described = match view {
        Some(view) => view.view.describe(),
        None if state_dir.join(FILE).exists() => {
            json!({"schema": 1, "isolated": false, "security_boundary": false})
        }
        None => return,
    };
    object.insert(INITIALIZATION_KEY.to_owned(), described);
}

/// Remove a session's private storage, also where a tool left directories
/// that its owner may not write.
///
/// # Errors
/// When something remains.
pub fn remove_scratch(scratch: &Path) -> std::io::Result<()> {
    fn open(directory: &Path) {
        let _ = std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700));
        for entry in std::fs::read_dir(directory).into_iter().flatten().flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                open(&entry.path());
            }
        }
    }
    match std::fs::symlink_metadata(scratch) {
        Ok(metadata) if metadata.is_dir() => {
            open(scratch);
            std::fs::remove_dir_all(scratch)
        }
        Ok(_) => Err(std::io::Error::other("private storage is not a directory")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// A running view, as its keeper sees it.
pub(super) struct Active {
    view: View,
    pub(super) starts: Arc<Starts>,
    _calls: Option<super::call_relay::Relay>,
    /// The keeper's name for the session's calls inside the view.
    pub(super) call_context: Option<String>,
}

/// Everything served to a view, before the executor exists.
pub(super) struct Prepared {
    view: View,
    shared: PathBuf,
    starts: Arc<Starts>,
    calls: Option<super::call_relay::Relay>,
}

impl Prepared {
    pub(super) fn new(view: View, state_dir: &Path, call_context: Option<&str>) -> Result<Self> {
        view.prepare()
            .context("preparing the private directories")?;
        let shared = state_dir.join("view");
        private_directory(&shared, 0o700)?;
        let starts = Starts::serve(&shared).context("serving process placement")?;
        let calls = call_context
            .map(|context| super::call_relay::Relay::serve(&shared, Path::new(context)))
            .transpose()
            .context("serving the Matrix connection")?;
        Ok(Self {
            view,
            shared,
            starts,
            calls,
        })
    }

    pub(super) fn arguments(&self, cwd: &Path) -> Vec<OsString> {
        self.view.arguments(Some(&self.shared), cwd)
    }

    pub(super) fn activate(self) -> Active {
        Active {
            call_context: self
                .calls
                .as_ref()
                .map(|_| format!("{SHARED}/{}", super::call_relay::CONTEXT)),
            view: self.view,
            starts: self.starts,
            _calls: self.calls,
        }
    }
}

impl Active {
    pub(super) fn closes(&self, path: &Path) -> Option<&'static str> {
        self.view.closes(path)
    }

    /// Where the host keeps what the view shows at `path`.
    pub(super) fn on_host(&self, path: &Path) -> Option<PathBuf> {
        self.view.private(path)
    }
}

/// The first process of the view that the sandbox program `pid` created. Its
/// namespaces are the view's, and must not be this process's own.
pub(super) fn first_process(pid: u32) -> Result<u32> {
    let children = std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"))?;
    let first: u32 = children
        .split_whitespace()
        .next()
        .context("the sandbox has no process")?
        .parse()?;
    for kind in ["user", "mnt", "pid", "ipc"] {
        let of = |process: &str| std::fs::read_link(format!("/proc/{process}/ns/{kind}"));
        ensure!(
            of(&first.to_string())? != of("self")?,
            "the executor shares the host's {kind} namespace"
        );
    }
    Ok(first)
}

/// `__join-view <pid> <program> [args...]`: run the program inside the view
/// whose first process is `pid`, with the caller's directory and environment.
#[cfg(target_os = "linux")]
pub fn join_and_run(args: &[OsString]) -> Result<i32> {
    use rustix::thread::{LinkNameSpaceType, move_into_link_name_space, set_no_new_privs};
    use std::os::fd::AsFd as _;
    use std::os::unix::process::ExitStatusExt as _;
    let [pid, program, rest @ ..] = args else {
        anyhow::bail!("usage: __join-view <pid> <program> [args...]");
    };
    let cwd = std::env::current_dir()?;
    let open = |kind: &str| {
        std::fs::File::open(Path::new("/proc").join(pid).join("ns").join(kind))
            .with_context(|| format!("opening the view's {kind} namespace"))
    };
    let (user, mount, ipc, process) = (open("user")?, open("mnt")?, open("ipc")?, open("pid")?);
    // The sandbox sets its mounts up as one user and runs as another: only
    // the first owns them.
    let owner = crate::background_commands::raw::owning_user_namespace(mount.as_fd())?;
    let inode = |file: &std::fs::File| file.metadata().map(|metadata| metadata.ino());
    let owner = std::fs::File::from(owner);
    move_into_link_name_space(owner.as_fd(), Some(LinkNameSpaceType::User))?;
    move_into_link_name_space(mount.as_fd(), Some(LinkNameSpaceType::Mount))?;
    move_into_link_name_space(
        ipc.as_fd(),
        Some(LinkNameSpaceType::InterProcessCommunication),
    )?;
    move_into_link_name_space(process.as_fd(), Some(LinkNameSpaceType::ProcessID))?;
    if inode(&owner)? != inode(&user)? {
        move_into_link_name_space(user.as_fd(), Some(LinkNameSpaceType::User))?;
    }
    set_no_new_privs(true)?;
    std::env::set_current_dir(&cwd)?;
    let status = std::process::Command::new(program).args(rest).status()?;
    Ok(status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)))
}

#[cfg(not(target_os = "linux"))]
pub fn join_and_run(_: &[OsString]) -> Result<i32> {
    anyhow::bail!("views need Linux namespaces")
}

#[cfg(test)]
#[path = "view/tests.rs"]
mod tests;

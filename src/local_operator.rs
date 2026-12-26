//! Explicit, host-owned delegation for the Controller's private Unix endpoint.
//! Possessing a repository checkout or sending an HTTP header grants no authority.
#![allow(clippy::large_unopt_stack_frames)]

use crate::machine_protocol::{ComponentId, ComponentKind};
use anyhow::{Context as _, Result, bail, ensure};
use clap::{Args, Subcommand};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs::{File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub mod review;

/// Keep service credential bytes in a buffer wiped even on a short read.
pub fn fixed_credential<const N: usize>(path: &Path) -> Result<zeroize::Zeroizing<[u8; N]>> {
    let mut file = File::open(path)?;
    ensure!(
        file.metadata()?.len() == N as u64,
        "invalid service credential"
    );
    let mut bytes = zeroize::Zeroizing::new([0; N]);
    file.read_exact(&mut *bytes)?;
    Ok(bytes)
}

pub const SOCKET_NAME: &str = "control.sock";
const GRANT_NAME: &str = "grant.json";

/// Linux audit login identity, when the login session has one.
pub fn login_uid() -> Option<u32> {
    std::fs::read_to_string("/proc/self/loginuid")
        .ok()?
        .trim()
        .parse()
        .ok()
        .filter(|v| *v != u32::MAX)
}

pub fn uid() -> u32 {
    rustix::process::geteuid().as_raw()
}

/// Require a regular file or directory outside the current user's control.
/// Call on each ancestor first to prevent replacement through a writable parent.
#[cfg(target_os = "linux")]
pub fn require_read_only(path: &Path) -> Result<()> {
    use rustix::fs::{Access, AtFlags, CWD, accessat};
    use rustix::io::Errno;
    let meta = std::fs::symlink_metadata(path)?;
    ensure!(
        meta.is_dir() || meta.is_file(),
        "unexpected operator path type"
    );
    ensure!(meta.uid() != uid(), "Controller owns operator path");
    match accessat(CWD, path, Access::WRITE_OK, AtFlags::EACCESS) {
        Err(Errno::ACCESS | Errno::ROFS) => Ok(()),
        Ok(()) => anyhow::bail!("Controller can write operator path"),
        Err(error) => Err(error.into()),
    }
}

/// Check every component before following the next. A symlink, an untrusted
/// owner or group/other write permission would allow replacement. The POSIX
/// group mask also bounds effective permissions for named ACL entries.
#[cfg(target_os = "linux")]
pub fn require_root_path(path: &Path) -> Result<()> {
    ensure!(trusted_path(path, Path::new("/"), 0)?, "missing host path");
    Ok(())
}

#[cfg(target_os = "linux")]
fn trusted_path(path: &Path, root: &Path, owner: u32) -> Result<bool> {
    let mut prefix = root.to_owned();
    let parts = path.strip_prefix(root)?.components();
    for part in std::iter::once(std::path::Component::CurDir).chain(parts) {
        ensure!(
            !matches!(part, std::path::Component::ParentDir),
            "relative operator path"
        );
        prefix.push(part);
        let meta = match std::fs::symlink_metadata(&prefix) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            other => other?,
        };
        ensure!(meta.is_dir() || meta.is_file(), "unexpected host path type");
        ensure!(
            meta.uid() == owner && meta.mode() & 0o022 == 0,
            "untrusted host permissions"
        );
        if uid() != owner {
            require_read_only(&prefix)?;
        }
    }
    Ok(true)
}

#[cfg(target_os = "linux")]
pub fn encode_host_toml(value: &impl Serialize) -> Result<String> {
    Ok(toml::to_string(value)?)
}

#[cfg(target_os = "linux")]
pub fn read_host_toml<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    host_toml_at(path, Path::new("/"), 0)
}

#[cfg(target_os = "linux")]
fn host_toml_at<T: serde::de::DeserializeOwned>(
    path: &Path,
    root: &Path,
    owner: u32,
) -> Result<Option<T>> {
    // A host may not expose this optional policy directory at all. Only
    // judge ownership after lookup, and never follow a dangling final link.
    match std::fs::symlink_metadata(path) {
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound
                    | std::io::ErrorKind::PermissionDenied
                    | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        other => {
            other?;
        }
    }
    ensure!(trusted_path(path, root, owner)?, "host policy disappeared");
    ensure!(path.is_file(), "expected host file");
    Ok(Some(toml::from_str(&std::fs::read_to_string(path)?)?))
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn view_release_host_file_and_parents_must_be_root_controlled() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("host.toml");
    // Model a root-owned tree with this test UID, without elevating privileges.
    let read = || host_toml_at::<toml::Table>(&path, dir.path(), uid());
    assert!(read()?.is_none());
    let chmod =
        |path: &Path, mode| std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    // A host without a policy may already have a shared or closed directory.
    chmod(dir.path(), 0o777)?;
    assert!(read()?.is_none());
    assert!(read_host_toml::<toml::Table>(&path)?.is_none());
    chmod(dir.path(), 0o000)?;
    assert!(read()?.is_none());
    chmod(dir.path(), 0o700)?;
    std::fs::write(
        &path,
        "mode = 'serve'\npublic_key = '/pin'\nrelease_dir = '/release'\nworkerd = '/worker'\nfloor = 4",
    )?;
    chmod(&path, 0o644)?;
    let policy = read()?.unwrap();
    assert_eq!(policy["mode"].as_str(), Some("serve"));
    assert_eq!(policy["floor"].as_integer(), Some(4));
    assert!(read_host_toml::<toml::Table>(&path).is_err());
    assert!(require_read_only(&path).is_err());
    for mode in [0o664, 0o646] {
        chmod(&path, mode)?;
        assert!(read().is_err());
    }
    chmod(&path, 0o644)?;
    chmod(dir.path(), 0o777)?;
    assert!(read().is_err());
    chmod(dir.path(), 0o700)?;
    let link = dir.path().join("redirect");
    std::os::unix::fs::symlink(&path, &link)?;
    assert!(trusted_path(&link, dir.path(), uid()).is_err());
    Ok(())
}

pub fn directory(data_dir: &Path) -> Result<PathBuf> {
    let directory = data_dir.canonicalize()?.join("local-operator");
    match std::fs::DirBuilder::new().mode(0o700).create(&directory) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error).context("creating local Operator directory"),
    }
    private_directory(&directory)?;
    Ok(directory)
}

fn private_directory(path: &Path) -> Result<()> {
    let metadata = std::fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_dir()
            && !metadata.is_symlink()
            && metadata.uid() == uid()
            && metadata.mode() & 0o777 == 0o700,
        "local Operator directory must be owned by the Service account with mode 0700"
    );
    Ok(())
}

pub fn private_file(path: &Path, create: bool) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(create)
        .create(create)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file()
            && metadata.uid() == uid()
            && metadata.nlink() == 1
            && metadata.mode() & 0o777 == 0o600,
        "local Operator file must be private and owned by the Service account"
    );
    Ok(file)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    schema: u16,
    generation: String,
}

#[derive(PartialEq, Eq)]
struct Identity {
    device: u64,
    inode: u64,
    generation: String,
}

fn policy(directory: &Path) -> Result<Identity> {
    private_directory(directory)?;
    let file = private_file(&directory.join(GRANT_NAME), false)?;
    let metadata = file.metadata()?;
    ensure!(metadata.len() <= 4096, "local Operator policy is too large");
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 4096, "local Operator policy is too large");
    let policy: Policy = serde_json::from_slice(&bytes)?;
    ensure!(
        policy.schema == 1
            && policy.generation.len() == 64
            && policy.generation.bytes().all(|b| b.is_ascii_hexdigit()),
        "unsupported local Operator policy"
    );
    Ok(Identity {
        device: metadata.dev(),
        inode: metadata.ino(),
        generation: policy.generation,
    })
}

// Never serialized or reconstructed from an Actor, request body or journal.
pub struct Grant {
    directory: PathBuf,
    identity: Identity,
    peer_uid: u32,
    live: Arc<AtomicBool>,
}

impl Grant {
    pub fn capture(directory: &Path, peer_uid: u32, live: Arc<AtomicBool>) -> Result<Self> {
        ensure!(
            peer_uid == uid() || peer_uid == 0,
            "local Operator peer is not the Service account"
        );
        ensure!(
            live.load(Ordering::Acquire),
            "local Operator listener is stopping"
        );
        Ok(Self {
            directory: directory.to_owned(),
            identity: policy(directory)?,
            peer_uid,
            live,
        })
    }

    pub fn current(&self) -> bool {
        self.live.load(Ordering::Acquire)
            && policy(&self.directory).is_ok_and(|identity| identity == self.identity)
    }

    pub fn actor(&self) -> crate::plugin_operation::Actor {
        // Reserved host namespace inside the existing bounded Admin actor codec.
        // This does not create or impersonate a browser admin account.
        crate::plugin_operation::Actor::Admin {
            account: format!("unix-uid:{}", self.peer_uid),
        }
    }
}

fn enable(directory: &Path) -> Result<()> {
    private_directory(directory)?;
    let policy = Policy {
        schema: 1,
        generation: crate::credentials::new_session_token()?,
    };
    let temporary = directory.join(format!("grant-{}.tmp", policy.generation));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(&serde_json::to_vec(&policy)?)?;
        file.sync_all()?;
        std::fs::rename(&temporary, directory.join(GRANT_NAME))?;
        File::open(directory)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

#[derive(Args)]
pub struct OperatorArgs {
    /// Controller data directory, on the Controller host under its Service account.
    #[arg(
        long,
        env = crate::config::compat::env_name("MATRIX_DATA_DIR", "COWBOY_DATA_DIR"),
        default_value_os_t = crate::config::compat::service_data_dir(),
        global = true
    )]
    data_dir: PathBuf,
    #[command(subcommand)]
    command: OperatorCommand,
}

#[derive(Subcommand)]
enum OperatorCommand {
    /// Explicitly enable local host delegation; replacing a grant revokes old operations.
    Enable,
    /// Revoke the local grant, including not-yet-dispatched effects.
    Disable,
    /// Inspect the local endpoint and its authenticated host identity.
    Status,
    /// Stop every automatic convergence path Service-wide until it is resumed.
    /// Already dispatched work finishes under its existing transaction.
    Freeze {
        /// Recorded with the stop so the next person knows why it is there.
        #[arg(long)]
        reason: Option<String>,
    },
    /// Resume automatic convergence.
    Unfreeze,
    /// List every session with its status, Provider version and waiting update.
    Sessions {
        /// Only sessions with a newer installed Provider release.
        #[arg(long)]
        outdated: bool,
        #[arg(long)]
        json: bool,
    },
    /// Move sessions to their Machine's newest installed Provider release.
    /// Idle sessions reload now, exited ones are re-pinned, busy ones are
    /// refused unless --when-idle (after the turn) or --force (cancel it).
    SessionUpdate {
        sessions: Vec<String>,
        /// Every session with an update waiting.
        #[arg(long, conflicts_with = "sessions")]
        all: bool,
        /// With --all, leave these sessions alone. Repeatable.
        #[arg(long, requires = "all")]
        except: Vec<String>,
        /// Cancel a running turn instead of refusing a busy session.
        #[arg(long)]
        force: bool,
        /// Update a busy session once its current turn finishes.
        #[arg(long)]
        when_idle: bool,
    },
    /// List trusted published Plugin releases.
    Catalog,
    /// List enrolled Machines and their inventories.
    Machines,
    /// Inspect remote execution bindings without changing live sessions.
    ExecutionSessions,
    /// Plan one explicit execution-lifetime recovery, or apply a saved request.
    /// Retains the conversation and worktree; never replays unknown commands.
    RecoverExecution {
        #[arg(long)]
        session: String,
        #[arg(long)]
        request: Option<PathBuf>,
    },
    /// Read one connected Machine's content-free durable-state counts: terminal
    /// deletions, Session lineages and pending cleanup, with each writer flag.
    DurableState {
        #[arg(long)]
        machine: String,
    },
    /// Show which parts of the Controller are in the Home ledger, or move one
    /// there or back with --domain and --to. The library and the sign-ins are only
    /// asked to move: the next start of the Controller does it, and `asked` shows
    /// the result. The sign-ins go to `auth.sqlite3` and do not move back.
    HomeDomains {
        #[arg(long, requires = "to")]
        domain: Option<String>,
        /// `home`, or `main` for the way back.
        #[arg(long, requires = "domain")]
        to: Option<String>,
        /// Only after a restore, for a catalog that shows a `difference`: go on
        /// with the rows of `--to` and lose what it lists. The value is its `accept`.
        /// `holds` and `machines` are shown only then, also without an open Home. Until
        /// a person has chosen, no account and no Machine may be used.
        #[arg(long, requires = "domain")]
        accept: Option<String>,
    },
    /// Count the old copies that the main Store still has of drafts deleted for
    /// ever since the library moved. Prints counts only and changes nothing.
    DeletedDrafts,
    /// Erase those old copies. This cannot be undone.
    EraseDeletedDrafts {
        /// The `drafts` that `deleted-drafts` has shown. Any other number erases nothing.
        #[arg(long)]
        drafts: usize,
    },
    /// Show how the move of transcripts goes, begin one with --to, or --stop it.
    TranscriptMoves {
        /// `home`, or `main` for the way back.
        #[arg(long)]
        to: Option<String>,
        /// Move these sessions, one after the other.
        #[arg(long = "session", requires = "to", conflicts_with = "count")]
        sessions: Vec<String>,
        /// Move so many of those that can move, the smallest first.
        #[arg(long, requires = "to")]
        count: Option<usize>,
        /// End the run after the session that it is moving.
        #[arg(long, conflicts_with = "to")]
        stop: bool,
    },
    /// Show how the move of sessions to their actors goes, begin one with --to, or --stop it.
    SessionMoves {
        /// `home`, or `main` for the way back.
        #[arg(long)]
        to: Option<String>,
        /// Move these sessions, one after the other.
        #[arg(long = "session", requires = "to", conflicts_with = "count")]
        sessions: Vec<String>,
        /// Move so many of those that can move, the newest first.
        #[arg(long, requires = "to")]
        count: Option<usize>,
        /// End the run after the session that it is moving.
        #[arg(long, conflicts_with = "to")]
        stop: bool,
        /// Say where new sessions of this Provider begin: `codex on` at their
        /// actors, `codex off` in the Hub. It changes no session that exists.
        #[arg(long, num_args = 2, value_names = ["PROVIDER", "on|off"],
              conflicts_with_all = ["to", "stop"])]
        begin: Vec<String>,
    },
    /// Delete a session whose history stays broken after a restart. A session
    /// that can go on, or be deleted as any other, is refused.
    DeleteBrokenSession {
        #[arg(long)]
        session: String,
        /// Confirm that output which was never stored is lost.
        #[arg(long, required = true)]
        lose_unstored_output: bool,
    },
    /// Show what the main Store and the ledger have of a session that a start
    /// left out because they contradict each other. With --keep, settle it:
    /// nothing is deleted or sent, and it comes back at the next start.
    HeldSession {
        #[arg(long)]
        session: String,
        /// `hub` for the rows of the main Store, whose queue then waits for you,
        /// or `actor` for the ledger.
        #[arg(long, value_parser = ["hub", "actor"])]
        keep: Option<String>,
    },
    /// Show why no session sends anything: the ledger with their actors is gone.
    /// With --keep hub, from the next start on the main Store is right about
    /// every session. What an actor has sent since can then be sent again.
    SessionHold {
        #[arg(long, value_parser = ["hub"])]
        keep: Option<String>,
    },
    /// Read Machine runtime policies and the preferred AI Machine.
    ProjectPolicies,
    /// Adopt current bootstrap projects into Cowboy without changing their roots.
    ProjectAdopt {
        #[arg(long)]
        machine: String,
        #[arg(long)]
        revision: String,
    },
    /// List the Machine-owned project registry and its CAS revision.
    Projects {
        #[arg(long)]
        machine: String,
    },
    /// Discover candidate roots without registering them.
    ProjectDiscover {
        #[arg(long)]
        machine: String,
        #[arg(long)]
        root: String,
    },
    /// Register a directory or rename an existing project. Paths are validated on the target.
    ProjectRegister {
        #[arg(long)]
        machine: String,
        #[arg(long)]
        revision: String,
        #[arg(long)]
        id: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        path: String,
    },
    /// Remove a new-session entry; never delete files or change existing sessions.
    ProjectRemove {
        #[arg(long)]
        machine: String,
        #[arg(long)]
        revision: String,
        #[arg(long)]
        id: String,
    },
    /// Apply a reviewed JSON policy update with an expected_revision.
    SetProjectPolicy {
        #[arg(long)]
        machine: String,
        #[arg(long)]
        file: PathBuf,
    },
    /// Refresh the signed Catalog through the running Controller.
    RefreshCatalog,
    /// Read the registered Machine's installed Plugin inventory.
    Inspect {
        #[arg(long)]
        machine: String,
    },
    /// Reload a Machine's declarative workspaces and refresh its inventory.
    RefreshMachine {
        #[arg(long)]
        machine: String,
    },
    /// Maintain one exact host component on a Machine.
    Component {
        #[command(subcommand)]
        command: ComponentCommand,
    },
    /// Install an exact signed release through the durable Service/Machine transaction.
    #[command(alias = "upgrade")]
    Install {
        #[arg(long)]
        machine: String,
        #[arg(long)]
        plugin: String,
        #[arg(long)]
        version: String,
        #[arg(long)]
        digest: String,
        /// Reuse this identity to observe a lost response. It never replays an install.
        #[arg(long)]
        operation_id: String,
    },
    /// Converge installed Plugins to the Catalog's newest ready releases.
    /// Dry run by default. The `--machine` order is the rollout order and its
    /// first entry is the canary: a Machine that does not converge stops the
    /// rest. Digests are resolved from the Catalog, never authored.
    Converge {
        /// Rollout order. Repeatable. Omitted: every connected Machine.
        #[arg(long)]
        machine: Vec<String>,
        /// Bound the run to these Plugins. Repeatable.
        #[arg(long)]
        plugin: Vec<String>,
        /// Submit the upgrades. Without it nothing is installed.
        #[arg(long)]
        apply: bool,
    },
    /// Read durable installation receipts without repeating any operation.
    Operations {
        #[arg(long)]
        machine: String,
        #[arg(long)]
        plugin: String,
    },
    /// Read durable uninstall history, including failed removals absent from inventory.
    UninstallOperations {
        #[arg(long)]
        machine: String,
        #[arg(long)]
        plugin: String,
    },
    /// Complete a zero-session uninstall from its exact verified Machine receipt.
    /// Never repeats the Machine effect or clears an uncertain receipt.
    ReconcileUninstall {
        #[arg(long)]
        machine: String,
        #[arg(long)]
        plugin: String,
        #[arg(long)]
        operation_id: String,
    },
    /// Reconcile an exact terminal receipt or activation-free staging failure.
    /// This never repeats the installation or infers its outcome from inventory.
    ReconcileInstall {
        #[arg(long)]
        machine: String,
        #[arg(long)]
        plugin: String,
        #[arg(long)]
        operation_id: String,
    },
    /// Read account usage, optionally refreshing one account through its installed Plugin.
    Usage {
        #[arg(long)]
        refresh: Option<String>,
    },
    /// Inspect usage placement, or pin one account to a Machine (automatic clears the pin).
    UsageExecutor {
        #[arg(long, requires = "machine")]
        provider: Option<String>,
        #[arg(long, requires = "provider")]
        machine: Option<String>,
    },
}

#[derive(Subcommand)]
enum ComponentCommand {
    /// Reconcile one component to the Service's signed desired manifest.
    Reconcile(ComponentArgs),
    /// Update one npm-managed component through its existing Machine command.
    UpdateNpm(ComponentArgs),
}

#[derive(Args)]
struct ComponentArgs {
    #[arg(long)]
    machine: String,
    #[arg(long, value_parser = parse_component_kind)]
    kind: ComponentKind,
    /// Provider ID or compatibility slot; omitted for singleton components.
    #[arg(long, default_value = "")]
    slot: String,
}

fn parse_component_kind(value: &str) -> Result<ComponentKind, String> {
    serde_json::from_value(Value::String(value.to_owned())).map_err(|error| error.to_string())
}

impl ComponentCommand {
    fn request(self) -> (Vec<String>, Value) {
        let (action, args) = match self {
            Self::Reconcile(args) => ("reconcile-one", args),
            Self::UpdateNpm(args) => ("update-npm", args),
        };
        let component = ComponentId {
            kind: args.kind,
            slot: args.slot,
        };
        (
            vec![
                "machines".into(),
                args.machine,
                "components".into(),
                action.into(),
            ],
            json!(component),
        )
    }
}

pub async fn run(args: OperatorArgs) -> Result<()> {
    let directory = directory(&args.data_dir)?;
    match args.command {
        OperatorCommand::Enable => {
            enable(&directory)?;
            println!(
                "{}",
                json!({"schema":1,"local_operator":"enabled","uid":uid(),"socket":directory.join(SOCKET_NAME)})
            );
            return Ok(());
        }
        OperatorCommand::Disable => {
            match std::fs::remove_file(directory.join(GRANT_NAME)) {
                Ok(()) => File::open(&directory)?.sync_all()?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
            println!("{}", json!({"schema":1,"local_operator":"disabled"}));
            return Ok(());
        }
        OperatorCommand::Freeze { reason } => {
            let freeze = crate::machine_convergence::ConvergenceFreeze::new(&args.data_dir);
            let record = freeze
                .freeze(
                    &format!("unix-uid:{}", uid()),
                    reason.as_deref(),
                    crate::usage::now_ms(),
                )
                .context("recording the convergence freeze")?;
            println!(
                "{}",
                serde_json::to_string_pretty(
                    &json!({"schema":1,"convergence":"frozen","record":record})
                )?
            );
            return Ok(());
        }
        OperatorCommand::Unfreeze => {
            crate::machine_convergence::ConvergenceFreeze::new(&args.data_dir)
                .thaw()
                .context("removing the convergence freeze")?;
            println!("{}", json!({"schema":1,"convergence":"running"}));
            return Ok(());
        }
        _ => {}
    }
    let client = reqwest::Client::builder()
        .unix_socket(directory.join(SOCKET_NAME))
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(330))
        .build()?;
    match args.command {
        OperatorCommand::Sessions { outdated, json } => {
            return sessions::run_list(&client, outdated, json).await;
        }
        OperatorCommand::SessionUpdate {
            sessions,
            all,
            except,
            force,
            when_idle,
        } => {
            return sessions::run_update(&client, sessions, all, &except, force, when_idle).await;
        }
        _ => {}
    }
    if let OperatorCommand::Converge {
        machine,
        plugin,
        apply,
    } = &args.command
    {
        let freeze = crate::machine_convergence::ConvergenceFreeze::new(&args.data_dir);
        if *apply {
            // A stop must reach every path that could install, including this
            // one. A dry run stays available: reading is how you decide to
            // resume.
            if let Some(record) = freeze.current() {
                bail!(
                    "convergence is frozen by {} ({}); run `matrix operator unfreeze` before applying",
                    if record.actor.is_empty() {
                        "an unknown actor"
                    } else {
                        &record.actor
                    },
                    record.reason.as_deref().unwrap_or("no reason recorded")
                );
            }
            eprintln!(
                "Convergence submits durable installations. A lost response requires receipt inspection before the same run is repeated."
            );
        }
        return converge::run(&client, &args.data_dir, machine, plugin, *apply).await;
    }
    let (method, segments, body, operation) = match args.command {
        OperatorCommand::Status => (reqwest::Method::GET, vec!["status".into()], None, None),
        OperatorCommand::ExecutionSessions => (
            reqwest::Method::GET,
            vec!["execution-sessions".into()],
            None,
            None,
        ),
        OperatorCommand::RecoverExecution { session, request } => {
            let body = request
                .map(|path| -> Result<Value> {
                    let mut bytes = Vec::new();
                    std::fs::File::open(path)?
                        .take(32 * 1024 + 1)
                        .read_to_end(&mut bytes)?;
                    ensure!(bytes.len() <= 32 * 1024, "recovery request exceeds limit");
                    Ok(serde_json::from_slice(&bytes)?)
                })
                .transpose()?;
            let operation = body
                .as_ref()
                .and_then(|b| b.get("intent")?.get("operation_id")?.as_str())
                .map(str::to_owned);
            (
                if body.is_some() {
                    reqwest::Method::POST
                } else {
                    reqwest::Method::GET
                },
                vec!["execution-sessions".into(), session, "recover".into()],
                body,
                operation,
            )
        }
        OperatorCommand::Catalog => (reqwest::Method::GET, vec!["plugins".into()], None, None),
        OperatorCommand::Machines => (reqwest::Method::GET, vec!["machines".into()], None, None),
        OperatorCommand::DurableState { machine } => (
            reqwest::Method::GET,
            vec!["machines".into(), machine, "durable-state".into()],
            None,
            None,
        ),
        OperatorCommand::HomeDomains { domain, to, accept } => home_domains(domain, to, accept),
        OperatorCommand::DeletedDrafts => deleted_drafts(None),
        OperatorCommand::EraseDeletedDrafts { drafts } => deleted_drafts(Some(drafts)),
        OperatorCommand::TranscriptMoves {
            to,
            sessions,
            count,
            stop,
        } => moves("transcript-moves", to, sessions, count, stop),
        OperatorCommand::SessionMoves {
            to,
            sessions,
            count,
            stop,
            begin,
        } => begins(&begin)?.unwrap_or_else(|| moves("session-moves", to, sessions, count, stop)),
        OperatorCommand::DeleteBrokenSession {
            session,
            lose_unstored_output,
        } => (
            reqwest::Method::POST,
            vec!["sessions".into(), session, "delete-broken".into()],
            Some(json!({"lose_unstored_output": lose_unstored_output})),
            None,
        ),
        OperatorCommand::HeldSession { session, keep } => held_session(session, keep),
        OperatorCommand::SessionHold { keep } => shown_or_kept(vec!["session-hold".into()], keep),
        OperatorCommand::ProjectPolicies => (
            reqwest::Method::GET,
            vec!["project-policies".into()],
            None,
            None,
        ),
        OperatorCommand::ProjectAdopt { machine, revision } => (
            reqwest::Method::POST,
            vec!["machines".into(), machine, "projects".into()],
            Some(json!({"action":"adopt", "expected_revision":revision})),
            None,
        ),
        OperatorCommand::Projects { machine } => (
            reqwest::Method::GET,
            vec!["machines".into(), machine, "projects".into()],
            None,
            None,
        ),
        OperatorCommand::ProjectDiscover { machine, root } => (
            reqwest::Method::POST,
            vec!["machines".into(), machine, "projects".into()],
            Some(json!({"action":"discover","root":root})),
            None,
        ),
        OperatorCommand::ProjectRegister {
            machine,
            revision,
            id,
            name,
            path,
        } => (
            reqwest::Method::POST,
            vec!["machines".into(), machine, "projects".into()],
            Some(
                json!({"action":"upsert","expected_revision":revision,"project":{"id":id,"display_name":name,"canonical_path":path}}),
            ),
            None,
        ),
        OperatorCommand::ProjectRemove {
            machine,
            revision,
            id,
        } => (
            reqwest::Method::POST,
            vec!["machines".into(), machine, "projects".into()],
            Some(json!({"action":"remove","expected_revision":revision,"id":id})),
            None,
        ),
        OperatorCommand::SetProjectPolicy { machine, file } => {
            let value: serde_json::Value = serde_json::from_slice(&std::fs::read(file)?)?;
            (
                reqwest::Method::PUT,
                vec!["machines".into(), machine, "project-policy".into()],
                Some(value),
                None,
            )
        }
        OperatorCommand::RefreshCatalog => (
            reqwest::Method::POST,
            vec!["plugins".into(), "refresh".into()],
            None,
            None,
        ),
        OperatorCommand::Inspect { machine } => (
            reqwest::Method::GET,
            vec!["machines".into(), machine, "plugins".into()],
            None,
            None,
        ),
        OperatorCommand::RefreshMachine { machine } => (
            reqwest::Method::POST,
            vec!["machines".into(), machine, "refresh".into()],
            None,
            None,
        ),
        OperatorCommand::Component { command } => {
            let (segments, body) = command.request();
            (reqwest::Method::POST, segments, Some(body), None)
        }
        OperatorCommand::Install {
            machine,
            plugin,
            version,
            digest,
            operation_id,
        } => {
            ensure!(
                crate::plugin_operation::installation::valid_operation_id(&operation_id),
                "invalid operation ID"
            );
            eprintln!(
                "Operation {operation_id}: a failed or lost response requires receipt inspection before another identity is used."
            );
            (
                reqwest::Method::POST,
                vec![
                    "machines".into(),
                    machine,
                    "plugins".into(),
                    plugin,
                    "install".into(),
                ],
                Some(json!({"version":version,"digest":digest,"operation_id":operation_id})),
                Some(operation_id),
            )
        }
        OperatorCommand::Operations { machine, plugin } => (
            reqwest::Method::GET,
            vec![
                "machines".into(),
                machine,
                "plugins".into(),
                plugin,
                "operations".into(),
            ],
            None,
            None,
        ),
        OperatorCommand::UninstallOperations { machine, plugin } => (
            reqwest::Method::GET,
            vec![
                "machines".into(),
                machine,
                "plugins".into(),
                plugin,
                "uninstall-operations".into(),
            ],
            None,
            None,
        ),
        OperatorCommand::ReconcileUninstall {
            machine,
            plugin,
            operation_id,
        } => {
            ensure!(
                crate::plugin_operation::installation::valid_operation_id(&operation_id),
                "invalid operation ID"
            );
            (
                reqwest::Method::POST,
                vec![
                    "machines".into(),
                    machine,
                    "plugins".into(),
                    plugin,
                    "uninstall-operations".into(),
                    operation_id.clone(),
                    "reconcile".into(),
                ],
                None,
                Some(operation_id),
            )
        }
        OperatorCommand::ReconcileInstall {
            machine,
            plugin,
            operation_id,
        } => {
            ensure!(
                crate::plugin_operation::installation::valid_operation_id(&operation_id),
                "invalid operation ID"
            );
            (
                reqwest::Method::POST,
                vec![
                    "machines".into(),
                    machine,
                    "plugins".into(),
                    plugin,
                    "operations".into(),
                    operation_id.clone(),
                    "reconcile".into(),
                ],
                None,
                Some(operation_id),
            )
        }
        OperatorCommand::UsageExecutor { provider, machine } => match provider {
            Some(provider) => (
                reqwest::Method::PUT,
                vec!["usage".into(), provider, "executor".into()],
                Some(json!({"machine_id": machine.filter(|machine| machine != "automatic")})),
                None,
            ),
            None => (
                reqwest::Method::GET,
                vec!["usage".into(), "executors".into()],
                None,
                None,
            ),
        },
        OperatorCommand::Usage { refresh } => match refresh {
            Some(provider) => (
                reqwest::Method::POST,
                vec!["usage".into(), provider],
                None,
                None,
            ),
            None => (reqwest::Method::GET, vec!["usage".into()], None, None),
        },
        OperatorCommand::Enable
        | OperatorCommand::Disable
        | OperatorCommand::Freeze { .. }
        | OperatorCommand::Unfreeze
        | OperatorCommand::Converge { .. }
        | OperatorCommand::Sessions { .. }
        | OperatorCommand::SessionUpdate { .. } => unreachable!(),
    };
    let segments = segments.iter().map(String::as_str).collect::<Vec<_>>();
    let (status, data) = converge::read_json(&client, method, &segments, body).await?;
    let status = reqwest::StatusCode::from_u16(status)?;
    println!(
        "{}",
        serde_json::to_string_pretty(
            &json!({"schema":1,"http_status":status.as_u16(),"operation_id":operation,"data":data})
        )?
    );
    if !status.is_success() {
        bail!("local Operator returned HTTP {status}; inspect receipts before retrying a write");
    }
    Ok(())
}

type Request = (reqwest::Method, Vec<String>, Option<Value>, Option<String>);

/// Without a domain nothing moves.
fn home_domains(domain: Option<String>, to: Option<String>, accept: Option<String>) -> Request {
    let mut path = vec!["home-domains".into()];
    let Some(domain) = domain else {
        return (reqwest::Method::GET, path, None, None);
    };
    path.extend([domain, "move".into()]);
    let mut body = json!({"to": to});
    if let Some(accept) = accept {
        body["accept"] = accept.into();
    }
    (reqwest::Method::POST, path, Some(body), None)
}

fn held_session(session: String, keep: Option<String>) -> Request {
    shown_or_kept(vec!["sessions".into(), session, "held".into()], keep)
}

/// Without a side nothing is settled.
fn shown_or_kept(path: Vec<String>, keep: Option<String>) -> Request {
    match keep {
        Some(keep) => (
            reqwest::Method::POST,
            path,
            Some(json!({"keep": keep})),
            None,
        ),
        None => (reqwest::Method::GET, path, None, None),
    }
}

/// Without a number the old copies are only counted.
fn deleted_drafts(erase: Option<usize>) -> Request {
    let mut path = vec!["deleted-drafts".into()];
    let Some(drafts) = erase else {
        return (reqwest::Method::GET, path, None, None);
    };
    path.push("erase".into());
    let body = json!({"drafts": drafts});
    (reqwest::Method::POST, path, Some(body), None)
}

/// Without a place nothing begins to move.
fn moves(
    what: &str,
    to: Option<String>,
    sessions: Vec<String>,
    count: Option<usize>,
    stop: bool,
) -> Request {
    let path = |last: &str| vec![what.into(), last.into()];
    match to {
        Some(to) => {
            let mut body = json!({"to": to, "sessions": sessions});
            if let Some(count) = count {
                body["count"] = count.into();
            }
            (reqwest::Method::POST, path("start"), Some(body), None)
        }
        None if stop => (reqwest::Method::POST, path("stop"), None, None),
        None => {
            let path = vec![what.into()];
            (reqwest::Method::GET, path, None, None)
        }
    }
}

/// `--begin codex on`, if it was given.
fn begins(given: &[String]) -> Result<Option<Request>> {
    let [provider, state] = given else {
        return Ok(None);
    };
    let on = match state.as_str() {
        "on" => true,
        "off" => false,
        _ => bail!("say on or off"),
    };
    let path = vec!["session-moves".into(), "begin".into()];
    let body = json!({"provider": provider, "on": on});
    Ok(Some((reqwest::Method::POST, path, Some(body), None)))
}

mod converge;
mod sessions;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod component_cli_tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        args: OperatorArgs,
    }

    #[test]
    fn component_cli_constructs_exact_private_requests() {
        for (verb, endpoint) in [("reconcile", "reconcile-one"), ("update-npm", "update-npm")] {
            let cli = Cli::try_parse_from([
                "operator",
                "component",
                verb,
                "--machine",
                "mac",
                "--kind",
                "zed_adapter",
                "--slot",
                "0.233.1",
            ])
            .unwrap();
            let OperatorCommand::Component { command } = cli.args.command else {
                panic!("component command");
            };
            let (path, body) = command.request();
            assert_eq!(path, ["machines", "mac", "components", endpoint]);
            assert_eq!(body, json!({"kind":"zed_adapter","slot":"0.233.1"}));

            let cli = Cli::try_parse_from([
                "operator",
                "component",
                verb,
                "--machine",
                "mac",
                "--kind",
                "managed_node",
            ])
            .unwrap();
            let OperatorCommand::Component { command } = cli.args.command else {
                panic!("component command");
            };
            assert_eq!(command.request().1, json!({"kind":"managed_node"}));

            assert!(
                Cli::try_parse_from(["operator", "component", verb, "--machine", "mac"]).is_err()
            );
            assert!(
                Cli::try_parse_from(["operator", "component", verb, "--kind", "managed_node"])
                    .is_err()
            );
            assert!(
                Cli::try_parse_from([
                    "operator",
                    "component",
                    verb,
                    "--machine",
                    "mac",
                    "--kind",
                    "shell"
                ])
                .is_err()
            );
        }
    }
}

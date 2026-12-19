//! Contained read-program execution powered exclusively by the Matrix sandbox
//! (`workerd` + `esbuild` + `bwrap` + `cowboy-sandbox-supervisor` with seccomp-BPF,
//! delegated cgroup v2, and denied-egress self-checks). Fails closed whenever
//! Blitz tools are missing, incomplete, unresolvable, or fail startup checks;
//! there is no Bun or unsandboxed fallback.

use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::Duration;

use matrix_codeact_runtime::{
    BoxFuture, CallBudget,
    blitz::{BlitzConfig, BlitzPool, default_run_root},
};
use serde_json::Value;
use tokio::sync::watch;
use tokio::time::Instant;

use super::{Host, Program, admission, call_error, finish};

const BLITZ_SDK: &str = include_str!("blitz_sdk.js");
const BLITZ_RETRY_BACKOFF: Duration = Duration::from_secs(5);

pub(super) struct Sandbox(Arc<BlitzPool>);

#[derive(Debug, Clone)]
pub(super) struct BlitzTools {
    pub(super) workerd: PathBuf,
    pub(super) esbuild: PathBuf,
    pub(super) bwrap: PathBuf,
    pub(super) supervisor: PathBuf,
}

#[derive(Debug)]
pub(super) enum BlitzSelection {
    Ready(BlitzTools),
    Broken(String),
}

/// A runtime override, then the path the Nix build pinned, then PATH.
fn executable(matrix: &str, cowboy: &str, pinned: Option<&str>, name: &str) -> Option<PathBuf> {
    let found = raw_configured(matrix, cowboy, pinned).or_else(|| {
        std::env::split_paths(&std::env::var_os("PATH")?)
            .map(|directory| directory.join(name))
            .find(|path| path.is_file())
    })?;
    std::fs::canonicalize(found).ok()
}

fn raw_configured(matrix: &str, cowboy: &str, pinned: Option<&str>) -> Option<PathBuf> {
    // An explicitly empty override is invalid, not permission to select
    // another binary. The build-time path is a fallback only when unset.
    crate::config::compat::env_os(matrix, cowboy)
        .map(PathBuf::from)
        .or_else(|| pinned.filter(|v| !v.is_empty()).map(PathBuf::from))
}

fn canonicalize_tool(name: &str, raw: Option<PathBuf>) -> Result<PathBuf, String> {
    let path = raw.ok_or_else(|| format!("missing Blitz tool: {name}"))?;
    std::fs::canonicalize(&path).map_err(|e| format!("unresolvable Blitz tool {name}: {e}"))
}

pub(super) fn select_blitz_tools(
    workerd_raw: Option<PathBuf>,
    esbuild_raw: Option<PathBuf>,
    supervisor_raw: Option<PathBuf>,
    bwrap: Option<PathBuf>,
) -> BlitzSelection {
    let workerd = match canonicalize_tool("workerd", workerd_raw) {
        Ok(p) => p,
        Err(e) => return BlitzSelection::Broken(e),
    };
    let esbuild = match canonicalize_tool("esbuild", esbuild_raw) {
        Ok(p) => p,
        Err(e) => return BlitzSelection::Broken(e),
    };
    let supervisor = match canonicalize_tool("cowboy-sandbox-supervisor", supervisor_raw) {
        Ok(p) => p,
        Err(e) => return BlitzSelection::Broken(e),
    };
    let Some(bwrap) = bwrap else {
        return BlitzSelection::Broken("unresolvable bwrap for Blitz sandbox".into());
    };
    BlitzSelection::Ready(BlitzTools {
        workerd,
        esbuild,
        bwrap,
        supervisor,
    })
}

pub(super) fn configured_blitz_selection() -> BlitzSelection {
    let workerd_raw = raw_configured(
        "MATRIX_AGENT_SANDBOX_WORKERD",
        "COWBOY_AGENT_SANDBOX_WORKERD",
        option_env!("MATRIX_AGENT_SANDBOX_WORKERD").or(option_env!("COWBOY_AGENT_SANDBOX_WORKERD")),
    );
    let esbuild_raw = raw_configured(
        "MATRIX_AGENT_SANDBOX_ESBUILD",
        "COWBOY_AGENT_SANDBOX_ESBUILD",
        option_env!("MATRIX_AGENT_SANDBOX_ESBUILD").or(option_env!("COWBOY_AGENT_SANDBOX_ESBUILD")),
    );
    let supervisor_raw = raw_configured(
        "MATRIX_AGENT_SANDBOX_SUPERVISOR",
        "COWBOY_AGENT_SANDBOX_SUPERVISOR",
        option_env!("MATRIX_AGENT_SANDBOX_SUPERVISOR")
            .or(option_env!("COWBOY_AGENT_SANDBOX_SUPERVISOR")),
    );
    let bwrap = executable(
        "MATRIX_AGENT_SANDBOX_BWRAP",
        "COWBOY_AGENT_SANDBOX_BWRAP",
        option_env!("MATRIX_AGENT_SANDBOX_BWRAP").or(option_env!("COWBOY_AGENT_SANDBOX_BWRAP")),
        "bwrap",
    );
    select_blitz_tools(workerd_raw, esbuild_raw, supervisor_raw, bwrap)
}

#[derive(Clone)]
enum PoolOutcome<T> {
    Pending,
    Ready(Arc<T>),
    Failed,
}

enum PoolState<T> {
    Empty,
    Starting(watch::Receiver<PoolOutcome<T>>),
    Ready(Arc<T>),
    Failed { retry_after: Instant },
}

/// Single-flight, detached, retryable pool initializer: at most one blocking
/// startup runs at a time, caller timeouts cancel only the wait (never the
/// startup task), and completion always caches `Ready` or records `Failed` with
/// backoff.
pub(super) struct RetryablePool<T: Send + Sync + 'static> {
    state: Arc<Mutex<PoolState<T>>>,
    backoff: Duration,
}

impl<T: Send + Sync + 'static> RetryablePool<T> {
    pub(super) fn new(backoff: Duration) -> Self {
        Self {
            state: Arc::new(Mutex::new(PoolState::Empty)),
            backoff,
        }
    }

    pub(super) async fn get_or_start<F>(
        &self,
        timeout: Duration,
        init: F,
    ) -> Result<Arc<T>, &'static str>
    where
        F: FnOnce() -> Result<T, String> + Send + 'static,
    {
        let mut rx = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            match &*guard {
                PoolState::Ready(pool) => return Ok(Arc::clone(pool)),
                PoolState::Failed { retry_after } if Instant::now() < *retry_after => {
                    return Err("runtime_unavailable");
                }
                PoolState::Starting(existing) => existing.clone(),
                PoolState::Empty | PoolState::Failed { .. } => {
                    let (tx, rx) = watch::channel(PoolOutcome::Pending);
                    *guard = PoolState::Starting(rx.clone());
                    let state = Arc::clone(&self.state);
                    let backoff = self.backoff;
                    tokio::spawn(async move {
                        let outcome = tokio::task::spawn_blocking(init).await;
                        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                        match outcome {
                            Ok(Ok(val)) => {
                                let pool = Arc::new(val);
                                *guard = PoolState::Ready(Arc::clone(&pool));
                                tracing::info!(
                                    "Agent sandbox engine: Matrix sandbox (workerd+seccomp+cgroup)"
                                );
                                let _ = tx.send(PoolOutcome::Ready(pool));
                            }
                            Ok(Err(err)) => {
                                tracing::error!(
                                    error = %err,
                                    retry_after_secs = backoff.as_secs(),
                                    "Blitz agent sandbox failed startup checks; failing closed until retry"
                                );
                                *guard = PoolState::Failed {
                                    retry_after: Instant::now() + backoff,
                                };
                                let _ = tx.send(PoolOutcome::Failed);
                            }
                            Err(err) => {
                                tracing::error!(
                                    error = %err,
                                    retry_after_secs = backoff.as_secs(),
                                    "Blitz agent sandbox startup task panicked; failing closed until retry"
                                );
                                *guard = PoolState::Failed {
                                    retry_after: Instant::now() + backoff,
                                };
                                let _ = tx.send(PoolOutcome::Failed);
                            }
                        }
                    });
                    rx
                }
            }
        };

        let waited =
            tokio::time::timeout(timeout, rx.wait_for(|o| !matches!(o, PoolOutcome::Pending)))
                .await;
        match waited {
            Ok(Ok(guard)) => match &*guard {
                PoolOutcome::Ready(pool) => Ok(Arc::clone(pool)),
                PoolOutcome::Failed | PoolOutcome::Pending => Err("runtime_unavailable"),
            },
            Ok(Err(_)) => Err("runtime_unavailable"),
            Err(_) => Err("timeout"),
        }
    }
}

static BLITZ_POOL: LazyLock<RetryablePool<BlitzPool>> =
    LazyLock::new(|| RetryablePool::new(BLITZ_RETRY_BACKOFF));
static BROKEN_CONFIG_LOGGED: OnceLock<()> = OnceLock::new();

fn start_blitz_pool_blocking(tools: BlitzTools) -> Result<BlitzPool, String> {
    let run_root = default_run_root()?;
    let ephemeral_tmp = run_root
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("cb-"))
        && run_root.parent() == Some(std::path::Path::new("/tmp"));
    let cfg = BlitzConfig {
        workerd: tools.workerd,
        esbuild: tools.esbuild,
        bwrap: tools.bwrap,
        supervisor: tools.supervisor,
        run_root: run_root.clone(),
        memory_bytes: BlitzConfig::default_memory_bytes(),
    };
    let res = BlitzPool::start(cfg, admission::GLOBAL_SLOTS);
    if res.is_err() && ephemeral_tmp {
        let _ = std::fs::remove_dir(&run_root);
    }
    res
}

impl Sandbox {
    #[cfg(test)]
    pub(super) fn from_pool(pool: Arc<BlitzPool>) -> Self {
        Self(pool)
    }

    pub(super) async fn resolve(timeout: Duration) -> Result<Self, &'static str> {
        match configured_blitz_selection() {
            BlitzSelection::Broken(reason) => {
                BROKEN_CONFIG_LOGGED.get_or_init(|| {
                    tracing::error!(
                        error = %reason,
                        "Blitz agent sandbox configuration is missing, incomplete, or unresolvable; failing closed"
                    );
                });
                Err("runtime_unavailable")
            }
            BlitzSelection::Ready(tools) => BLITZ_POOL
                .get_or_start(timeout, move || start_blitz_pool_blocking(tools))
                .await
                .map(Self),
        }
    }

    pub(super) async fn execute(&self, program: &Program, host: &impl Host) -> Value {
        let start = tokio::time::Instant::now();
        let (profile, diag) = super::query::checker::prepare(
            if program.module { "" } else { &program.code },
            program.typescript,
            host,
            program.timeout_ms,
        )
        .await;
        let remaining = program
            .timeout_ms
            .saturating_sub(start.elapsed().as_millis() as u64);
        if remaining == 0 {
            return super::error("timeout");
        }
        if let Some(error) = diag {
            return error;
        }
        let sdk = BLITZ_SDK.replace(
            "/*query-kinds*/[]",
            &serde_json::json!(profile.names().collect::<Vec<_>>()).to_string(),
        );
        let source = if program.module {
            program.code.clone()
        } else {
            // The body may already declare a local named matrix. A nested
            // lexical block preserves that source compatibility.
            format!(
                "export default async function ({{ cowboy, matrix }}) {{\n{{\n{}\n}}\n}}\n",
                program.code
            )
        };
        self.0
            .execute(
                &source,
                program.typescript,
                remaining,
                &sdk,
                &RuntimeHost(host),
            )
            .await
    }
}

struct RuntimeHost<'a, H>(&'a H);
impl<H: Host> matrix_codeact_runtime::Host for RuntimeHost<'_, H> {
    fn call<'a>(
        &'a self,
        op: &'a str,
        args: Value,
        remaining: Duration,
    ) -> BoxFuture<'a, Result<Value, String>> {
        self.0.call(op, args, remaining)
    }
    fn call_with_budget<'a>(
        &'a self,
        op: &'a str,
        args: Value,
        remaining: Duration,
        budget: &'a CallBudget<'_>,
    ) -> BoxFuture<'a, Result<Value, String>> {
        self.0.call_with_budget(op, args, remaining, budget)
    }
    fn authorize_before_relay<'a>(
        &'a self,
        op: &'a str,
        args: &'a Value,
        reply: &'a Value,
    ) -> BoxFuture<'a, Result<(), String>> {
        self.0.authorize_before_relay(op, args, reply)
    }
    fn commit_after_relay<'a>(
        &'a self,
        op: &'a str,
        args: &'a Value,
        reply: &'a Value,
    ) -> BoxFuture<'a, ()> {
        self.0.commit_after_relay(op, args, reply)
    }
    fn finish(&self, done: bool, frame: Value) -> Value {
        finish(done, frame, |value| self.0.spill(value))
    }
    fn call_error(&self, op: &str, echo: &str, code: String) -> Value {
        call_error(op, echo, code)
    }
}

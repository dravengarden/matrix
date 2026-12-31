//! The process-wide pool, copied from the old Agent API (agent_api/sandbox.rs).
//! Fails closed whenever the tools are missing or fail their startup checks;
//! there is no unsandboxed fallback.
use crate::blitz::{BlitzConfig, BlitzPool, default_run_root};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;

/// Concurrent programs of one Machine.
pub(crate) const GLOBAL_SLOTS: usize = 6;
const BLITZ_RETRY_BACKOFF: Duration = Duration::from_secs(5);

/// The tools beside this program. The Machine package puts them there; the
/// old variables replace single ones in a test.
fn tool(variable: &str, name: &str) -> Result<PathBuf, String> {
    let path = match std::env::var_os(variable) {
        Some(path) => PathBuf::from(path),
        None => std::env::current_exe()
            .map_err(|e| format!("own path: {e}"))?
            .with_file_name(name),
    };
    std::fs::canonicalize(&path).map_err(|e| format!("unresolvable tool {name}: {e}"))
}

fn start() -> Result<BlitzPool, String> {
    let workerd = tool("MATRIX_AGENT_SANDBOX_WORKERD", "matrix-program-workerd")?;
    let esbuild = tool("MATRIX_AGENT_SANDBOX_ESBUILD", "matrix-program-esbuild")?;
    let bwrap = tool("MATRIX_AGENT_SANDBOX_BWRAP", "matrix-program-bwrap")?;
    let supervisor = tool(
        "MATRIX_AGENT_SANDBOX_SUPERVISOR",
        "matrix-program-supervisor",
    )?;
    let run_root = default_run_root()?;
    let ephemeral_tmp = run_root
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("cb-"))
        && run_root.parent() == Some(Path::new("/tmp"));
    let cfg = BlitzConfig {
        workerd,
        esbuild,
        bwrap,
        supervisor,
        run_root: run_root.clone(),
        memory_bytes: BlitzConfig::default_memory_bytes(),
    };
    let res = BlitzPool::start(cfg, GLOBAL_SLOTS);
    if res.is_err() && ephemeral_tmp {
        let _ = std::fs::remove_dir(&run_root);
    }
    res
}

static BLITZ_POOL: LazyLock<RetryablePool<BlitzPool>> =
    LazyLock::new(|| RetryablePool::new(BLITZ_RETRY_BACKOFF));

/// The checked pool of this process.
pub(crate) async fn resolve(timeout: Duration) -> Result<Arc<BlitzPool>, &'static str> {
    BLITZ_POOL.get_or_start(timeout, start).await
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
struct RetryablePool<T: Send + Sync + 'static> {
    state: Arc<Mutex<PoolState<T>>>,
    backoff: Duration,
}

impl<T: Send + Sync + 'static> RetryablePool<T> {
    fn new(backoff: Duration) -> Self {
        Self {
            state: Arc::new(Mutex::new(PoolState::Empty)),
            backoff,
        }
    }

    async fn get_or_start<F>(&self, timeout: Duration, init: F) -> Result<Arc<T>, &'static str>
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
                                eprintln!(
                                    "Agent sandbox engine: Matrix sandbox (workerd+seccomp+cgroup)"
                                );
                                let _ = tx.send(PoolOutcome::Ready(pool));
                            }
                            Ok(Err(err)) => {
                                eprintln!(
                                    "Blitz agent sandbox failed startup checks; failing closed until retry: {err}"
                                );
                                *guard = PoolState::Failed {
                                    retry_after: Instant::now() + backoff,
                                };
                                let _ = tx.send(PoolOutcome::Failed);
                            }
                            Err(err) => {
                                eprintln!(
                                    "Blitz agent sandbox startup task panicked; failing closed until retry: {err}"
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn retryable_pool_timeout_preserves_single_flight_startup_and_backoff() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        // 1. Caller times out while startup is in progress; startup still finishes
        // once and caches Ready without spawning parallel cold starts.
        let ok_pool = Arc::new(RetryablePool::<u32>::new(Duration::from_millis(200)));
        let starts = Arc::new(AtomicUsize::new(0));
        let s1 = Arc::clone(&starts);
        let first = ok_pool
            .get_or_start(Duration::from_millis(25), move || {
                s1.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(120));
                Ok(42)
            })
            .await;
        assert_eq!(first, Err("timeout"));

        // A second caller arriving during the same startup shares it (starts stays 1).
        let s2 = Arc::clone(&starts);
        let second = ok_pool
            .get_or_start(Duration::from_secs(1), move || {
                s2.fetch_add(1, Ordering::SeqCst);
                Ok(99)
            })
            .await;
        assert_eq!(second.as_deref(), Ok(&42));
        assert_eq!(starts.load(Ordering::SeqCst), 1);

        // 2. Slow failing startup whose caller times out still records Failed with
        // backoff intact, preventing parallel retries until backoff elapses.
        let fail_pool = RetryablePool::<u32>::new(Duration::from_millis(180));
        let fail_starts = Arc::new(AtomicUsize::new(0));
        let f1 = Arc::clone(&fail_starts);
        let err1 = fail_pool
            .get_or_start(Duration::from_millis(20), move || {
                f1.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(80));
                Err("probe failed".into())
            })
            .await;
        assert_eq!(err1, Err("timeout"));

        tokio::time::sleep(Duration::from_millis(100)).await;
        let f2 = Arc::clone(&fail_starts);
        let err2 = fail_pool
            .get_or_start(Duration::from_secs(1), move || {
                f2.fetch_add(1, Ordering::SeqCst);
                Ok(7)
            })
            .await;
        assert_eq!(err2, Err("runtime_unavailable"));
        assert_eq!(fail_starts.load(Ordering::SeqCst), 1);

        // After backoff expires, next caller retries and succeeds.
        tokio::time::sleep(Duration::from_millis(200)).await;
        let f3 = Arc::clone(&fail_starts);
        let ok3 = fail_pool
            .get_or_start(Duration::from_secs(1), move || {
                f3.fetch_add(1, Ordering::SeqCst);
                Ok(7)
            })
            .await;
        assert_eq!(ok3.as_deref(), Ok(&7));
        assert_eq!(fail_starts.load(Ordering::SeqCst), 2);
    }
}

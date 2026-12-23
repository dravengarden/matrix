//! Failures at the points where one database has committed and the other has
//! not.

use anyhow::{Result, bail};

/// Names the point at which this process kills itself, on whatever thread
/// reaches it.
pub const KILL_AT: &str = "MATRIX_TEST_KILL_AT";

tokio::task_local! { static FAIL: &'static str; }

/// Run `work` so that it fails at `point`.
pub async fn failing_at<T>(point: &'static str, work: impl Future<Output = T>) -> T {
    FAIL.scope(point, work).await
}

/// # Errors
/// If this work fails at `point`.
pub fn hit(point: &str) -> Result<()> {
    if std::env::var(KILL_AT).is_ok_and(|kill| kill == point) {
        use rustix::process::{Signal, getpid, kill_process};
        kill_process(getpid(), Signal::KILL)?;
        // The signal may take effect a little later.
        loop {
            std::thread::park();
        }
    }
    if FAIL.try_with(|fail| *fail == point).unwrap_or_default() {
        bail!("failed {point}");
    }
    Ok(())
}

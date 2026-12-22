//! Failures at the points where one database has committed and the other has
//! not.
use anyhow::{Result, bail};

tokio::task_local! { static FAIL: &'static str; }

/// Run `work` so that it fails at `point`.
pub async fn failing_at<T>(point: &'static str, work: impl Future<Output = T>) -> T {
    FAIL.scope(point, work).await
}

pub(super) fn hit(point: &str) -> Result<()> {
    if FAIL.try_with(|fail| *fail == point).unwrap_or_default() {
        bail!("failed {point}");
    }
    Ok(())
}

//! Failures at the points where one database has committed and the other has
//! not.

use std::sync::{Arc, Barrier};

use anyhow::{Result, bail};

/// Names the point at which this process kills itself, on whatever thread
/// reaches it.
pub const KILL_AT: &str = "MATRIX_TEST_KILL_AT";

tokio::task_local! { static FAIL: &'static str; }
tokio::task_local! { static WAIT: (&'static str, Arc<Barrier>); }

/// Run `work` so that it waits at `point`, on a runtime with several threads. It meets
/// `test` there twice: when it gets there, and before it goes on.
pub async fn waiting_at<T>(
    point: &'static str,
    test: Arc<Barrier>,
    work: impl Future<Output = T>,
) -> T {
    WAIT.scope((point, test), work).await
}

type Meanwhile = (&'static str, Arc<dyn Fn() + Send + Sync>);
tokio::task_local! { static MEANWHILE: Meanwhile; }

/// Run `work`, and `other` at the moment when it reaches `point`.
pub async fn meanwhile_at<T>(
    point: &'static str,
    other: impl Fn() + Send + Sync + 'static,
    work: impl Future<Output = T>,
) -> T {
    MEANWHILE.scope((point, Arc::new(other)), work).await
}

/// Run `work` so that it fails at `point`.
pub async fn failing_at<T>(point: &'static str, work: impl Future<Output = T>) -> T {
    FAIL.scope(point, work).await
}

/// `work` for a task of its own, which fails and waits like the present one.
pub fn carried<T>(work: impl Future<Output = T>) -> impl Future<Output = T> {
    let fail = FAIL.try_with(|fail| *fail).unwrap_or_default();
    let wait = WAIT.try_with(Clone::clone).ok();
    let meanwhile = MEANWHILE.try_with(Clone::clone).ok();
    async move {
        let work = Box::pin(FAIL.scope(fail, work));
        match (wait, meanwhile) {
            (None, None) => work.await,
            (Some(wait), None) => WAIT.scope(wait, work).await,
            (None, Some(other)) => MEANWHILE.scope(other, work).await,
            (Some(wait), Some(other)) => WAIT.scope(wait, MEANWHILE.scope(other, work)).await,
        }
    }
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
    let wait = WAIT.try_with(|(at, test)| (*at == point).then(|| Arc::clone(test)));
    if let Ok(Some(test)) = wait {
        tokio::task::block_in_place(|| {
            test.wait();
            test.wait();
        });
    }
    let _ = MEANWHILE.try_with(|(at, other)| {
        if *at == point {
            other();
        }
    });
    if FAIL.try_with(|fail| *fail == point).unwrap_or_default() {
        bail!("failed {point}");
    }
    Ok(())
}

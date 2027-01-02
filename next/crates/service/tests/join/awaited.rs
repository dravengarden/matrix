//! Waiting for what another process must do. Only the event ends such a wait,
//! never a guess at how fast a busy host is.
use std::{future::Future, io::Write, panic::Location, sync::Once, time::Duration};

/// What has not come by now never will. This only ends a broken test.
pub const NEVER: Duration = Duration::from_secs(60);

#[track_caller]
pub fn awaited<F: Future>(event: F) -> impl Future<Output = F::Output> {
    let place = Location::caller();
    async move {
        tokio::time::timeout(NEVER, event)
            .await
            .unwrap_or_else(|_| panic!("{place}: what must come never came"))
    }
}

/// Here the time is what a test proves, and `claim` says what. The limit lies
/// before the moment at which the service would go on without that claim.
pub async fn within<F: Future>(limit: Duration, claim: &str, event: F) -> F::Output {
    tokio::time::timeout(limit, event)
        .await
        .unwrap_or_else(|_| panic!("not within {limit:?}: {claim}"))
}

/// Tests that start the service and were chosen by nobody. More in one run is a
/// full regression, which belongs to the release.
const UNCHOSEN: u64 = 200;
const RELEASE: &str = "/srv/storage/fast0/agent/worktrees/matrix/release-tests/lock";

/// tools/native.py chooses tests and says so. A release holds its lock.
pub fn chosen() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let Ok(run) = std::env::var("NEXTEST_RUN_ID") else {
            return;
        };
        let released = || {
            std::fs::File::open(RELEASE)
                .is_ok_and(|lock| matches!(lock.try_lock(), Err(std::fs::TryLockError::WouldBlock)))
        };
        if std::env::var_os("NEXT_TESTS").is_some() || released() {
            return;
        }
        let count = std::env::temp_dir().join(format!("next-run-{run}"));
        let mut options = std::fs::OpenOptions::new();
        let mut file = options.append(true).create(true).open(count).unwrap();
        file.write_all(b".").unwrap();
        assert!(
            file.metadata().unwrap().len() <= UNCHOSEN,
            "refused: this is a full regression. Use tools/native.py desk or related"
        );
    });
}

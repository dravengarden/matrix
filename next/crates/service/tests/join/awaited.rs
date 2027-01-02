//! Waiting for what another process must do. Only the event ends such a wait,
//! never a guess at how fast a busy host is.
use std::{future::Future, panic::Location, time::Duration};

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

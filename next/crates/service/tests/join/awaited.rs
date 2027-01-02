//! Waiting for what another process must do. Only the event ends such a wait,
//! never a guess at how fast a busy host is.
use std::{future::Future, io::Write, panic::Location, time::Duration};

/// A wait over this is reported, not failed: a wake-up that got lost and that a
/// later tick repairs only makes a test slower.
const LONG: Duration = Duration::from_secs(5);

fn report(place: &Location<'_>, took: Duration) {
    if took > LONG
        && let Some(file) = std::env::var_os("SLOW_WAITS")
        && let Ok(mut file) = std::fs::OpenOptions::new().append(true).open(file)
    {
        let _ = writeln!(file, "{place} waited {:.1}s", took.as_secs_f32());
    }
}

/// What has not come by now never will. This only ends a broken test.
pub const NEVER: Duration = Duration::from_secs(60);

#[track_caller]
pub fn awaited<F: Future>(event: F) -> impl Future<Output = F::Output> {
    let place = Location::caller();
    async move {
        let start = std::time::Instant::now();
        let end = tokio::time::timeout(NEVER, event).await;
        report(place, start.elapsed());
        end.unwrap_or_else(|_| panic!("{place}: what must come never came"))
    }
}

/// Here the time is what a test proves, and `claim` says what. The limit lies
/// before the moment at which the service would go on without that claim.
pub async fn within<F: Future>(limit: Duration, claim: &str, event: F) -> F::Output {
    tokio::time::timeout(limit, event)
        .await
        .unwrap_or_else(|_| panic!("not within {limit:?}: {claim}"))
}

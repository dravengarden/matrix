//! Time in which this whole process did not run is not a worker's silence.
//!
//! Limits are measured on a clock that goes on while the process is stopped,
//! frozen with its cgroup or starved. Afterwards every limit looks expired and
//! a healthy worker, which was often held up as well, had no chance to report.
//! So each limit starts again when such a pause ends.
use super::*;
use tokio::time::Instant as Clock;

const BEAT: Duration = Duration::from_secs(1);
/// A missing beat this long is a pause. Workers report this often, so shorter
/// ones cannot use up a limit that spans several reports.
const PAUSE: Duration = Duration::from_secs(10);

#[derive(Default)]
struct State {
    /// None until the beat runs: without it, every wait would look like a pause.
    beat: Option<Clock>,
    resumed: Option<Clock>,
}

#[derive(Default)]
pub(super) struct Pauses(Mutex<State>);

impl Pauses {
    pub(super) async fn run(&self) {
        self.0.lock().beat = Some(Clock::now());
        loop {
            tokio::time::sleep(BEAT).await;
            self.since_resume();
        }
    }

    /// Also notices a pause by itself: after one, a limit's own timer can fire
    /// before the beat does.
    fn since_resume(&self) -> Option<Duration> {
        let now = Clock::now();
        let mut state = self.0.lock();
        if let Some(beat) = state.beat
            && now.duration_since(beat) > PAUSE
        {
            tracing::warn!(
                paused_seconds = now.duration_since(beat).as_secs(),
                "Machine did not run for a while; workers get their full time to report again"
            );
            state.resumed = Some(now);
        }
        state.beat = state.beat.map(|_| now);
        state.resumed.map(|resumed| now.duration_since(resumed))
    }

    /// `elapsed`, but no more than what passed since the last pause ended.
    pub(super) fn limit(&self, elapsed: Duration) -> Duration {
        self.since_resume()
            .map_or(elapsed, |resumed| elapsed.min(resumed))
    }

    /// Waits until `limit` has passed without a pause in it.
    pub(super) async fn sleep(&self, limit: Duration) {
        let started = Clock::now();
        loop {
            let waited = self.limit(started.elapsed());
            if waited >= limit {
                return;
            }
            tokio::time::sleep(limit - waited).await;
        }
    }

    #[cfg(test)]
    pub(super) fn beat_at(&self, age: Duration) {
        self.0.lock().beat = Clock::now().checked_sub(age);
    }

    #[cfg(test)]
    pub(super) fn resumed_at(&self, age: Duration) {
        self.0.lock().resumed = Clock::now().checked_sub(age);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_wait_starts_again_after_a_pause_and_still_ends() {
        let pauses = Arc::new(Pauses::default());
        let beat = Arc::clone(&pauses);
        let beat = tokio::spawn(async move { beat.run().await });
        let started = Clock::now();
        pauses.sleep(Duration::from_secs(45)).await;
        assert_eq!(started.elapsed(), Duration::from_secs(45));

        let waiting = Arc::clone(&pauses);
        let started = Clock::now();
        let wait = tokio::spawn(async move { waiting.sleep(Duration::from_secs(45)).await });
        tokio::time::sleep(Duration::from_millis(30_500)).await;
        // Every timer is due at once, as after SIGCONT. Their order is open.
        tokio::time::advance(Duration::from_secs(600)).await;
        wait.await.unwrap();
        let waited = started.elapsed().as_secs_f64();
        assert!((675.0..677.0).contains(&waited), "{waited}");
        beat.abort();
    }
}

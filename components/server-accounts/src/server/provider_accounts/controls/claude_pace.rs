//! The sessions of a released Claude account start one after another. While
//! it was held every session kept its work, and all of it would otherwise go
//! out at the same moment.
//!
//! Which sessions those are follows from the account's control record alone:
//! every session that existed when the hold ended, until its first start
//! after it. Nothing is remembered about why a session waits, so neither a
//! rewritten wait nor another shortage lets one skip its turn, and a new
//! Controller process reaches the same answer (it spaces a session that
//! already started once more).
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use tokio::time::Instant;

use crate::core::SessionMeta;

/// Between the first starts of two sessions.
pub(super) const GAP: Duration = Duration::from_secs(15);

/// How long after its release an account is spaced. Enough for thousands of
/// sessions; it only keeps an old release from delaying work forever.
const WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Default)]
pub(super) struct Pace(parking_lot::Mutex<HashMap<String, Release>>);

struct Release {
    revision: i64,
    at_ms: i64,
    started: HashSet<String>,
    last: Option<Instant>,
}

impl Pace {
    /// How long the session of `meta` still waits for its turn, if at all.
    /// `release` is the account's last one (`claude_hold::release`); a state
    /// entered since does not end the spacing. `take` starts the session.
    pub(super) fn wait(
        &self,
        meta: &SessionMeta,
        release: Option<(i64, i64)>,
        now_ms: i64,
        take: bool,
    ) -> Option<Duration> {
        let account = meta.provider_account_id.as_str();
        let mut accounts = self.0.lock();
        if let Some((revision, at_ms)) = release
            && accounts
                .get(account)
                .is_none_or(|known| known.revision != revision)
        {
            let last = accounts.get(account).and_then(|known| known.last);
            let started = HashSet::new();
            accounts.insert(
                account.to_owned(),
                Release {
                    revision,
                    at_ms,
                    started,
                    last,
                },
            );
        }
        let released = accounts.get_mut(account)?;
        if now_ms.saturating_sub(released.at_ms) >= WINDOW_MS
            || meta.created_at_ms.is_some_and(|at| at > released.at_ms)
            || released.started.contains(&meta.id)
        {
            return None;
        }
        let since = released.last.map(|at| at.elapsed());
        if let Some(rest) = since.and_then(|since| GAP.checked_sub(since))
            && !rest.is_zero()
        {
            return Some(rest);
        }
        if take {
            released.last = Some(Instant::now());
            released.started.insert(meta.id.clone());
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, account: &str) -> SessionMeta {
        let mut meta = crate::store::fixtures::session(id);
        meta.provider = "claude-code".into();
        meta.provider_account_id = account.parse().unwrap();
        meta.created_at_ms = Some(1);
        meta
    }

    #[tokio::test(start_paused = true)]
    async fn a_released_account_starts_one_session_per_gap() {
        const ACCOUNT: &str = "33333333-3333-4333-8333-333333333333";
        let (a, b) = (session("a", ACCOUNT), session("b", ACCOUNT));
        let other = session("c", "44444444-4444-4444-8444-444444444444");
        let released = Some((3, 100));
        let pace = Pace::default();
        assert_eq!(pace.wait(&a, None, 200, true), None, "never released");
        // Asking takes no turn.
        assert_eq!(pace.wait(&b, released, 200, false), None);
        assert_eq!(pace.wait(&a, released, 200, true), None);
        assert_eq!(pace.wait(&b, released, 200, true), Some(GAP));
        assert_eq!(pace.wait(&a, released, 200, true), None, "it has started");
        assert_eq!(pace.wait(&other, released, 200, true), None);
        let mut new = session("new", ACCOUNT);
        new.created_at_ms = Some(150);
        assert_eq!(pace.wait(&new, released, 200, true), None);

        // Whatever the account's record says meanwhile.
        assert_eq!(pace.wait(&b, None, 200, true), Some(GAP));
        tokio::time::advance(GAP).await;
        assert_eq!(pace.wait(&b, None, 200, true), None);

        // The next release starts over, still behind the last start.
        let again = Some((5, 300));
        assert_eq!(pace.wait(&a, again, 400, true), Some(GAP));
        assert_eq!(pace.wait(&a, again, 300 + WINDOW_MS, true), None);
    }
}

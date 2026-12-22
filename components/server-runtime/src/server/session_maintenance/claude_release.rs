//! The queues of a released Claude account start one after another. While the
//! account was held every session kept its prompt, and all of them would
//! otherwise go out in the same tick.
use std::collections::HashMap;
use std::time::Duration;

use tokio::time::Instant;

use crate::account_controls::claude_hold;
use crate::core::SessionMeta;

/// Between two sessions of one account that waited for its hold to end.
pub const GAP: Duration = Duration::from_secs(15);

#[derive(Default)]
pub struct Spacing(parking_lot::Mutex<HashMap<String, Instant>>);

impl Spacing {
    /// Whether a session that waited for its account's hold may start now.
    pub fn ready(&self, meta: &SessionMeta) -> bool {
        self.0
            .lock()
            .get(meta.provider_account_id.as_str())
            .is_none_or(|at| at.elapsed() >= GAP)
    }

    /// One did; the account's next one waits for [`GAP`].
    pub fn started(&self, meta: &SessionMeta) {
        let account = meta.provider_account_id.as_str().to_owned();
        self.0.lock().insert(account, Instant::now());
    }
}

pub fn was_held(meta: &SessionMeta, reason: &str) -> bool {
    meta.provider == "claude-code" && claude_hold::is_wait(reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_released_account_starts_one_waiting_session_per_gap() {
        let mut meta = crate::store::fixtures::session("s");
        meta.provider = "claude-code".into();
        meta.provider_account_id = "33333333-3333-4333-8333-333333333333".parse().unwrap();
        let mut other = meta.clone();
        other.provider_account_id = "44444444-4444-4444-8444-444444444444".parse().unwrap();
        let spacing = Spacing::default();
        assert!(spacing.ready(&meta));
        spacing.started(&meta);
        assert!(!spacing.ready(&meta) && spacing.ready(&other));
        tokio::time::advance(GAP).await;
        assert!(spacing.ready(&meta));

        assert!(was_held(
            &meta,
            "Claude rejected this account's sign-in; sign in to it again"
        ));
        assert!(!was_held(&meta, "waiting for memory"));
        meta.provider = "antigravity".into();
        assert!(!was_held(&meta, "this account requires verification"));
    }
}

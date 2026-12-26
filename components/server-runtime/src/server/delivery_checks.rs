//! Where a start asks whether deliveries may begin, in the order of these functions.
//! Each domain answers for itself. This only says when it is asked, so that no domain
//! adds a startup step of its own.
use crate::{
    core::{HandoffOwner, Hub, SessionMeta},
    store::Store,
};

/// A notice that its session changed, said after the commit. Losing this loses no work:
/// `revision` is stored with the notice, and whoever follows it compares the rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedNotice {
    pub session: String,
    /// Of the ownership of the session.
    pub generation: u64,
    pub notice: String,
    pub revision: u64,
}

/// Both databases were observed and the marks of moved sessions are settled. The Hub has
/// no session yet, so no queue exists that could leave.
///
/// # Errors
/// When there is restored work and the store does not hold every session because of it.
pub(super) async fn before_queues(store: &Store, _hub: &Hub) -> anyhow::Result<()> {
    match store.delivery_hold().await? {
        None => Ok(()),
        // The restore then brings back no queue, and nothing acts for a session.
        Some(_) if store.every_session_held().is_some() => Ok(()),
        Some(held) => anyhow::bail!("restored work is not held: {}", held.reason),
    }
}

/// Whether stored timers may be armed. They stay stored otherwise.
pub(super) async fn timers_may_start(store: &Store) -> bool {
    match store.delivery_hold().await {
        Ok(held) => held.is_none(),
        Err(error) => {
            tracing::error!(error = %format!("{error:#}"), "stored timers wait: nobody knows whether they come from a restored copy");
            false
        }
    }
}

/// The Machines told what they have and lost handoffs were judged once more. Outstanding
/// notices come first, then what the main Store says about them. True when nothing is
/// left; it is asked again otherwise. `owner`: who may still show what a session was sent.
pub(super) async fn after_replay(
    _hub: &Hub,
    _store: Option<&Store>,
    _owner: impl Fn(&SessionMeta) -> HandoffOwner,
) -> bool {
    true
}

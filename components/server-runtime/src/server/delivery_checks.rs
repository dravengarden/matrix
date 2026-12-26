//! Where a start asks whether deliveries may begin, in the order of these functions, and
//! where a new connection asks what became of earlier ones. Each domain answers for
//! itself. This only says when it is asked, so that no domain adds a startup step of its
//! own.
use std::sync::Arc;
use std::time::Duration;

use futures::{FutureExt as _, future::BoxFuture};

use super::startup_tasks::lost_handoffs::echoed;
use crate::{
    core::{HandoffOwner, Hub, SessionMeta},
    remote_runtime::{
        RemoteRuntime,
        notice_recovery::{Left, recover_notices_of_connection, recover_unanswered_notices},
    },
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
    hub: &Hub,
    store: Option<&Store>,
    owner: impl Fn(&SessionMeta) -> HandoffOwner,
) -> bool {
    let Some(store) = store else {
        return true;
    };
    recover_unanswered_notices(hub, store, owner, shown_in(store)).await
}

/// This Machine has a new connection, maybe its first one. None when nothing is left for
/// it, otherwise when to ask again. It can run beside [`after_replay`], and it ends
/// early when the Controller stops. `runtime` is that of the connection, and can end
/// while this runs. `owner` answers `Unknown` until the Machine told what it has; that
/// does not say that its workers repeated their events.
pub(super) async fn after_reconnect(
    hub: &Hub,
    store: Option<&Store>,
    runtime: &Arc<RemoteRuntime>,
    machine: &str,
    _owner: impl Fn(&SessionMeta) -> HandoffOwner,
) -> Option<Duration> {
    let store = store?;
    // The connection itself knows more than `owner`: what its workers did not repeat yet.
    match recover_notices_of_connection(hub, store, runtime, machine, shown_in(store)).await {
        Left::Nothing => None,
        Left::More => Some(Duration::from_secs(1)),
        Left::Waits(wait) => Some(wait),
    }
}

/// Returns when a worker left something open while its Machine stays connected. Each
/// connected Machine is then asked again. It is not waited for while a Machine is being
/// asked, so what happens meanwhile has to be remembered.
pub(super) async fn something_left(hub: &Hub) {
    hub.notice_left().await;
}

/// Whether the stored transcript of a session shows a message ID.
fn shown_in(store: &Store) -> impl Fn(String, String) -> BoxFuture<'static, anyhow::Result<bool>> {
    let store = store.clone();
    move |session, cmid| {
        let store = store.clone();
        async move { echoed(Some(&store), &session, &cmid).await }.boxed()
    }
}

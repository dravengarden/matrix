//! Where a start and a new connection ask what became of earlier deliveries. Each
//! domain answers for itself. This only says when it is asked, so that no domain adds
//! a startup step of its own.
use std::sync::Arc;
use std::time::Duration;

use crate::{
    core::{HandoffOwner, Hub, SessionMeta},
    remote_runtime::{
        RemoteRuntime,
        notice_recovery::{Left, Look, recover_notices_of_connection},
    },
    store::Store,
};

/// The Machines told what they have and lost handoffs were judged once more. False keeps
/// the reconciliation of the start going, every second and without a limit. So only a
/// domain answers it that needs just another round. What waits for a Machine or a worker
/// belongs to [`after_reconnect`], as the notices without an answer do. `owner`: who may
/// still show what a session was sent.
pub(super) async fn after_replay(
    _hub: &Hub,
    _store: Option<&Store>,
    _owner: impl Fn(&SessionMeta) -> HandoffOwner,
) -> bool {
    true
}

/// This Machine has a new connection, maybe its first one. None when nothing is left for
/// it, otherwise when to ask again. It can run beside [`after_replay`], and it ends
/// early when the Controller stops. `runtime` is that of the connection, and can end
/// while this runs. It knows which workers did not repeat their events yet. `look`: where
/// the last round stopped.
pub(super) async fn after_reconnect(
    hub: &Hub,
    store: Option<&Store>,
    runtime: &Arc<RemoteRuntime>,
    machine: &str,
    look: &mut Look,
) -> Option<Duration> {
    let store = store?;
    let shown =
        |session: String, cmid: String| async move { store.shows_notice(&session, &cmid).await };
    match recover_notices_of_connection(hub, store, runtime, machine, look, shown).await {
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

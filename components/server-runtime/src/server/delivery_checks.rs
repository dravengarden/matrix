//! Where a start and a new connection ask what became of earlier deliveries. Each
//! domain answers for itself. This only says when it is asked, so that no domain adds
//! a startup step of its own.
use std::sync::Arc;
use std::time::Duration;

use crate::{
    core::{HandoffOwner, Hub, SessionMeta},
    remote_runtime::RemoteRuntime,
    store::Store,
};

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

/// This Machine has a new connection, maybe its first one. None when nothing is left for
/// it, otherwise when to ask again. It can run beside [`after_replay`], and it ends
/// early when the Controller stops. `runtime` is that of the connection, and can end
/// while this runs. `owner` answers `Unknown` until the Machine told what it has; that
/// does not say that its workers repeated their events.
pub(super) async fn after_reconnect(
    _hub: &Hub,
    _store: Option<&Store>,
    _runtime: &Arc<RemoteRuntime>,
    _machine: &str,
    _owner: impl Fn(&SessionMeta) -> HandoffOwner,
) -> Option<Duration> {
    None
}

/// Returns when a worker left something open while its Machine stays connected. Each
/// connected Machine is then asked again. It is not waited for while a Machine is being
/// asked, so what happens meanwhile has to be remembered.
pub(super) async fn something_left(_hub: &Hub) {
    std::future::pending().await
}

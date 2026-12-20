use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::sync::watch;

use super::PeerLeg;
use crate::dialer::NodeId;

/// One handle per authenticated session, shared by all its RPCs. The transport
/// must select on `cancelled()` while serving the socket and call `close()` on
/// EOF. A close is sticky even if it precedes the first poll.
#[derive(Clone, Debug)]
pub struct PeerConnectionHandle {
    pub(super) id: u64,
    pub(super) peer: NodeId,
    pub(super) generation: u64,
    pub(super) inbound_leg: Option<PeerLeg>,
    pub(super) closed: Arc<watch::Sender<bool>>,
}

impl PeerConnectionHandle {
    /// Supply identity and generation from the authenticated Node session.
    pub fn new(peer: NodeId, generation: u64) -> Self {
        // Process-local registry key, never a wire or Agent-facing ID.
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            peer,
            generation,
            inbound_leg: None,
            closed: Arc::new(watch::channel(false).0),
        }
    }

    /// For accepted sockets the listener supplies the observed path. It
    /// conveys no authority and never participates in admission.
    pub fn inbound(peer: NodeId, generation: u64, leg: PeerLeg) -> Self {
        Self {
            inbound_leg: Some(leg),
            ..Self::new(peer, generation)
        }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn close(&self) {
        self.closed.send_replace(true);
    }

    pub fn is_closed(&self) -> bool {
        *self.closed.borrow()
    }

    pub async fn cancelled(&self) {
        let _ = self.closed.subscribe().wait_for(|closed| *closed).await;
    }
}

/// A dialed transport clone refers to the same socket and cancellation state.
pub trait ConnectionCloseHook: Clone {
    fn close_handle(&self) -> &PeerConnectionHandle;
}

impl ConnectionCloseHook for PeerConnectionHandle {
    fn close_handle(&self) -> &PeerConnectionHandle {
        self
    }
}

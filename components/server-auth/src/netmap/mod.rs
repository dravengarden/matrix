//! Local checks on the payload of an authenticated Cardea netmap.
//!
//! The caller verifies Cardea's signed envelope (including sequence, expiry
//! and removals) before applying the payload. Owner pins come exclusively
//! from local configuration. Routing hints never authorize a peer: the
//! dialer must authenticate the stable node key on every path.

mod levels;
mod state;
mod types;
mod verify;

pub use levels::{Action, PackKind, PackOrigin, PermissionLevel, classify_action};
pub use state::{
    AppliedNetmap, CacheFreshness, NetmapFloorState, VerifiedEntry, apply_netmap,
    evaluate_cache_freshness,
};
pub use types::{
    EndpointHints, Netmap, NetmapEntry, NodeRevocation, OwnerPasskeyAssertion, StableNodeIdentity,
};
pub use verify::OwnerKeyPins;

#[cfg(test)]
mod tests;

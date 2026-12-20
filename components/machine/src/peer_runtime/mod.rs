//! Host-side peer maintenance and release admission (req-ab5308, req-ca5301/3).
//! Static policy cannot authenticate a peer. Home supplies verified bindings
//! and durable revocation advances, and owns operation receipts and dispatch.

mod config;
mod equivalence;
mod service;
#[cfg(test)]
mod tests;

pub use config::{PeerConfig, PeerRuntimeConfig, PolicyLoader};
pub use equivalence::passthrough_equivalence_check;
pub use service::PeerRuntimeService;

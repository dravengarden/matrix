//! Agent protocol and dispatch. The service owns the worker binding.
use service_core::{generated, http, join};
use service_wire::id;
pub mod host {
    pub mod mcp;
}

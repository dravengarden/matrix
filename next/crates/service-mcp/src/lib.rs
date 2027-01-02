//! Agent protocol and dispatch. The service owns the worker binding.
// The nested calls of one request are deeper than the default of 128 allows.
#![recursion_limit = "256"]
use service_core::{generated, http, join};
use service_wire::id;
pub mod host {
    pub mod mcp;
}

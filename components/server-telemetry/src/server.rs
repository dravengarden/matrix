//! Re-exported auth primitives and the telemetry binding coordinator.

pub use matrix_server_auth::server::http_policy::*;
pub use matrix_server_auth::server::product_auth_api::*;
pub use matrix_server_auth::server::types::*;
pub use matrix_server_auth::server::{
    AuthenticatedProductRequest, PluginFenceState, PluginLifecycleFences, ProductRequestAuth,
    RouteAuth, http_policy, operator_approval, product_auth_api, types,
};

pub mod telemetry_binding;

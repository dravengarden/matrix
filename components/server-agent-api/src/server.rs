//! Server Agent API module and widget HTTP routes.

pub use matrix_server_runtime::server::*;

pub mod agent_api;
pub mod ci_routes;
mod ci_worker_routes;
pub mod routes;

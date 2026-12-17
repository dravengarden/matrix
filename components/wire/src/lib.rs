//! Shared wire contracts between the Controller, Machine host and workers.
//!
//! Everything here is plain data plus validation; nothing depends on the
//! Controller's store, server or plugin runtime. Keeping it a separate crate
//! lets Cargo compile it once for every Cowboy feature slice.

pub mod agent_api;
pub mod automations;
pub mod delegation_goal;
pub mod execution_environment;
pub mod execution_protocol;
pub mod experiment_wire;
pub mod launch_policy;
pub mod machine_auth;
mod machine_command_protocol;
pub mod machine_protocol;
pub mod managed_calls;
pub mod mcp_binding;
mod opaque_id;
pub mod otlp;
pub mod post_edit_inspect;
pub mod project_environment;
pub mod provider_account;
pub mod runtime_trace;
pub mod runtime_wire;
pub mod service_identity;
pub mod session_agent_advance;
pub mod session_agent_key;
pub mod worker_task;
pub mod wrap_up;

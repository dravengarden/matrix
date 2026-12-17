//! Compatibility of MCP bindings with sessions that run on their own Machine
//! without an execution binding. Such a launch needs a worker that accepts the
//! plan there and a Provider whose local launcher mounts it; both are older
//! than this module in retained generations, so each declares it explicitly.
#[cfg(feature = "full")]
use crate::provider_catalog::sdk::{RuntimeCapability, RuntimeContract, RuntimeValue};

/// Signed Provider runtime literal: the local launcher mounts MCP bindings.
pub const PROVIDER_ENV: &str = "MATRIX_LOCAL_MCP_BINDINGS";
pub const PROVIDER_V1: &str = "v1";

/// The worker's `--check-capability` name of the same contract.
pub const WORKER_CAPABILITY: &str = "local-mcp-v1";

/// Whether this signed runtime mounts MCP bindings in a local session.
#[cfg(feature = "full")]
#[must_use]
pub fn provider_supported(runtime: &RuntimeContract) -> bool {
    runtime
        .required_capabilities
        .contains(&RuntimeCapability::ProviderMcpBindingsV1)
        && matches!(
            runtime.environment.get(PROVIDER_ENV),
            Some(RuntimeValue::Literal(value)) if value == PROVIDER_V1
        )
}

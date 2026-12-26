//! Controller-local MCP launch preparation shared by supervisor and runtime delivery.
use super::SessionMeta;
use crate::mcp_binding::NativeLaunchPlan;
use parking_lot::Mutex;
use std::sync::Arc;

type Resolver = dyn Fn(&SessionMeta) -> anyhow::Result<Box<NativeLaunchPlan>> + Send + Sync;

/// Clones share the installed callback. Each Controller starts with an empty service.
#[derive(Clone, Default)]
pub struct McpLaunchResolver {
    current: Arc<Mutex<Option<Arc<Resolver>>>>,
}

impl McpLaunchResolver {
    pub fn install(&self, resolver: Arc<Resolver>) {
        *self.current.lock() = Some(resolver);
    }

    /// # Errors
    /// Returns the preparation error unchanged, or refuses until installation.
    pub fn resolve(&self, session: &SessionMeta) -> anyhow::Result<Box<NativeLaunchPlan>> {
        // Snapshot the callback and release the lock before consulting Controller state.
        let resolver = self.current.lock().clone().ok_or_else(|| {
            anyhow::anyhow!("MCP launch preparation is not ready for this session")
        })?;
        resolver(session)
    }
}

impl super::Hub {
    #[must_use]
    pub fn mcp_launch(&self) -> &McpLaunchResolver {
        &self.inner.mcp_launch
    }
}

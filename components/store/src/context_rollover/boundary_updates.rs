/// Marker event separating the renewed context from the earlier history.
pub const MARKER: &str = "context_rolled_over";
pub const CLEAR_UPDATE: &str = "context_cleared";
pub const AGENT_SWITCH_UPDATE: &str = "agent_switched";
pub const BOUNDARY_UPDATES: &[&str] = &[CLEAR_UPDATE, MARKER, AGENT_SWITCH_UPDATE];

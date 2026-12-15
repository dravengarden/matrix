//! Host-owned runtime admission and automatic-placement preferences.

use super::{AgentCommand, Supervisor};
use crate::project_placement::{
    Operation, RuntimePreferences, RuntimeRestrictions, restriction_key,
};
use std::sync::Arc;

impl Supervisor {
    #[must_use]
    pub fn with_runtime_restrictions(mut self, restrictions: Arc<RuntimeRestrictions>) -> Self {
        self.hub
            .configure_runtime_restrictions(Arc::clone(&restrictions));
        self.runtime_restrictions = restrictions;
        self
    }

    #[must_use]
    pub fn with_runtime_preferences(mut self, preferences: Arc<RuntimePreferences>) -> Self {
        self.runtime_preferences = preferences;
        self
    }

    pub(super) fn check_delivery_placement(&self, session_id: &str) -> Result<(), String> {
        let info = self
            .hub
            .session_info(session_id)
            .ok_or_else(|| format!("unknown session {session_id:?}"))?;
        self.runtime_restrictions
            .check(&info.meta.provider, &info.meta.machine_id)
    }

    pub(super) fn authorize_prompt_delivery(
        &self,
        session_id: &str,
        command: &AgentCommand,
    ) -> Result<(), String> {
        self.check_delivery_placement(session_id)?;
        self.hub.authorize_automation_prompt(session_id, command)?;
        if let AgentCommand::Prompt(_, cmid, _) = command
            && !cmid
                .as_deref()
                .is_some_and(|cmid| cmid.starts_with(crate::core::MANAGED_CALL_CMID_PREFIX))
            && self.hub.is_managed_child(session_id)
        {
            // Only the parent's managed call controls a child conversation.
            return Err(
                "this child conversation is controlled by its parent's managed call".into(),
            );
        }
        Ok(())
    }

    pub fn runtime_allowed(&self, provider: &str, machine: &str) -> bool {
        self.runtime_restrictions
            .admit(provider, machine, Operation::Runtime)
    }

    /// A disconnected runtime can wait for new proof only if both host
    /// restrictions still select its exact enrollment. Never admits a launch.
    pub fn runtime_can_await_evidence(&self, provider: &str, machine: &str, key: &str) -> bool {
        self.runtime_restrictions
            .can_await_evidence(provider, machine, key)
    }

    /// Ordinary portable credentials replicate independently of placement.
    pub fn credential_delivery_allowed(&self, provider: &str, machine: &str) -> bool {
        self.runtime_restrictions
            .admit(provider, machine, Operation::Delivery)
    }

    pub fn credential_apply_allowed(
        &self,
        provider: &str,
        machine: &str,
        protocol: Option<u16>,
    ) -> bool {
        self.runtime_restrictions
            .admit(provider, machine, Operation::Apply)
            && (!crate::provider_account::MACHINE_PINNED_CUSTODY_PROVIDERS
                .contains(&restriction_key(provider))
                || protocol
                    .is_some_and(|v| v >= crate::machine_protocol::PINNED_CUSTODY_PROTOCOL_VERSION))
    }

    pub fn preferred_runtime_machines(&self, provider: &str) -> &[String] {
        self.runtime_preferences.preferred(provider)
    }

    pub fn single_allowed_runtime_machine(&self, provider: &str) -> Option<&str> {
        self.runtime_restrictions.single_allowed(provider)
    }

    /// Vendor requests follow the same fail-closed policy as worker placement.
    pub fn vendor_request_allowed(&self, provider: &str, machine: &str) -> bool {
        self.runtime_restrictions
            .allows_vendor_request(provider, machine)
    }
}

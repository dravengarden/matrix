//! Host-owned runtime admission and automatic-placement preferences.

use super::Supervisor;
use crate::project_placement::{RuntimePreferences, RuntimeRestrictions};
use std::sync::Arc;

impl Supervisor {
    #[must_use]
    pub fn with_runtime_restrictions(mut self, restrictions: Arc<RuntimeRestrictions>) -> Self {
        self.runtime_restrictions = restrictions;
        self
    }

    #[must_use]
    pub fn with_runtime_preferences(mut self, preferences: Arc<RuntimePreferences>) -> Self {
        self.runtime_preferences = preferences;
        self
    }

    pub fn runtime_allowed(&self, provider: &str, machine: &str) -> bool {
        self.runtime_restrictions
            .allows_vendor_request(provider, machine)
    }

    /// Ordinary portable credentials replicate independently of placement.
    pub fn credential_delivery_allowed(&self, provider: &str, machine: &str) -> bool {
        !crate::project_placement::PINNED_VENDOR_PROVIDERS.contains(&provider)
            || self.runtime_allowed(provider, machine)
    }

    pub fn credential_apply_allowed(
        &self,
        provider: &str,
        machine: &str,
        protocol: Option<u16>,
    ) -> bool {
        self.credential_delivery_allowed(provider, machine)
            && (!crate::provider_account::MACHINE_PINNED_CUSTODY_PROVIDERS.contains(&provider)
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
        self.runtime_allowed(provider, machine)
    }
}

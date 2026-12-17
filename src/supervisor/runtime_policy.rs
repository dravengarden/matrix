//! Host-owned runtime admission, P10-B2 dual-guard orchestration, and
//! automatic-placement preferences.

use super::{AgentCommand, Supervisor};
use crate::admission::{
    CachedCapabilityGate, ControllerGateDecision, EgressVendor, P10_CAP_CREDENTIAL,
    P10_CAP_DELIVER, P10_CAP_LAUNCH, P10_SCOPE_GLOBAL, P10ControllerGateState,
    global_egress_tracker,
};
use crate::matrix_policy_floor::{Condition, EnforcementDenial};
use crate::project_placement::{
    Operation, PINNED_VENDOR_PROVIDERS, RuntimePreferences, RuntimeRestrictions, restriction_key,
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

    #[must_use]
    pub fn with_p10_gate(mut self, gate: Arc<P10ControllerGateState>) -> Self {
        self.p10_gate = gate;
        self
    }

    pub fn p10_gate(&self) -> &Arc<P10ControllerGateState> {
        &self.p10_gate
    }

    /// Hydrate all persisted `p10_admission_freezes` rows from the durable
    /// store into this Supervisor's gate state. Fails closed on error.
    pub async fn load_p10_freezes_from_store(
        &self,
        store: &crate::store::Store,
    ) -> anyhow::Result<()> {
        self.p10_gate.load_all_from_store(store).await
    }

    /// Refresh a capability's persisted P10 freeze/cutover state from the store.
    pub async fn sync_p10_gate_from_store(
        &self,
        store: &crate::store::Store,
        scopes: &[&str],
        capabilities: &[&str],
        capability_scope: &str,
        capability: &str,
    ) -> anyhow::Result<CachedCapabilityGate> {
        self.p10_gate
            .sync_from_store(store, scopes, capabilities, capability_scope, capability)
            .await
    }

    /// Evaluate legacy Guard A + canonical Guard B together with the P10
    /// capability gate (default-off unless explicitly activated or frozen).
    pub(crate) fn evaluate_p10_operation(
        &self,
        provider: &str,
        machine: &str,
        operation: Operation,
        capability: &str,
    ) -> ControllerGateDecision {
        let key = restriction_key(provider);
        let guard_a_ok = if PINNED_VENDOR_PROVIDERS.contains(&key)
            || EgressVendor::from_provider(provider) != EgressVendor::Ordinary
        {
            self.runtime_restrictions.pinned(provider, machine)
        } else {
            matches!(operation, Operation::Delivery | Operation::Apply)
                || self.runtime_restrictions.allows(provider, machine)
        };
        let legacy_allowed = self
            .runtime_restrictions
            .admit(provider, machine, operation);
        let guard_a = if guard_a_ok {
            Condition::Verified
        } else {
            Condition::Failed
        };
        let guard_b = if legacy_allowed {
            Condition::Verified
        } else if guard_a_ok {
            Condition::Failed
        } else {
            Condition::Unknown
        };
        let vendor = EgressVendor::from_provider(provider);
        let egress_cond = if vendor == EgressVendor::Ordinary {
            Some(Condition::Verified)
        } else {
            let tracker = global_egress_tracker();
            Some(tracker.egress_condition(
                machine,
                vendor,
                None,
                None,
                None,
                tracker.monotonic_secs(),
            ))
        };
        self.p10_gate.evaluate_and_record(
            P10_SCOPE_GLOBAL,
            capability,
            guard_a,
            guard_b,
            legacy_allowed,
            egress_cond,
        )
    }

    pub(super) fn check_p10_runtime_gate(
        &self,
        provider: &str,
        machine: &str,
        capability: &str,
    ) -> Result<(), String> {
        match self.evaluate_p10_operation(provider, machine, Operation::Runtime, capability) {
            ControllerGateDecision::DefaultOffAllow { .. }
            | ControllerGateDecision::ActiveAllow => Ok(()),
            ControllerGateDecision::Denied(EnforcementDenial::Frozen) => {
                Err(format!("P10 admission frozen for {capability}"))
            }
            ControllerGateDecision::Denied(EnforcementDenial::Floor(_)) => Err(format!(
                "Provider {provider} lacks fresh authenticated egress evidence on Machine {machine}"
            )),
            ControllerGateDecision::Denied(_) => Err(format!(
                "Provider {provider} is not permitted to run on Machine {machine}"
            )),
        }
    }

    pub(super) fn check_delivery_placement(&self, session_id: &str) -> Result<(), String> {
        let info = self
            .hub
            .session_info(session_id)
            .ok_or_else(|| format!("unknown session {session_id:?}"))?;
        self.check_p10_runtime_gate(&info.meta.provider, &info.meta.machine_id, P10_CAP_DELIVER)?;
        if !self.has_worker(session_id) {
            self.check_p10_runtime_gate(
                &info.meta.provider,
                &info.meta.machine_id,
                P10_CAP_LAUNCH,
            )?;
        }
        Ok(())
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
        self.evaluate_p10_operation(provider, machine, Operation::Runtime, P10_CAP_LAUNCH)
            .is_allowed()
    }

    /// A disconnected runtime can wait for new proof only if both host
    /// restrictions still select its exact enrollment. Never admits a launch.
    pub fn runtime_can_await_evidence(&self, provider: &str, machine: &str, key: &str) -> bool {
        self.runtime_restrictions
            .can_await_evidence(provider, machine, key)
    }

    /// Only live egress evidence is missing, under the policy this process
    /// loaded: a retry before it arrives cannot be admitted.
    pub fn runtime_evidence_pending(&self, provider: &str, machine: &str) -> bool {
        self.runtime_restrictions.policy_current()
            && self
                .runtime_restrictions
                .awaits_live_evidence(provider, machine)
    }

    /// The host replaced the placement policy this process loaded, which
    /// refuses every vendor runtime until the Controller restarts.
    pub fn placement_policy_replaced(&self, provider: &str, machine: &str) -> bool {
        self.runtime_restrictions.policy_replaced()
            && self
                .runtime_restrictions
                .awaits_live_evidence(provider, machine)
    }

    /// Ordinary portable credentials replicate independently of placement.
    pub fn credential_delivery_allowed(&self, provider: &str, machine: &str) -> bool {
        self.evaluate_p10_operation(provider, machine, Operation::Delivery, P10_CAP_CREDENTIAL)
            .is_allowed()
    }

    pub fn credential_apply_allowed(
        &self,
        provider: &str,
        machine: &str,
        protocol: Option<u16>,
    ) -> bool {
        self.evaluate_p10_operation(provider, machine, Operation::Apply, P10_CAP_CREDENTIAL)
            .is_allowed()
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
        self.evaluate_p10_operation(provider, machine, Operation::Request, P10_CAP_LAUNCH)
            .is_allowed()
    }
}

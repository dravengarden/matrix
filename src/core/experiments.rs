//! Hub-level immutable session experiment override cache and creation-time debug pin staging.

use super::Hub;

impl Hub {
    /// Cache resolved immutable experiment overrides for one session's worker launches.
    pub fn set_session_experiment_overrides(
        &self,
        session_id: &str,
        overrides: crate::runtime_wire::ExperimentExtensionOverrides,
    ) {
        self.inner
            .session_experiment_overrides
            .lock()
            .insert(session_id.to_owned(), overrides);
    }

    /// Derive `ExperimentExtensionOverrides` from durable assignment rows without
    /// mutating Hub state. Returns `None` when no active arm produces overrides.
    #[must_use]
    pub fn experiment_overrides_from_assignments(
        assignments: &[crate::store::experiments::SessionExperimentAssignmentRecord],
    ) -> Option<crate::runtime_wire::ExperimentExtensionOverrides> {
        Self::validated_experiment_overrides_from_assignments(assignments)
            .ok()
            .flatten()
    }

    /// Strictly validate and derive `ExperimentExtensionOverrides` from durable
    /// assignment rows. Fails closed on malformed JSON, incomplete or mismatched
    /// `matrix_mcp` `(surface_id, mcp_path)` targets, or missing/invalid
    /// `cowboy_mcp` profiles so Clear/recovery/migration never treat corrupt
    /// assigned rows as baseline-equivalent.
    pub fn validated_experiment_overrides_from_assignments(
        assignments: &[crate::store::experiments::SessionExperimentAssignmentRecord],
    ) -> Result<Option<crate::runtime_wire::ExperimentExtensionOverrides>, &'static str> {
        let mut out = crate::runtime_wire::ExperimentExtensionOverrides::default();
        let mut any = false;
        for row in assignments {
            if row.arm_id.is_none() {
                continue;
            }
            let target = serde_json::from_str::<serde_json::Value>(&row.resolved_target_json)
                .map_err(|_| "invalid_experiment_assignment_target")?;
            match row.layer {
                crate::store::experiments::ExperimentLayer::MatrixMcp => {
                    let sid = target
                        .get("surface_id")
                        .and_then(serde_json::Value::as_str)
                        .ok_or("invalid_experiment_surface_target")?;
                    let path = target
                        .get("mcp_path")
                        .and_then(serde_json::Value::as_str)
                        .ok_or("invalid_experiment_surface_target")?;
                    if crate::store::experiments::matrix_surface_to_path(sid).ok() != Some(path) {
                        return Err("invalid_experiment_surface_target");
                    }
                    out.memory_surface_id = Some(sid.to_owned());
                    out.memory_mcp_path = Some(path.to_owned());
                    any = true;
                }
                crate::store::experiments::ExperimentLayer::CowboyMcp => {
                    let profile = target
                        .get("cowboy_mcp_profile")
                        .and_then(serde_json::Value::as_str)
                        .filter(|p| crate::store::experiments::is_valid_cowboy_mcp_profile(p))
                        .ok_or("invalid_experiment_cowboy_mcp_target")?;
                    out.cowboy_mcp_profile = Some(profile.to_owned());
                    if let Some(digest) = target
                        .get("catalog_digest")
                        .and_then(serde_json::Value::as_str)
                    {
                        out.cowboy_mcp_catalog_digest = Some(digest.to_owned());
                    }
                    if let Some(min_ver) = target
                        .get("min_shim_version")
                        .and_then(serde_json::Value::as_str)
                    {
                        out.cowboy_mcp_min_shim_version = Some(min_ver.to_owned());
                    }
                    any = true;
                }
                _ => {}
            }
        }
        Ok(any.then_some(out))
    }

    /// Derive and cache `ExperimentExtensionOverrides` from durable assignment rows.
    pub fn apply_session_experiment_assignments(
        &self,
        session_id: &str,
        assignments: &[crate::store::experiments::SessionExperimentAssignmentRecord],
    ) {
        if let Some(overrides) = Self::experiment_overrides_from_assignments(assignments) {
            self.set_session_experiment_overrides(session_id, overrides);
        }
    }

    #[must_use]
    pub fn session_experiment_overrides(
        &self,
        session_id: &str,
    ) -> Option<crate::runtime_wire::ExperimentExtensionOverrides> {
        self.inner
            .session_experiment_overrides
            .lock()
            .get(session_id)
            .cloned()
    }

    /// Stage a creation-time experiment debug pin for a freshly reserved `session_id`.
    pub fn stage_experiment_debug_pin(
        &self,
        session_id: &str,
        pin: crate::store::experiments::DebugPinRequest,
    ) {
        self.inner
            .experiment_debug_pins
            .lock()
            .insert(session_id.to_owned(), pin);
    }

    /// Consume a staged creation-time experiment debug pin during durable session registration.
    #[must_use]
    pub fn take_experiment_debug_pin(
        &self,
        session_id: &str,
    ) -> Option<crate::store::experiments::DebugPinRequest> {
        self.inner.experiment_debug_pins.lock().remove(session_id)
    }

    /// Clear any unconsumed debug pin if session creation failed before registration.
    #[must_use]
    pub fn has_experiment_debug_pin(&self, session_id: &str) -> bool {
        let pins = self.inner.experiment_debug_pins.lock();
        pins.contains_key(session_id)
    }

    pub fn clear_experiment_debug_pin(&self, session_id: &str) {
        self.inner.experiment_debug_pins.lock().remove(session_id);
    }
}

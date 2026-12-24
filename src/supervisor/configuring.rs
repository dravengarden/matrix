//! Options of the agent that Matrix itself applies when the worker starts.
use super::{Status, Supervisor, session_configuration};
use crate::managed_config::{self, ManagedConfigEffect};

const NEEDS_IDLE: &str = "wait for the current turn to finish before changing this managed setting";
const WAITS: &str =
    "The setting is saved. A turn runs now, so it counts from the next start of the agent.";

impl Supervisor {
    /// Apply a Matrix-managed configuration effect selected by the session's
    /// signed Provider behavior. Managed settings change process startup rather
    /// than ACP state, so recycle only this idle worker while preserving both
    /// session ids, that of Matrix and that of the agent. Returns `false` when
    /// the option is ordinary adapter-owned protocol data.
    pub fn set_managed_config_option(
        &self,
        session_id: &str,
        config_id: &str,
        value: serde_json::Value,
    ) -> Result<bool, String> {
        self.set_managed_config_option_for_caller(session_id, config_id, value, true, None)
    }

    /// `replaced` are the options before this change, if it is stored already.
    pub fn set_managed_config_option_for_caller(
        &self,
        session_id: &str,
        config_id: &str,
        value: serde_json::Value,
        owner_authorized: bool,
        replaced: Option<&serde_json::Value>,
    ) -> Result<bool, String> {
        let _lifecycle = self.lifecycle.lock();
        let meta = self
            .hub
            .session_row(session_id)
            .ok_or_else(|| format!("unknown session {session_id:?}"))?;
        let configuration = session_configuration(&meta);
        let Some(effect) = managed_config::effect_for_id(&configuration, config_id) else {
            return Ok(false);
        };
        let deferred = self.defer_configuration(session_id);
        let runs = !deferred && self.runs_a_turn(session_id, meta.status);
        if runs && replaced.is_none() {
            return Err(NEEDS_IDLE.to_owned());
        }
        let preferences = (replaced.cloned())
            .or_else(|| self.hub.config_preferences(session_id))
            .unwrap_or_else(|| serde_json::json!({}));
        let mut unchanged =
            managed_config::change_is_unchanged(effect, &configuration, &preferences, &value)?;
        // An adopted live worker launched under an older default can still run
        // with `auto` (or unknown) while the Controller fallback reports Off.
        // Force a recycle whenever the live worker does not match the target.
        if !deferred
            && effect == ManagedConfigEffect::CacheProtectionV1
            && let Some(applied) = self.applied_cache_protection(session_id)
            && applied != value.as_bool()
        {
            unchanged = false;
        }
        self.hub.set_owner_config_preference(
            session_id,
            config_id.to_owned(),
            value,
            owner_authorized,
        )?;
        // A dormant session's next launch reads the new preference.
        if unchanged || deferred {
            return Ok(true);
        }
        if runs {
            return Err(WAITS.to_owned());
        }
        self.resolve_and_persist_cwd(session_id)?;
        self.recycle_session_inner(session_id)?;
        Ok(true)
    }

    /// Whether this choice could be applied now, before anybody stores it.
    /// True: the worker has to start again for it.
    ///
    /// # Errors
    /// Why not, for a person.
    pub fn check_managed_config_option(
        &self,
        session_id: &str,
        config_id: &str,
        value: &serde_json::Value,
    ) -> Result<bool, String> {
        let meta = self
            .hub
            .session_row(session_id)
            .ok_or_else(|| format!("unknown session {session_id:?}"))?;
        let configuration = session_configuration(&meta);
        let Some(effect) = managed_config::effect_for_id(&configuration, config_id) else {
            return Ok(false);
        };
        let deferred = self.defer_configuration(session_id);
        if !deferred && self.runs_a_turn(session_id, meta.status) {
            return Err(NEEDS_IDLE.to_owned());
        }
        let preferences = self.hub.config_preferences(session_id).unwrap_or_default();
        managed_config::change_is_unchanged(effect, &configuration, &preferences, value)?;
        Ok(!deferred)
    }

    fn runs_a_turn(&self, session_id: &str, status: Status) -> bool {
        matches!(status, Status::Busy | Status::Starting)
            || self.hub.session_has_in_flight_prompt(session_id)
    }
}

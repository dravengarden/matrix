//! Title and options of a session that belongs to an actor (Stage 7 of
//! `chg-n24pzc-hub-sunset`). The Hub's row has a copy of both, which follows
//! what the actor commits. The main Store hears nothing of it.
use super::*;
use crate::matrix_session_rules::session::{Settings, corrections};

/// Shown when another choice for the same option came in between.
const REPLACED: &str = "This setting was changed again at the same time. The later change counts.";

/// Show what changed between two views. A correction by the worker is in the
/// row before its actor has it, so a view without news leaves the row alone.
/// Whether the clients must hear of a new title.
pub(super) fn project(s: &mut Session, before: Option<&Settings>, now: &Settings) -> bool {
    if before.and_then(|b| b.preferences.as_ref()) != now.preferences.as_ref()
        && let Some(preferences) = &now.preferences
    {
        s.config_preferences.clone_from(preferences);
    }
    if before.and_then(|b| b.title.as_ref()) != now.title.as_ref()
        && let Some(title) = &now.title
        && s.meta.title != *title
    {
        s.meta.title.clone_from(title);
        return true;
    }
    false
}

impl Hub {
    /// The context goes, and the turn with it. An actor hears that it is over.
    pub(in crate::core) fn discard_flight(&self, session_id: &str, s: &mut Session) {
        let ran = s.in_flight;
        Self::settle_flight(s, flight::Command::ContextDiscarded);
        if ran && !s.in_flight {
            self.tell_actor_over(session_id, s.in_flight_epoch);
        }
    }

    /// Those that are set, by what follows the prefix.
    #[must_use]
    pub fn settings_with_prefix(&self, prefix: &str) -> Vec<(String, serde_json::Value)> {
        let settings = self.inner.settings.lock();
        let set = settings.iter().filter(|(_, value)| !value.is_null());
        let named = set.filter_map(|(key, value)| Some((key.strip_prefix(prefix)?, value)));
        named
            .map(|(id, value)| (id.to_owned(), value.clone()))
            .collect()
    }

    /// Give a new title to the actor, if the session has one. With `only`, just
    /// while that is still the title.
    pub(in crate::core) fn actor_renames(
        &self,
        session_id: &str,
        title: &str,
        only: Option<String>,
    ) -> bool {
        let has = self.is_actor_session(session_id);
        if has {
            let title = title.to_owned();
            self.tell_actor(session_id, Command::Rename { title, only });
        }
        has
    }

    /// The worker no longer offers what was chosen. False: the Hub keeps the
    /// options of this session itself.
    pub(in crate::core) fn actor_corrects(
        &self,
        session_id: &str,
        before: &serde_json::Value,
        after: &serde_json::Value,
    ) -> bool {
        let has = self.is_actor_session(session_id);
        if has {
            let corrections = corrections(before, after);
            self.tell_actor(session_id, Command::Corrected { corrections });
        }
        has
    }

    /// Whether the actor of this session, if it has one, stored the choice that
    /// the Hub is about to show.
    pub(in crate::core) fn actor_chose(
        &self,
        s: &Session,
        config_id: &str,
        value: &serde_json::Value,
    ) -> Result<bool, String> {
        if !self.is_actor_session(&s.meta.id) {
            return Ok(false);
        }
        if s.config_preferences.get(config_id) == Some(value) {
            return Ok(true);
        }
        Err(REPLACED.to_owned())
    }

    /// Tell the clients that a rename with this ID is stored.
    pub fn confirm_rename(&self, id: String) {
        self.sync_first_seen("title", &id);
        self.republish_linearized_sync("title", id);
    }
}

#[cfg(test)]
#[path = "hub_actor_settings_tests.rs"]
mod tests;

//! What a preference write does, whatever stores the preferences. The SQL
//! transaction and the owner's actor both decide here.
use super::{
    DELEGATION_SCOPE, DOC_TRANSLATION_SCOPE, PreferenceChange, PreferenceResult, Preferences,
    SKILLS_SCOPE, defaults, person_only_scope, portable, skills, valid,
};
use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

/// Who asks, as far as the rules need it. The proof itself is checked by the
/// caller, which also consumes it.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // Independent facts of one request.
#[serde(deny_unknown_fields)]
pub struct Authority {
    /// An agent asks, not a person.
    pub agent: bool,
    /// The write carries a reviewed plan.
    pub commit: bool,
    /// That plan carries a confirmation of the person.
    pub confirmed: bool,
    /// The confirmation covers exactly this one change.
    pub card: bool,
    /// Configuration changes are recorded for Portolan.
    pub capture: bool,
}

#[derive(Debug, PartialEq)]
pub enum Decided {
    /// Store `next`. A `privileged` change consumes the confirmation.
    Store { next: Preferences, privileged: bool },
    /// Store nothing.
    Answer(PreferenceResult),
}

/// A proof can confirm a permitted widening, never supply missing authority.
fn check_authority(
    current: &Preferences,
    change: &PreferenceChange,
    authority: Authority,
) -> Result<bool, &'static str> {
    let scope = change.scope.as_str();
    let execution = matches!(
        scope,
        "context_rollover" | SKILLS_SCOPE | DOC_TRANSLATION_SCOPE
    );
    let privileged =
        (execution || scope == "trash") && !portable::narrowing(current, &change.changes);
    if privileged && (authority.agent || !authority.confirmed) {
        return Err("step_up_required");
    }
    if authority.agent && person_only_scope(scope) {
        return Err("owner_only_preference");
    }
    if authority.card {
        if !privileged {
            return Err("step_up_not_applicable");
        }
    } else if authority.commit {
        if !authority.capture || !(execution || matches!(scope, "about" | "trash")) {
            return Err("blueprint_unavailable");
        }
        if execution && portable::blueprint_limits(current, &change.changes).is_none() {
            return Err("unresolved_preference_authority");
        }
    }
    Ok(privileged)
}

/// Decide a new operation on the document `stored`. The caller has already
/// looked for a receipt and holds the owner's write lock.
///
/// # Errors
/// When the stored document cannot be read. Nothing may be written then.
pub fn decide(
    stored: Option<&str>,
    change: &PreferenceChange,
    authority: Authority,
) -> Result<Decided> {
    let refuse = |code| Ok(Decided::Answer(PreferenceResult::Invalid(code)));
    if change.scope == DELEGATION_SCOPE {
        return refuse("operation_retired");
    }
    if !valid(change) {
        return refuse("invalid_preferences");
    }
    let mut next: Preferences = match stored {
        Some(value) => serde_json::from_str(value)?,
        None => defaults(&change.scope).context("a valid scope has defaults")?,
    };
    if change.scope == SKILLS_SCOPE && skills::SkillsPreferences::decode(&next).is_err() {
        return refuse("preferences_unavailable");
    }
    if next.revision != change.expected_revision {
        return Ok(Decided::Answer(PreferenceResult::Conflict(next)));
    }
    let privileged = match check_authority(&next, change, authority) {
        Ok(privileged) => privileged,
        Err(code) => return refuse(code),
    };
    if change.scope == SKILLS_SCOPE {
        match skills::patch(&next, &change.changes) {
            Ok(values) => next.values = values,
            Err(code) => return refuse(code),
        }
    } else if change.scope == crate::superagent::SCOPE {
        match crate::superagent::Settings::patch_value(
            &next.values["configuration"],
            &change.changes,
        ) {
            Ok(configuration) => {
                next.values["configuration"] = serde_json::to_value(configuration)?;
            }
            Err(code) => return refuse(code),
        }
    } else {
        let fields = change
            .changes
            .as_object()
            .context("a valid change is an object")?;
        for (key, value) in fields {
            next.values[key] = value.clone();
        }
    }
    next.revision += 1;
    Ok(Decided::Store { next, privileged })
}

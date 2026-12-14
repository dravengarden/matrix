use super::registry::{Authority, Bucket, ConfigSurface};
use std::collections::{BTreeMap, BTreeSet};
/// Fully resolved choices, including inherited choices and dependencies.
/// Missing dimensions are unknown, never an implicit unlimited allowance.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Effects {
    pub choices: BTreeSet<String>,
    pub limits: BTreeMap<String, u64>,
}
impl Effects {
    pub(super) fn within(&self, other: &Self) -> bool {
        self.choices.is_subset(&other.choices)
            && self.limits.len() == other.limits.len()
            && self
                .limits
                .iter()
                .all(|(k, v)| other.limits.get(k).is_some_and(|max| v <= max))
    }
}
#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    Deny,
    Allowed,
    RequireHumanStepUp,
}
pub fn decide(
    surface: &ConfigSurface,
    writer_authorized: bool,
    effects: Option<(&Effects, &Effects, [&Effects; 3])>,
) -> Decision {
    use Decision::*;
    if !writer_authorized
        || surface.bucket != Bucket::B
        || surface.authority == Authority::Sovereign
    {
        return Deny;
    }
    if surface.authority == Authority::Neutral {
        return Allowed;
    }
    let Some((before, after, bounds)) = effects else {
        return Deny;
    };
    if !bounds.iter().all(|bound| after.within(bound)) {
        Deny
    } else if after.within(before) {
        Allowed
    } else {
        RequireHumanStepUp
    }
}

//! Metadata never includes the Skill body or grants its requirements.
use super::policy_profiles::Names;
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Skill {
    pub catalog_id: String,
    pub summary: String,
    pub triggers: Names,
    pub runtimes: Names,
    pub agents: Option<Names>,
    pub requires: Names,
}
impl Skill {
    pub fn compatible(&self, runtime: &str, agent: &str, capabilities: &Names) -> bool {
        self.runtimes.contains(runtime)
            && self.agents.as_ref().is_none_or(|a| a.contains(agent))
            && self.requires.is_subset(capabilities)
    }
}

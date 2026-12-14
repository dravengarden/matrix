//! Placement and signed selection only. Credentials and endpoints stay in custody.
use super::policy_profiles::{EffectivePolicy, Names};
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    Runtime,
    Workspace,
    AuthorizedEndpoint,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    Stdio,
    Http,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Server {
    pub name: String,
    pub transport: Transport,
    pub placement: Placement,
    pub tools: Names,
    pub sources: Names,
}
impl Server {
    pub fn supported(&self) -> bool {
        matches!(
            (self.transport, self.placement),
            (Transport::Stdio, Placement::Runtime | Placement::Workspace)
                | (Transport::Http, Placement::AuthorizedEndpoint)
        )
    }
    pub fn admission(
        &self,
        signed: &Self,
        granted: bool,
        reachable: bool,
    ) -> Option<EffectivePolicy> {
        (granted
            && reachable
            && self.supported()
            && self.name == signed.name
            && self.transport == signed.transport
            && self.placement == signed.placement
            && !self.tools.is_empty()
            && self.tools.is_subset(&signed.tools)
            && self.sources.is_subset(&signed.sources))
        .then(|| EffectivePolicy {
            tools: Some(self.tools.clone()),
            sources: Some(self.sources.clone()),
            ..Default::default()
        })
    }
}

//! Signed MCP capabilities are scoped to a single name and generation.
//! Two servers using the same tool or source name never share authority.
use super::{EffectivePolicy, Floor, Input, Refusal, snapshot::Snapshot};
use crate::mcp_binding::{Binding, valid_epoch, validate_bindings};

impl Floor {
    pub fn signed(epoch: String, mut bindings: Vec<Binding>) -> Result<Self, Refusal> {
        if !valid_epoch(&epoch) || validate_bindings(&bindings).is_err() {
            return Err(Refusal::InvalidInput);
        }
        bindings.sort_by(|a, b| a.name.cmp(&b.name));
        for binding in &mut bindings {
            binding.tools.sort();
            binding.sources.sort();
        }
        Ok(Self {
            kind: Input::Signed,
            id: epoch,
            revision: 1,
            policy: EffectivePolicy {
                mcp: Some(bindings),
                ..Default::default()
            },
        })
    }
}
impl EffectivePolicy {
    pub(super) fn restrict_signed(&mut self, rhs: &Self) {
        if let Some(right) = &rhs.mcp {
            if let Some(left) = &mut self.mcp {
                left.retain_mut(|b| {
                    let Some(other) = right
                        .iter()
                        .find(|r| r.name == b.name && r.server == b.server)
                    else {
                        return false;
                    };
                    b.tools.retain(|t| other.tools.contains(t));
                    b.sources.retain(|s| other.sources.contains(s));
                    !b.tools.is_empty()
                });
            } else {
                self.mcp = Some(right.clone());
            }
        }
    }
    pub fn admits_binding(&self, binding: &Binding, method: Option<&str>) -> bool {
        binding.validate().is_ok()
            && self.mcp.as_ref().is_some_and(|allowed| {
                allowed.iter().any(|b| {
                    binding.name == b.name
                        && binding.server == b.server
                        && binding.tools.iter().all(|t| b.tools.contains(t))
                        && binding.sources.iter().all(|s| b.sources.contains(s))
                })
            })
            && self
                .sources
                .as_ref()
                .is_none_or(|sources| binding.sources.iter().all(|s| sources.contains(s)))
            && method.is_none_or(|m| {
                !self.denials.contains(m)
                    && self
                        .methods
                        .as_ref()
                        .is_none_or(|methods| methods.contains(m))
            })
    }
}
impl Snapshot {
    /// Version one was mandatory. Version two marks an optional directory
    /// suggestion. An explicit Agent binding always takes precedence.
    pub fn required_mcp(&self) -> bool {
        self.input_revision(Input::Signed) != Some(2) || self.pins.iter().any(|p| p.epoch.is_some())
    }
    pub fn signed_epoch(&self) -> Option<&str> {
        self.inputs
            .iter()
            .find(|f| f.kind == Input::Signed)
            .map(|f| f.id.as_str())
    }
}

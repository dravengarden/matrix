//! Which resources a revision of an agent is bound to, and what a session may
//! take from them. Nothing here reads or writes, so that every place that
//! keeps these rows decides alike.
use super::{
    EffectivePolicy, Floor, Input,
    fence::authorize_server,
    pins::Bound,
    registry::{Resource, Selection, matches_projection, projection},
    snapshot::Pin,
};
use crate::store::{reader_floor::AgentRevision, skills::Skill};
use anyhow::{Context as _, Result, ensure};
use std::collections::BTreeSet;

/// Whether a person or an agent may append this as the next revision.
pub fn appendable(
    owner: &str,
    resource: &Resource,
    expected: Option<(&str, i64)>,
    archive: bool,
) -> Result<()> {
    ensure!(
        !owner.is_empty()
            && expected
                .is_none_or(|(id, n)| n > 0 && id.starts_with(&format!("{}-", resource.table().1)))
            && (!archive || expected.is_some()),
        "invalid_resource"
    );
    match resource {
        Resource::Profile(p) => ensure!(
            p.sandboxes.as_ref().is_none_or(|s| !s.is_empty()),
            "invalid_profile"
        ),
        Resource::Skill(s) => ensure!(
            !s.runtimes.is_empty() && !s.catalog_id.is_empty(),
            "invalid_skill"
        ),
        Resource::Mcp(m) => ensure!(
            m.supported() && !m.tools.is_empty() && !m.name.is_empty(),
            "invalid_mcp"
        ),
        _ => anyhow::bail!("unresolved_resource"),
    }
    Ok(())
}

pub fn table_of(pin: &Selection) -> Result<&'static str> {
    Ok(match pin.id.split_once('-').map(|p| p.0) {
        Some("pol") => "policy_profiles",
        Some("skl") => "skills",
        Some("mcp") => "mcp_servers",
        _ => anyhow::bail!("invalid_resource"),
    })
}

/// A set of pins for the next revision of an agent, one after the other.
/// Together they allow exactly what the definition `d` of it says.
pub struct Adoption<'a> {
    previous: &'a [Bound],
    legacy: EffectivePolicy,
    remaining: Vec<Resource>,
    combined: EffectivePolicy,
    skills: Vec<Skill>,
}

impl<'a> Adoption<'a> {
    pub fn new(d: &AgentRevision, previous: &'a [Bound]) -> Result<Self> {
        let mut remaining = projection(d);
        let Resource::Profile(legacy) = remaining.remove(0) else {
            anyhow::bail!("missing_profile")
        };
        Ok(Self {
            previous,
            legacy,
            remaining,
            combined: EffectivePolicy::default(),
            skills: Vec::new(),
        })
    }

    /// A pin that stays may name an old or archived revision.
    pub fn keeps(&self, pin: &Selection) -> bool {
        self.previous.iter().any(|b| b.selection == *pin)
    }

    /// `approval` asks for the confirmation that a wider pin needs.
    pub fn add(
        &mut self,
        pin: &Selection,
        payload: String,
        digest: String,
        approval: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let (version, resource): (u8, Resource) = serde_json::from_str(&payload)?;
        ensure!(
            version == 1
                && resource.table().0 == table_of(pin)?
                && resource.payload()? == (digest, payload),
            "invalid_resource"
        );
        if let Resource::Profile(mut policy) = resource {
            if let Some(limits) = &pin.constraints {
                policy.restrict(limits);
            }
            self.combined.restrict(&policy);
            return Ok(());
        }
        if let Resource::Skill(skill) = &resource {
            self.skills.push(skill.clone());
        }
        let identity = resource.identity();
        let old = self
            .previous
            .iter()
            .find(|b| b.definition.identity() == identity);
        if !old.is_some_and(|b| b.allows(&resource, pin)) {
            approval()?;
        }
        let limits = pin.constraints.as_ref();
        let index = self
            .remaining
            .iter()
            .position(|wanted| matches_projection(wanted, resource.clone(), limits))
            .context("rollback_mismatch")?;
        self.remaining.swap_remove(index);
        Ok(())
    }

    pub fn finish(self, d: &AgentRevision, agent: &str) -> Result<()> {
        let mut admitted = self.combined.clone();
        admitted.restrict(&self.legacy);
        ensure!(
            self.skills
                .iter()
                .all(|skill| skill.compatible(&d.runtime, agent, &admitted)),
            "incompatible_skill"
        );
        ensure!(
            self.remaining.is_empty() && self.combined.rollback_parity(&self.legacy).is_ok(),
            "rollback_mismatch"
        );
        Ok(())
    }
}

/// The last revision `old` has a pin for each of its Skills and servers.
pub fn complete(old: &AgentRevision, pins: &[Bound]) -> Result<()> {
    let named = pins.iter().filter(|b| b.definition.identity().is_some());
    ensure!(
        named.count() == old.skills.len() + old.mcp_bindings.len(),
        "missing_resource"
    );
    Ok(())
}

/// An edit leaves a profile alone that others use, or that has moved on.
pub fn keeps_profile(old: &AgentRevision, d: &AgentRevision) -> Result<()> {
    ensure!(
        old.tool_ceiling() == d.tool_ceiling()
            && old.concurrency == d.concurrency
            && old.budgets == d.budgets,
        "explicit_profile_adoption_required"
    );
    Ok(())
}

/// The pin of the last revision that an edit takes over for `resource`.
pub fn kept<'a>(
    resource: &Resource,
    previous: &'a [Bound],
    d: &AgentRevision,
    agent: &str,
) -> Result<Option<&'a Selection>> {
    let Some(identity) = resource.identity() else {
        return Ok(None);
    };
    let Some(old) = previous
        .iter()
        .find(|b| b.definition.identity() == Some(identity))
    else {
        return Ok(None);
    };
    if let Resource::Skill(skill) = &old.definition {
        let ceiling = EffectivePolicy {
            tools: d.tool_ceiling(),
            ..Default::default()
        };
        ensure!(
            skill.compatible(&d.runtime, agent, &ceiling),
            "incompatible_skill"
        );
    }
    Ok(Some(&old.selection))
}

/// One bound resource of the revision a session starts from.
#[derive(sqlx::FromRow)]
pub struct Row {
    pub resource_id: String,
    pub resource_revision: i64,
    pub payload: String,
    pub digest: String,
    pub constraints: Option<String>,
    /// Its newest revision is archived.
    pub archived: bool,
}

/// The pins of a session, and its inputs narrowed by them.
pub struct Admission<'a> {
    agent: &'a str,
    definition: AgentRevision,
    maximum: EffectivePolicy,
    pub colocated: bool,
    pub inputs: Vec<Floor>,
    pins: BTreeSet<Pin>,
}

impl<'a> Admission<'a> {
    pub fn new(agent: &'a str, definition: AgentRevision, inputs: &[Floor]) -> Result<Self> {
        let maximum = EffectivePolicy::resolve(inputs)
            .map_err(|reason| anyhow::anyhow!("policy denied {reason:?}"))?;
        let machine = |kind| inputs.iter().find(|f| f.kind == kind);
        let colocated = machine(Input::RuntimeMachine)
            .zip(machine(Input::WorkspaceMachine))
            .is_some_and(|(a, b)| a.id == b.id);
        Ok(Self {
            agent,
            definition,
            maximum,
            colocated,
            inputs: inputs.to_vec(),
            pins: BTreeSet::new(),
        })
    }

    pub fn bind(&mut self, row: Row) -> Result<()> {
        ensure!(
            !row.archived && crate::digest::hex_sha256(row.payload.as_bytes()) == row.digest,
            "unavailable policy resource"
        );
        let (schema, resource): (u8, Resource) = serde_json::from_str(&row.payload)?;
        ensure!(schema == 1, "unsupported policy resource");
        let mut epoch = None;
        match resource {
            Resource::Profile(mut policy) => {
                if let Some(limits) = &row.constraints {
                    policy.restrict(&serde_json::from_str(limits)?);
                }
                ensure!(
                    self.inputs.iter().any(|f| f.kind == Input::Profile
                        && f.id == row.resource_id
                        && f.revision == row.resource_revision.cast_unsigned()
                        && f.policy == policy),
                    "missing policy input"
                );
            }
            Resource::Skill(skill) => ensure!(
                row.constraints.is_none()
                    && skill.compatible(&self.definition.runtime, self.agent, &self.maximum)
                    && self.definition.skills.iter().any(|name| {
                        crate::store::preferences::skills::catalog::get(name)
                            .is_some_and(|entry| entry.id == skill.catalog_id)
                    }),
                "incompatible skill"
            ),
            Resource::CatalogRef(_) => anyhow::bail!("unresolved skill"),
            resource => {
                let signed = self
                    .inputs
                    .iter_mut()
                    .find(|f| f.kind == Input::Signed)
                    .context("missing MCP grant")?;
                let limits = row
                    .constraints
                    .as_deref()
                    .map(serde_json::from_str)
                    .transpose()?;
                epoch = Some(authorize_server(
                    &resource,
                    &self.definition,
                    signed,
                    self.colocated,
                    limits,
                )?);
            }
        }
        self.pins.insert(Pin {
            id: row.resource_id,
            revision: row.resource_revision,
            epoch,
        });
        Ok(())
    }

    pub fn finish(self) -> Result<(BTreeSet<Pin>, Vec<Floor>)> {
        let Self {
            definition,
            inputs,
            pins,
            ..
        } = self;
        let profiles = inputs.iter().filter(|f| f.kind == Input::Profile).count();
        ensure!(
            pins.len() == definition.skills.len() + definition.mcp_bindings.len() + profiles,
            "missing resource set"
        );
        let admitted = EffectivePolicy::resolve(&inputs)
            .map_err(|reason| anyhow::anyhow!("policy denied {reason:?}"))?;
        if let Some(signed) = inputs.iter().find(|f| f.kind == Input::Signed) {
            ensure!(
                signed
                    .policy
                    .mcp
                    .iter()
                    .flatten()
                    .all(|b| admitted.admits_binding(b, None)),
                "signed selection exceeds policy"
            );
        }
        Ok((pins, inputs))
    }
}

/// The pins of `set` that the agent did not have.
pub fn added<'a>(previous: &[Bound], set: &'a [Selection]) -> Vec<&'a Selection> {
    set.iter()
        .filter(|p| !p.id.starts_with("pol-") && !previous.iter().any(|b| b.selection == **p))
        .collect()
}

/// Name the added resources in the definition too. The writer reads each head
/// again. An omitted existing pin still fails parity.
pub fn name_added(d: &mut AgentRevision, added: &[&Selection], heads: &[Bound]) -> Result<()> {
    use crate::store::preferences::skills::catalog;
    for pin in added {
        let head = heads
            .iter()
            .find(|b| b.selection.id == pin.id && b.selection.revision == pin.revision)
            .context("resource_conflict")?;
        match &head.definition {
            Resource::Skill(skill) => {
                ensure!(catalog::by_id(&skill.catalog_id).is_some(), "unknown_skill");
                if !d
                    .skills
                    .iter()
                    .any(|id| catalog::get(id).is_some_and(|entry| entry.id == skill.catalog_id))
                {
                    d.skills.push(skill.catalog_id.clone());
                }
            }
            Resource::Mcp(server) => {
                if !d.mcp_bindings.contains(&server.name) {
                    d.mcp_bindings.push(server.name.clone());
                }
            }
            _ => anyhow::bail!("invalid_resource"),
        }
    }
    Ok(())
}

/// Replace the pinned profile by `profile`. Its limits stay with it.
pub fn with_profile(set: &mut [Selection], profile: Selection) -> Result<()> {
    let sole = set.iter().filter(|p| p.id.starts_with("pol-")).count() == 1;
    let selected = set
        .iter_mut()
        .find(|p| p.id == profile.id || sole && p.id.starts_with("pol-"))
        .context("profile_missing")?;
    ensure!(
        profile.id.starts_with("pol-")
            && (profile.id != selected.id || profile.revision > selected.revision)
            && profile
                .constraints
                .as_ref()
                .is_none_or(|c| Some(c) == selected.constraints.as_ref()),
        "resource_conflict"
    );
    selected.id = profile.id;
    selected.revision = profile.revision;
    Ok(())
}

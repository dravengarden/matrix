//! What a change of an agent or a route may do. Nothing here reads or writes,
//! so that every place that keeps these rows decides alike.
use super::{AgentChange, stable};
use crate::store::{
    policy_profiles::{EffectivePolicy, registry::Selection},
    provider_accounts,
    reader_floor::{Agent, AgentRevision, Route, RouteOverlay},
};
use anyhow::{Context as _, Result, ensure};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub fn validate_name(owner: &str, name: &str) -> Result<()> {
    ensure!(
        !owner.is_empty()
            && provider_accounts::label_valid(name)
            && name.trim() == name
            && !name.contains('@'),
        "invalid_agent_name"
    );
    Ok(())
}

pub fn next_revision(edit: Option<(i64, bool)>) -> Result<i64> {
    let revision = edit
        .map_or(0, |e| e.0)
        .checked_add(1)
        .context("revision exhausted")?;
    ensure!(revision < 4_503_599_627_370_496, "revision exhausted");
    Ok(revision)
}

/// The text of a revision. A binding to a Skill or a server marks it, and an
/// edit keeps the mark.
pub fn revision_payload(
    definition: &AgentRevision,
    guarded: bool,
    selections: Option<&[Selection]>,
) -> Result<String> {
    let mut persisted = definition.clone();
    if guarded || selections.is_some_and(|pins| pins.iter().any(|p| !p.id.starts_with("pol-"))) {
        persisted.required_policy_schema = Some(1);
    }
    Ok(serde_json::to_string(&persisted)?)
}

/// An edit keeps the runtime and the account. Tells if `prior` is marked.
pub fn keeps_identity(prior: &AgentRevision, next: &AgentRevision) -> Result<bool> {
    ensure!(
        prior.runtime == next.runtime && prior.account_id == next.account_id,
        "agent_identity_fixed"
    );
    Ok(prior.required_policy_schema.is_some())
}

/// Name and definition after a Blueprint. It can remove tools and Skills or
/// rename the head. No mutable credential, placement or role binding is copied.
pub fn planned(current: Agent, change: &AgentChange<'_>) -> Result<(String, AgentRevision)> {
    ensure!(
        !current.archived && current.current_revision == change.expected,
        "agent_conflict"
    );
    let mut next = current.definition;
    if next.model != change.defaults.model || next.effort != change.defaults.effort {
        ensure!(
            change.session.is_none()
                && change.commit.confirmation.is_some()
                && stable::configuration(&next) == stable::configuration(change.defaults),
            "fresh_cardea_step_up_required"
        );
        next = change.defaults.clone();
    }
    let mut name = current.name;
    let fields = change.fields.as_object().context("invalid agent fields")?;
    for (key, value) in fields {
        match key.as_str() {
            "delete" if value == true && fields.len() == 1 && change.session.is_none() => {}
            "name" => name = value.as_str().context("invalid name")?.into(),
            "model" if value == &next.model => {}
            "effort" if value == &next.effort => {}
            "tools" | "skills" => {
                let list = if key == "tools" {
                    &mut next.tools
                } else {
                    &mut next.skills
                };
                let after: Vec<String> = serde_json::from_value(value.clone())?;
                ensure!(after.iter().all(|v| list.contains(v)), "agent widening");
                *list = after;
            }
            _ => anyhow::bail!("unresolved agent effect"),
        }
    }
    Ok((name, next))
}

/// The definition says what the adopted profiles allow together.
pub fn adopted(definition: &mut AgentRevision, profiles: &EffectivePolicy) -> Result<()> {
    let concurrency = profiles.concurrency.context("rollback_mismatch")?;
    ensure!(
        concurrency > 0 && concurrency <= definition.concurrency,
        "profile_widening"
    );
    definition.concurrency = concurrency;
    if definition.tools.is_empty() && profiles.tools.as_ref().is_some_and(BTreeSet::is_empty) {
        definition.explicit_empty_tools = true;
    }
    Ok(())
}

/// An archived agent is the default of no folder, in the trash or not.
pub fn no_folder_uses<'a>(id: &str, defaults: impl Iterator<Item = &'a String>) -> Result<()> {
    for raw in defaults {
        ensure!(
            serde_json::from_str::<Value>(raw)?["default_agent_id"] != id,
            "agent_in_use"
        );
    }
    Ok(())
}

pub fn no_route_uses<'a>(id: &str, members: impl Iterator<Item = &'a String>) -> Result<()> {
    for raw in members {
        ensure!(
            !serde_json::from_str::<Vec<String>>(raw)?
                .iter()
                .any(|s| s == id),
            "agent_in_use"
        );
    }
    Ok(())
}

/// The slug for `d`. `base` and `kind` come from its account, and `access`
/// gives the kind of another agent's account.
pub fn free_slug(
    rows: &[(String, Agent)],
    id: Option<&str>,
    d: &AgentRevision,
    (base, kind): (&str, &str),
    mut access: impl FnMut(&str) -> Result<String>,
) -> Result<String> {
    let mut slug = base.to_owned();
    for (key, a) in rows {
        if Some(key.as_str()) == id {
            continue;
        }
        let other = &a.definition;
        // An existing legacy head may be chosen as the canonical default.
        // New heads and replacements can never add a model-only sibling.
        if !a.archived
            && (id.is_none() || a.slug.is_some())
            && stable::configuration(d) == stable::configuration(other)
        {
            anyhow::bail!("duplicate_agent");
        }
        if a.slug.as_deref() != Some(base) {
            continue;
        }
        let access = access(key)?;
        let qualifier = if kind != access {
            if kind == "subscription" { "sub" } else { "api" }
        } else if d.account_id == other.account_id && stable::restricted(d, other) {
            "review"
        } else {
            anyhow::bail!("slug_conflict")
        };
        slug = format!("{base}-{qualifier}");
    }
    ensure!(
        !rows.iter().any(|(key, a)| Some(key.as_str()) != id
            && (a.slug.as_ref() == Some(&slug) || a.name == slug)),
        "slug_conflict"
    );
    Ok(slug)
}

/// Whether a slug may name a head for the first time.
pub fn slug_of(base: &str, slug: &str) -> bool {
    slug == base
        || ["api", "sub", "review"]
            .iter()
            .any(|q| slug == format!("{base}-{q}"))
}

pub fn valid_route(route: &Route) -> Result<()> {
    let ids = &route.agent_ids;
    ensure!(
        matches!(route.class.as_str(), "routine" | "elevated" | "critical")
            && (1..=16).contains(&ids.len())
            && ids.iter().collect::<BTreeSet<_>>().len() == ids.len(),
        "invalid_route"
    );
    if let Some(o) = &route.overlay {
        o.validate()?;
    }
    if let Some(p) = &route.pins {
        ensure!(p.len() == ids.len(), "invalid_route");
    }
    Ok(())
}

/// Members can only be left out, in their order.
pub fn narrowing(before: &[String], after: &[String]) -> bool {
    let mut iter = before.iter();
    !after.is_empty() && after.iter().all(|item| iter.any(|prior| prior == item))
}

/// The restriction of a route stays, or shrinks. Only a person widens it.
pub fn narrows_overlay(stored: Option<&str>, next: &RouteOverlay, privileged: bool) -> Result<()> {
    let Some(raw) = stored else {
        return Ok(());
    };
    let old: RouteOverlay = serde_json::from_str(raw)?;
    old.validate()?;
    ensure!(
        privileged
            || next
                .allowed_models
                .iter()
                .all(|m| old.allowed_models.contains(m)),
        "route widening"
    );
    Ok(())
}

/// The revision each pinned member stays at.
type Pins = BTreeMap<String, i64>;

/// Members and pins of a route, with `id` in the place of `source`.
pub fn replaced_member(
    members: &str,
    pins: Option<&str>,
    source: &str,
    id: &str,
) -> Result<(Vec<String>, Option<Pins>)> {
    let mut ids: Vec<String> = serde_json::from_str(members)?;
    *ids.iter_mut()
        .find(|s| s.as_str() == source)
        .context("agent_conflict")? = id.into();
    ensure!(
        ids.iter().filter(|member| member.as_str() == id).count() == 1,
        "duplicate_route_agent"
    );
    let mut pins: Option<Pins> = pins.map(serde_json::from_str).transpose()?;
    if let Some(map) = &mut pins {
        map.remove(source).context("agent_conflict")?;
        map.insert(id.into(), 1);
    }
    Ok((ids, pins))
}

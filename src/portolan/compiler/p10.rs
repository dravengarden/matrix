//! Portolan B closed-schema validation and real authority resolution for P10-C
//! blueprints (`placement-profiles`, `call-policies`, `environment-profiles`,
//! `project-environments`, `req-v2a108`).
//!
//! All `Effects` and `[host, owner, user]` bounds are derived from concrete
//! profile dimensions and durable authoritative ceilings — never synthetic tags
//! or caller-supplied ceiling overrides.

use super::{Error, Files, Result, json::canonical};
use crate::admission::{
    CallPolicy, Driver, EnvironmentClass, EnvironmentEntry, EnvironmentProfile,
    PlacementRequirements, PlacementScope, ProfileComparison, Resources, compare_call_policy,
    compare_environment_profile, compare_placement_scope, validate_call_policy,
    validate_environment_profile, validate_placement_scope,
};
use crate::portolan::authority::Effects;
use crate::project_environment::{Limits, MAX_CPU_WEIGHT, MAX_MEMORY_MIB, MAX_TASKS, Selection};
use crate::store::p10_management::{P10AuthoritativeCeilings, P10ProfileKind, read_selection};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub fn is_p10_kind(kind: &str) -> bool {
    matches!(
        kind,
        "placement-profiles" | "call-policies" | "environment-profiles" | "project-environments"
    )
}

pub(super) fn validate_fields(kind: &str, fields: &Value) -> bool {
    match kind {
        "placement-profiles" => serde_json::from_value::<PlacementScope>(fields.clone())
            .is_ok_and(|s| validate_placement_scope(&s, None).is_ok()),
        "call-policies" => serde_json::from_value::<CallPolicy>(fields.clone())
            .is_ok_and(|p| validate_call_policy(&p, None).is_ok()),
        "environment-profiles" => serde_json::from_value::<EnvironmentProfile>(fields.clone())
            .is_ok_and(|e| validate_environment_profile(&e).is_ok()),
        "project-environments" => read_selection(fields).is_ok(),
        _ => false,
    }
}

/// Construct the canonical Portolan v1 file map for one P10 management profile.
pub fn build_p10_files(
    kind: P10ProfileKind,
    slug: &str,
    fields: &Value,
    dependencies: &[String],
) -> Result<Files> {
    if !super::files::slug(slug) || !fields.is_object() {
        return Err(Error(5));
    }
    let mut doc = json!({
        "version": 1,
        "kind": kind.portolan_kind(),
        "id": slug,
        "fields": fields,
    });
    if !dependencies.is_empty() {
        doc["dependencies"] = json!(dependencies);
    }
    let path = format!(
        "{}/{}/{}",
        kind.portolan_kind(),
        slug,
        kind.portolan_filename()
    );
    Ok(Files::from([(path, canonical(&doc).into_bytes())]))
}

fn push_placement_role(role: &str, req: &PlacementRequirements, fx: &mut Effects) {
    fx.limits
        .insert(format!("{role}.cpu_millis"), req.resources.cpu_millis);
    fx.limits
        .insert(format!("{role}.memory_mib"), req.resources.memory_mib);
    fx.limits
        .insert(format!("{role}.slots"), req.resources.slots);
    if req.required.is_none() {
        fx.choices.insert(format!("unconstrained:{role}"));
    }
    for pref in &req.preferred {
        fx.choices
            .insert(format!("pref:{role}:{}", pref.enrollment));
    }
}

fn placement_effects(scope: &PlacementScope) -> Effects {
    let mut fx = Effects::default();
    push_placement_role("runtime", &scope.runtime, &mut fx);
    push_placement_role("execution", &scope.execution, &mut fx);
    push_placement_role("desc.runtime", &scope.descendants.runtime, &mut fx);
    push_placement_role("desc.execution", &scope.descendants.execution, &mut fx);
    fx
}

fn placement_zero_effects() -> Effects {
    let mut fx = Effects::default();
    for role in ["runtime", "execution", "desc.runtime", "desc.execution"] {
        fx.limits.insert(format!("{role}.cpu_millis"), 0);
        fx.limits.insert(format!("{role}.memory_mib"), 0);
        fx.limits.insert(format!("{role}.slots"), 0);
    }
    fx
}

fn placement_bounds(ceilings: &P10AuthoritativeCeilings, next: &PlacementScope) -> [Effects; 3] {
    let mut base = Effects::default();
    for role in ["runtime", "execution", "desc.runtime", "desc.execution"] {
        base.limits
            .insert(format!("{role}.cpu_millis"), ceilings.max_cpu_millis);
        base.limits
            .insert(format!("{role}.memory_mib"), ceilings.max_memory_mib);
        base.limits
            .insert(format!("{role}.slots"), ceilings.max_slots);
        base.choices.insert(format!("unconstrained:{role}"));
    }
    for (role, req) in [
        ("runtime", &next.runtime),
        ("execution", &next.execution),
        ("desc.runtime", &next.descendants.runtime),
        ("desc.execution", &next.descendants.execution),
    ] {
        for pref in &req.preferred {
            base.choices
                .insert(format!("pref:{role}:{}", pref.enrollment));
        }
    }
    [base.clone(), base.clone(), base]
}

fn call_policy_effects(policy: &CallPolicy, ceilings: &P10AuthoritativeCeilings) -> Effects {
    let mut fx = Effects::default();
    for c in &policy.classes {
        fx.choices.insert(format!("class:{c:?}"));
    }
    for t in &policy.targets {
        fx.choices.insert(format!("target:{t}"));
    }
    for t in &policy.tiers {
        fx.choices.insert(format!("tier:{t}"));
    }
    for r in &policy.risks {
        fx.choices.insert(format!("risk:{r}"));
    }
    for e in &policy.efforts {
        fx.choices.insert(format!("effort:{e}"));
    }
    for l in &policy.lineages {
        fx.choices.insert(format!("lineage:{l}"));
    }
    for o in &policy.offerings {
        fx.choices.insert(format!("offering:{o}"));
    }
    fx.limits
        .insert("max_depth".into(), u64::from(policy.max_depth));
    fx.limits
        .insert("design_rounds".into(), u64::from(policy.design_rounds));
    fx.limits.insert(
        "implementation_rounds".into(),
        u64::from(policy.implementation_rounds),
    );
    fx.limits.insert(
        "defer_above_used_percent".into(),
        u64::from(policy.defer_above_used_percent.unwrap_or(100)),
    );
    fx.limits.insert(
        "inv_remaining_floor_percent".into(),
        u64::from(100_u8.saturating_sub(policy.remaining_floor_percent.unwrap_or(0))),
    );
    fx.limits.insert(
        "max_age_seconds".into(),
        policy.max_age_seconds.unwrap_or(ceilings.max_age_seconds),
    );
    fx
}

fn call_policy_zero_effects() -> Effects {
    let mut fx = Effects::default();
    for key in [
        "max_depth",
        "design_rounds",
        "implementation_rounds",
        "defer_above_used_percent",
        "inv_remaining_floor_percent",
        "max_age_seconds",
    ] {
        fx.limits.insert(key.into(), 0);
    }
    fx
}

fn call_policy_bounds(ceilings: &P10AuthoritativeCeilings, next: &CallPolicy) -> [Effects; 3] {
    let mut base = Effects::default();
    base.limits.insert("max_depth".into(), ceilings.max_depth);
    base.limits
        .insert("design_rounds".into(), ceilings.design_rounds);
    base.limits.insert(
        "implementation_rounds".into(),
        ceilings.implementation_rounds,
    );
    base.limits.insert("defer_above_used_percent".into(), 100);
    base.limits
        .insert("inv_remaining_floor_percent".into(), 100);
    base.limits
        .insert("max_age_seconds".into(), ceilings.max_age_seconds);

    for c in &next.classes {
        base.choices.insert(format!("class:{c:?}"));
    }
    for t in &next.targets {
        base.choices.insert(format!("target:{t}"));
    }
    for t in &next.tiers {
        base.choices.insert(format!("tier:{t}"));
    }
    for r in &next.risks {
        base.choices.insert(format!("risk:{r}"));
    }
    for e in &next.efforts {
        base.choices.insert(format!("effort:{e}"));
    }
    for l in &next.lineages {
        base.choices.insert(format!("lineage:{l}"));
    }

    let mut host_bound = base.clone();
    let mut owner_bound = base.clone();
    let mut user_bound = base;
    for o in &ceilings.owner_offerings {
        host_bound.choices.insert(format!("offering:{o}"));
        owner_bound.choices.insert(format!("offering:{o}"));
        user_bound.choices.insert(format!("offering:{o}"));
    }
    [host_bound, owner_bound, user_bound]
}

fn push_env_role(role: &str, entry: Option<&EnvironmentEntry>, fx: &mut Effects) {
    let Some(e) = entry else {
        fx.choices.insert(format!("unconstrained:{role}"));
        return;
    };
    for c in &e.classes {
        fx.choices.insert(format!("class:{role}:{c:?}"));
    }
    for d in &e.drivers {
        fx.choices.insert(format!("driver:{role}:{d:?}"));
    }
    for m in &e.mounts {
        fx.choices.insert(format!("mount:{role}:{m}"));
    }
    if !e.isolated {
        fx.choices.insert(format!("not_isolated:{role}"));
    }
    if !e.mediated_egress {
        fx.choices.insert(format!("unmediated_egress:{role}"));
    }
    match &e.network.allow {
        None => {
            fx.choices.insert(format!("net_unrestricted:{role}"));
        }
        Some(allowed) => {
            for host in allowed {
                fx.choices.insert(format!("net_allow:{role}:{host}"));
            }
        }
    }
}

fn environment_effects(env: &EnvironmentProfile) -> Effects {
    let mut fx = Effects::default();
    push_env_role("runtime", env.runtime.as_ref(), &mut fx);
    push_env_role("execution", env.execution.as_ref(), &mut fx);
    fx
}

fn environment_bounds(next: &EnvironmentProfile) -> [Effects; 3] {
    let mut base = Effects::default();
    for role in ["runtime", "execution"] {
        base.choices.insert(format!("unconstrained:{role}"));
        base.choices.insert(format!("not_isolated:{role}"));
        base.choices.insert(format!("unmediated_egress:{role}"));
        base.choices.insert(format!("net_unrestricted:{role}"));
        for c in [
            EnvironmentClass::HostProcess,
            EnvironmentClass::HostConfined,
            EnvironmentClass::GuestVM,
            EnvironmentClass::Isolate,
        ] {
            base.choices.insert(format!("class:{role}:{c:?}"));
        }
        for d in [
            Driver::Systemd,
            Driver::Firecracker,
            Driver::E2b,
            Driver::CfSandbox,
        ] {
            base.choices.insert(format!("driver:{role}:{d:?}"));
        }
    }
    for (role, entry) in [
        ("runtime", next.runtime.as_ref()),
        ("execution", next.execution.as_ref()),
    ] {
        if let Some(e) = entry {
            for m in &e.mounts {
                base.choices.insert(format!("mount:{role}:{m}"));
            }
            if let Some(allowed) = &e.network.allow {
                for host in allowed {
                    base.choices.insert(format!("net_allow:{role}:{host}"));
                }
            }
        }
    }
    [base.clone(), base.clone(), base]
}

fn push_limits(limits: Limits, fx: &mut Effects) {
    fx.limits.insert("memory_mib".into(), limits.memory_mib);
    fx.limits.insert("cpu_weight".into(), limits.cpu_weight);
    fx.limits.insert("tasks_max".into(), limits.tasks_max);
}

/// The complete environment a selection stands for. Values of variables stay
/// out of it: the caller compares them.
fn selection_effects(selection: &Selection) -> Effects {
    let mut fx = Effects::default();
    push_limits(selection.limits(), &mut fx);
    fx.choices.extend([
        format!("project:{}", selection.project),
        format!("profile:{}", selection.profile.as_str()),
        format!("toolchain:{}", selection.toolchain.as_str()),
    ]);
    fx.choices
        .extend(selection.env.keys().map(|name| format!("env:{name}")));
    fx.choices
        .extend(selection.access.iter().map(|name| format!("access:{name}")));
    fx.choices
        .extend(selection.write.iter().map(|path| format!("write:{path}")));
    fx
}

/// The schema is the only bound here: each Machine lowers a request to what
/// its own units allow.
fn selection_bounds(before: &Effects, after: &Effects) -> [Effects; 3] {
    let mut bound = Effects {
        choices: before.choices.union(&after.choices).cloned().collect(),
        ..Effects::default()
    };
    push_limits(
        Limits {
            memory_mib: MAX_MEMORY_MIB,
            cpu_weight: MAX_CPU_WEIGHT,
            tasks_max: MAX_TASKS,
        },
        &mut bound,
    );
    std::array::from_fn(|_| bound.clone())
}

/// Record the three authoritative ceiling revisions in `Context.policy` so
/// `compiler::plan` commits to them in the plan digest and detects drift.
pub fn record_ceiling_policy(
    policy: &mut BTreeMap<String, u64>,
    ceilings: &P10AuthoritativeCeilings,
) {
    policy.insert("ceiling/host".into(), ceilings.host_revision);
    policy.insert("ceiling/owner".into(), ceilings.owner_revision);
    policy.insert("ceiling/user".into(), ceilings.user_revision);
}

/// Resolve concrete Portolan `Effects` and authoritative `[host, owner, user]`
/// bounds for a P10 Portolan B profile change.
pub fn resolve_p10_effects(
    kind: &str,
    before: Option<&Value>,
    after: &Value,
    ceilings: &P10AuthoritativeCeilings,
) -> Result<(Effects, Effects, [Effects; 3], bool)> {
    if ceilings.enrolled_machines.is_empty() {
        return Err(Error(9));
    }
    match kind {
        "placement-profiles" => {
            let next: PlacementScope =
                serde_json::from_value(after.clone()).map_err(Error(5).redacted())?;
            let prev = before
                .map(|v| serde_json::from_value::<PlacementScope>(v.clone()))
                .transpose()
                .map_err(Error(9).redacted())?;
            let cap = Resources {
                cpu_millis: ceilings.max_cpu_millis,
                memory_mib: ceilings.max_memory_mib,
                slots: ceilings.max_slots,
            };
            let cmp = compare_placement_scope(prev.as_ref(), &next, Some(cap));
            if cmp == ProfileComparison::OutOfBounds {
                return Err(Error(9));
            }
            let before_fx = prev
                .as_ref()
                .map_or_else(placement_zero_effects, placement_effects);
            let after_fx = placement_effects(&next);
            let bounds = placement_bounds(ceilings, &next);
            Ok((
                before_fx,
                after_fx,
                bounds,
                cmp == ProfileComparison::WideningOrIncomparable,
            ))
        }
        "call-policies" => {
            let next: CallPolicy =
                serde_json::from_value(after.clone()).map_err(Error(5).redacted())?;
            let prev = before
                .map(|v| serde_json::from_value::<CallPolicy>(v.clone()))
                .transpose()
                .map_err(Error(9).redacted())?;
            let cmp = compare_call_policy(prev.as_ref(), &next, None);
            if cmp == ProfileComparison::OutOfBounds {
                return Err(Error(9));
            }
            let before_fx = prev.as_ref().map_or_else(call_policy_zero_effects, |p| {
                call_policy_effects(p, ceilings)
            });
            let after_fx = call_policy_effects(&next, ceilings);
            let bounds = call_policy_bounds(ceilings, &next);
            Ok((
                before_fx,
                after_fx,
                bounds,
                cmp == ProfileComparison::WideningOrIncomparable,
            ))
        }
        "environment-profiles" => {
            let next: EnvironmentProfile =
                serde_json::from_value(after.clone()).map_err(Error(5).redacted())?;
            let prev = before
                .map(|v| serde_json::from_value::<EnvironmentProfile>(v.clone()))
                .transpose()
                .map_err(Error(9).redacted())?;
            let cmp = compare_environment_profile(prev.as_ref(), &next);
            if cmp == ProfileComparison::OutOfBounds {
                return Err(Error(9));
            }
            let before_fx = prev
                .as_ref()
                .map_or_else(Effects::default, environment_effects);
            let after_fx = environment_effects(&next);
            let bounds = environment_bounds(&next);
            Ok((
                before_fx,
                after_fx,
                bounds,
                cmp == ProfileComparison::WideningOrIncomparable,
            ))
        }
        "project-environments" => {
            let next: Selection =
                serde_json::from_value(after.clone()).map_err(Error(5).redacted())?;
            // Without a document the project runs with the defaults.
            let prev = before
                .map(|v| serde_json::from_value::<Selection>(v.clone()))
                .transpose()
                .map_err(Error(9).redacted())?
                .unwrap_or_else(|| Selection::default_for(&next.project));
            let before_fx = selection_effects(&prev);
            let after_fx = selection_effects(&next);
            let bounds = selection_bounds(&before_fx, &after_fx);
            Ok((before_fx, after_fx, bounds, !next.only_lowers(&prev)))
        }
        _ => Err(Error(5)),
    }
}

/// Classify archiving/deleting an active P10 profile as removing restrictions
/// (`WideningOrIncomparable` requiring plan-bound human Cardea step-up).
pub fn resolve_p10_archive_effects(
    kind: &str,
    current: &Value,
    ceilings: &P10AuthoritativeCeilings,
) -> Result<(Effects, Effects, [Effects; 3], bool)> {
    let (before_fx, _, bounds, _) = resolve_p10_effects(kind, Some(current), current, ceilings)?;
    let mut after_fx = bounds[0].clone();
    after_fx.choices.insert(format!("archive:{kind}"));
    let mut widened_bounds = bounds;
    for b in &mut widened_bounds {
        b.choices.insert(format!("archive:{kind}"));
    }
    Ok((before_fx, after_fx, widened_bounds, true))
}

/// Classify binding a candidate profile revision onto a target revision compared
/// against the effective profile previously bound on a preceding target revision.
///
/// Returns `Ok(true)` if strictly narrowing/equal within authoritative ceilings
/// (agent-allowed), or `Ok(false)` if unconstrained/widening/incomparable
/// (human + Cardea step-up required). Returns `Err` if out-of-bounds.
pub fn is_p10_binding_strictly_narrowing(
    kind: P10ProfileKind,
    prior: Option<&Value>,
    candidate: &Value,
    ceilings: &P10AuthoritativeCeilings,
) -> Result<bool> {
    let Some(prev) = prior else {
        // First binding or missing prior context is never automatically agent-narrowing.
        let (_, after, bounds, _) =
            resolve_p10_effects(kind.portolan_kind(), None, candidate, ceilings)?;
        let within_bounds = bounds.iter().all(|b| {
            after.choices.is_subset(&b.choices)
                && after.limits.len() == b.limits.len()
                && after
                    .limits
                    .iter()
                    .all(|(k, v)| b.limits.get(k).is_some_and(|max| v <= max))
        });
        if !within_bounds {
            return Err(Error(9));
        }
        return Ok(false);
    };
    let (before, after, bounds, incomparable) =
        resolve_p10_effects(kind.portolan_kind(), Some(prev), candidate, ceilings)?;
    let within_bounds = bounds.iter().all(|b| {
        after.choices.is_subset(&b.choices)
            && after.limits.len() == b.limits.len()
            && after
                .limits
                .iter()
                .all(|(k, v)| b.limits.get(k).is_some_and(|max| v <= max))
    });
    if !within_bounds {
        return Err(Error(9));
    }
    let within_before = after.choices.is_subset(&before.choices)
        && after.limits.len() == before.limits.len()
        && after
            .limits
            .iter()
            .all(|(k, v)| before.limits.get(k).is_some_and(|max| v <= max));
    Ok(within_before && !incomparable)
}

/// Convenience helper for pure compiler unit tests.
#[cfg(test)]
pub(crate) fn test_ceilings() -> P10AuthoritativeCeilings {
    P10AuthoritativeCeilings {
        host_revision: 1,
        owner_revision: 1,
        user_revision: 1,
        enrolled_machines: std::collections::BTreeSet::from(["hawk".into(), "ovh".into()]),
        owner_offerings: std::collections::BTreeSet::from([
            "off-a".into(),
            "off-b".into(),
            "off-1".into(),
            "off-2".into(),
        ]),
        max_depth: 8,
        design_rounds: 6,
        implementation_rounds: 6,
        max_age_seconds: 3_600,
        max_cpu_millis: 64_000,
        max_memory_mib: 262_144,
        max_slots: 64,
    }
}

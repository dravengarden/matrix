//! Portolan B closed-schema validation and authority resolution for P10-C
//! blueprints (`placement-profiles`, `call-policies`, `environment-profiles`,
//! `req-v2a108`).

use super::{Error, Files, Result, json::canonical};
use crate::admission::{
    CallPolicy, EnvironmentProfile, PlacementScope, ProfileComparison, Resources,
    compare_call_policy, compare_environment_profile, compare_placement_scope,
    validate_call_policy, validate_environment_profile, validate_placement_scope,
};
use crate::portolan::authority::Effects;
use crate::store::p10_management::P10ProfileKind;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub fn is_p10_kind(kind: &str) -> bool {
    matches!(
        kind,
        "placement-profiles" | "call-policies" | "environment-profiles"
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

/// Resolve Portolan `Effects` and bounds for a P10 Portolan B profile change.
///
/// - Out-of-bounds or invalid schemas return `Err(Error(9))` (`Decision::Deny`).
/// - Strict narrowing or identical semantics produce `after.within(&before)` (`Decision::Allowed`).
/// - Bounded widening, first creation, or incomparable edits produce `after` within ceiling
///   but not within `before` (`Decision::RequireHumanStepUp`).
pub fn resolve_p10_effects(
    kind: &str,
    before: Option<&Value>,
    after: &Value,
    ceiling: Option<&Value>,
) -> Result<(Effects, Effects, [Effects; 3], bool)> {
    let cmp = match kind {
        "placement-profiles" => {
            let next: PlacementScope =
                serde_json::from_value(after.clone()).map_err(Error(5).redacted())?;
            let prev = before
                .map(|v| serde_json::from_value::<PlacementScope>(v.clone()))
                .transpose()
                .map_err(Error(9).redacted())?;
            let cap = ceiling
                .map(|v| serde_json::from_value::<Resources>(v.clone()))
                .transpose()
                .map_err(Error(9).redacted())?;
            compare_placement_scope(prev.as_ref(), &next, cap)
        }
        "call-policies" => {
            let next: CallPolicy =
                serde_json::from_value(after.clone()).map_err(Error(5).redacted())?;
            let prev = before
                .map(|v| serde_json::from_value::<CallPolicy>(v.clone()))
                .transpose()
                .map_err(Error(9).redacted())?;
            let cap = ceiling
                .map(|v| serde_json::from_value::<CallPolicy>(v.clone()))
                .transpose()
                .map_err(Error(9).redacted())?;
            compare_call_policy(prev.as_ref(), &next, cap.as_ref())
        }
        "environment-profiles" => {
            let next: EnvironmentProfile =
                serde_json::from_value(after.clone()).map_err(Error(5).redacted())?;
            let prev = before
                .map(|v| serde_json::from_value::<EnvironmentProfile>(v.clone()))
                .transpose()
                .map_err(Error(9).redacted())?;
            if ceiling.is_some() {
                return Err(Error(9));
            }
            compare_environment_profile(prev.as_ref(), &next)
        }
        _ => return Err(Error(5)),
    };
    let narrow_tag = format!("p10:{kind}:narrow");
    let widen_tag = format!("p10:{kind}:bounded_widen");
    let ceiling_fx = Effects {
        choices: BTreeSet::from([narrow_tag.clone(), widen_tag.clone()]),
        limits: BTreeMap::new(),
    };
    match cmp {
        ProfileComparison::OutOfBounds => Err(Error(9)),
        ProfileComparison::NarrowingOrEqual => {
            let fx = Effects {
                choices: BTreeSet::from([narrow_tag]),
                limits: BTreeMap::new(),
            };
            Ok((
                fx.clone(),
                fx,
                [ceiling_fx.clone(), ceiling_fx.clone(), ceiling_fx],
                false,
            ))
        }
        ProfileComparison::WideningOrIncomparable => {
            let before_fx = Effects {
                choices: BTreeSet::from([narrow_tag.clone()]),
                limits: BTreeMap::new(),
            };
            let after_fx = Effects {
                choices: BTreeSet::from([narrow_tag, widen_tag]),
                limits: BTreeMap::new(),
            };
            Ok((
                before_fx,
                after_fx,
                [ceiling_fx.clone(), ceiling_fx.clone(), ceiling_fx],
                true,
            ))
        }
    }
}

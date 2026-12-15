//! Scoped P10-C Card facets (`placement`, `eligibility`, `budget`) and
//! grant-filtered Offering visibility (`chg-m084ea`, `req-v2a106`, `req-v2a108`).
//!
//! All output is strictly redacted (no raw IP addresses, proof bytes, secrets,
//! or hidden candidates), owner-isolated for budget metrics, and bounded to
//! stay within the 8192-byte Card facet limit.

use super::{attach, safe};
use crate::admission::{CallPolicy, PlacementScope, Refusal};
use crate::portolan::compiler::sensitive;
use crate::server::agent_api::query::{
    Plan, Reader, Result, admission::Inputs, eval::Snapshot, refusal,
};
use crate::store::p10_management::{
    P10GranteeGrantView, P10ManagementProfileRecord, P10OwnerAdmissionMetrics, P10ProfileKind,
};
use crate::store::supply::{Card, Pin, Task};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::net::IpAddr;

const UNAVAILABLE: &str = "source_unavailable";
const MAX_POOLS_IN_FACET: usize = 16;
const MAX_PREFS_IN_FACET: usize = 16;
const MAX_REASONS_IN_FACET: usize = 8;

/// Reject raw IPv4/IPv6 literals, secrets, or path separators in Card facets.
pub(crate) fn is_redacted_token(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 || !safe(trimmed) || sensitive(trimmed) {
        return false;
    }
    if trimmed.parse::<IpAddr>().is_ok() {
        return false;
    }
    // Reject embedded IPv4 quads or IPv6 hex-colon literals inside host labels.
    let has_ipv4 = trimmed
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .any(|tok| tok.parse::<std::net::Ipv4Addr>().is_ok());
    let has_ipv6 = trimmed
        .split(|c: char| !c.is_ascii_hexdigit() && c != ':')
        .any(|tok| tok.contains("::") || tok.parse::<std::net::Ipv6Addr>().is_ok());
    !has_ipv4 && !has_ipv6
}

fn sanitize_names(names: &BTreeSet<String>) -> Vec<String> {
    names
        .iter()
        .filter(|s| is_redacted_token(s))
        .take(32)
        .cloned()
        .collect()
}

/// Filter Offerings by principal authorization BEFORE listing, counting,
/// searching, or caching (`req-v2a106`).
pub(crate) fn filter_authorized_supply(
    rows: Vec<(Pin, Card)>,
    is_owner: bool,
    active_grants: &[P10GranteeGrantView],
) -> Vec<(Pin, Card)> {
    if is_owner {
        return rows;
    }
    let allowed_offerings: BTreeSet<&str> = active_grants
        .iter()
        .flat_map(|g| g.allowed_offerings.iter().map(String::as_str))
        .collect();
    rows.into_iter()
        .filter(|(pin, card)| match card {
            Card::Offering { .. } => allowed_offerings.contains(pin.id.as_str()),
            _ => false,
        })
        .collect()
}

/// Pin bounded P10-C facet inputs during `Plan::pin` so cost accounting and
/// ownership checks happen before hydration.
pub(crate) async fn pin(h: &Reader<'_>, p: &Plan, inputs: &mut Inputs) -> Result<usize> {
    let facet = p.q["facet"].as_str();
    let needs_p10 = matches!(facet, Some("placement" | "eligibility" | "budget"))
        || p.cost.kinds.contains("offering")
        || p.cost.kinds.contains("provider");
    if !needs_p10 {
        return Ok(0);
    }
    let db = h.state.store.as_ref().ok_or(UNAVAILABLE)?;
    let profile = h.profile().await.unwrap_or_default();
    let is_owner = profile.allows("provider");
    inputs.p10_is_owner = is_owner;
    let now_ms = chrono::Utc::now().timestamp_millis();
    let mut reads = 0;

    if !is_owner {
        let grants = db
            .p10_list_grantee_active_grants(h.owner, now_ms)
            .await
            .map_err(refusal(UNAVAILABLE))?;
        reads += 1 + grants.len().min(32);
        inputs.p10_grantee_grants = grants;
        return Ok(reads);
    }

    let (prof_count, res_count) = db
        .card_p10_facet_counts(h.owner)
        .await
        .map_err(refusal(UNAVAILABLE))?;
    reads += 1 + (prof_count.min(32) as usize) + (res_count.min(32) as usize);

    if matches!(facet, Some("placement" | "eligibility" | "budget")) {
        inputs.p10_profiles = db
            .p10_list_management_profile_heads(h.owner, None, false)
            .await
            .map_err(refusal(UNAVAILABLE))?;
    }
    if matches!(facet, Some("budget" | "eligibility")) {
        inputs.p10_metrics = Some(
            db.p10_owner_admission_metrics(h.owner)
                .await
                .map_err(refusal(UNAVAILABLE))?,
        );
    }
    if matches!(facet, Some("placement" | "eligibility")) {
        let machines = h
            .state
            .machine_snapshots
            .load()
            .await
            .map_err(refusal(UNAVAILABLE))?;
        inputs.p10_connected_hosts = machines
            .into_iter()
            .filter(|m| m.connected && is_redacted_token(&m.id))
            .map(|m| m.id)
            .take(32)
            .collect();
    }
    Ok(reads)
}

fn active_placement_profile(
    profiles: &[P10ManagementProfileRecord],
) -> Option<(&P10ManagementProfileRecord, PlacementScope)> {
    profiles
        .iter()
        .find(|p| p.kind == P10ProfileKind::PlacementProfile && !p.archived)
        .and_then(|p| {
            serde_json::from_str::<PlacementScope>(&p.payload_json)
                .ok()
                .map(|s| (p, s))
        })
}

fn active_call_policy(
    profiles: &[P10ManagementProfileRecord],
) -> Option<(&P10ManagementProfileRecord, CallPolicy)> {
    profiles
        .iter()
        .find(|p| p.kind == P10ProfileKind::CallPolicy && !p.archived)
        .and_then(|p| {
            serde_json::from_str::<CallPolicy>(&p.payload_json)
                .ok()
                .map(|c| (p, c))
        })
}

/// Build the redacted `placement` facet payload.
pub(crate) fn build_placement_facet(
    existing_workspace_placement: Option<&Value>,
    profiles: &[P10ManagementProfileRecord],
    connected_hosts: &[String],
    machine_hint: Option<&str>,
) -> Value {
    let mut out = existing_workspace_placement
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    let (required_filters, preferences, site_roles, profile_meta) = if let Some((rec, scope)) =
        active_placement_profile(profiles)
    {
        let mut prefs = Vec::new();
        for (role, list) in [
            ("runtime", &scope.runtime.preferred),
            ("execution", &scope.execution.preferred),
        ] {
            for p in list {
                if prefs.len() >= MAX_PREFS_IN_FACET {
                    break;
                }
                if is_redacted_token(&p.enrollment) {
                    prefs.push(json!({
                        "role": role,
                        "enrollment": p.enrollment,
                        "weight": p.weight,
                    }));
                }
            }
        }
        let rt_site = scope
            .runtime
            .required
            .as_ref()
            .and_then(|s| s.iter().find(|e| is_redacted_token(e)).cloned())
            .or_else(|| connected_hosts.first().cloned());
        let ex_site = scope
            .execution
            .required
            .as_ref()
            .and_then(|s| s.iter().find(|e| is_redacted_token(e)).cloned())
            .or_else(|| {
                machine_hint
                    .filter(|h| is_redacted_token(h))
                    .map(str::to_owned)
            })
            .or_else(|| connected_hosts.first().cloned());
        (
            json!({
                "runtime": scope.runtime.required.as_ref().map(sanitize_names),
                "execution": scope.execution.required.as_ref().map(sanitize_names),
                "descendants_runtime": scope.descendants.runtime.required.as_ref().map(sanitize_names),
                "descendants_execution": scope.descendants.execution.required.as_ref().map(sanitize_names),
            }),
            Value::Array(prefs),
            json!({
                "runtime": rt_site,
                "execution": ex_site,
            }),
            json!({
                "slug": rec.slug,
                "revision": rec.revision,
            }),
        )
    } else {
        let site = machine_hint
            .filter(|h| is_redacted_token(h))
            .map(str::to_owned)
            .or_else(|| connected_hosts.first().cloned());
        (
            json!({
                "runtime": Value::Null,
                "execution": Value::Null,
                "descendants_runtime": Value::Null,
                "descendants_execution": Value::Null,
            }),
            json!([]),
            json!({
                "runtime": site,
                "execution": site,
            }),
            Value::Null,
        )
    };

    let freshness_status = if connected_hosts.is_empty() {
        "unknown"
    } else {
        "verified"
    };
    out.insert("required_filters".into(), required_filters);
    out.insert("preferences".into(), preferences);
    out.insert("site_roles".into(), site_roles);
    out.insert(
        "evidence_freshness".into(),
        json!({
            "status": freshness_status,
            "max_age_seconds": 90,
            "connected_hosts": connected_hosts.len(),
        }),
    );
    out.insert("profile".into(), profile_meta);
    Value::Object(out)
}

/// Live Offering / Agent / Account eligibility projection (`req-v2a106`).
///
/// Mirrors `AdmissionEvaluator` gating:
/// - `eligible`: `selectable = true`, zero unmet gates.
/// - `blocked`: `selectable = false`, authorized entry with bounded refusal reasons.
/// - `unresolved`: `selectable = false`, incomplete live context (never promoted to default).
#[allow(clippy::too_many_arguments)]
pub(crate) fn evaluate_eligibility_facet(
    card_kind: &str,
    card_id: &str,
    card_state: &str,
    task_hint: Option<Task>,
    is_owner: bool,
    active_grants: &[P10GranteeGrantView],
    profiles: &[P10ManagementProfileRecord],
    metrics: Option<&P10OwnerAdmissionMetrics>,
    connected_hosts: &[String],
) -> Value {
    let mut reasons: BTreeSet<&'static str> = BTreeSet::new();
    let mut unmet_gates: BTreeSet<&'static str> = BTreeSet::new();
    let mut incomplete_context = false;

    let tool_only = matches!(task_hint, Some(Task::Embed | Task::Image));
    let manual_only = card_kind == "offering" && tool_only;

    // 1. Principal grant gate for non-owners.
    if !is_owner {
        let authorized = active_grants.iter().any(|g| {
            g.allowed_offerings.iter().any(|o| o == card_id)
                || g.allowed_agents.iter().any(|a| a == card_id)
                || g.account_id == card_id
        });
        if !authorized {
            reasons.insert("policy");
            unmet_gates.insert("principal_grant");
        }
    }

    // 2. Admission freeze gate (P10-B/C default-off cutover / persisted freeze).
    let frozen = metrics.is_some_and(|m| m.active_freezes > 0);
    if frozen {
        reasons.insert("frozen");
        unmet_gates.insert("admission_freeze");
    }

    // 3. Live host evidence freshness.
    if connected_hosts.is_empty() {
        incomplete_context = true;
        reasons.insert("evidence");
        unmet_gates.insert("live_evidence");
    }

    // 4. Card live readiness state.
    if card_state != "ok" {
        reasons.insert("supply");
        unmet_gates.insert("account_ready");
    }

    // 5. Active Call Policy offering restriction (when configured).
    let call_policy_rev = if let Some((rec, policy)) = active_call_policy(profiles) {
        if card_kind == "offering"
            && !policy.offerings.is_empty()
            && !policy.offerings.contains(card_id)
        {
            reasons.insert(refusal_code(Refusal::Policy));
            unmet_gates.insert("call_policy");
        }
        Some(rec.revision)
    } else {
        None
    };

    // 6. Hard budget exhaustion check (owner-scoped metrics only).
    if let Some(m) = metrics
        && m.pools
            .iter()
            .any(|p| p.limit_amount > 0 && p.remaining_amount == 0)
    {
        reasons.insert(refusal_code(Refusal::Budget));
        unmet_gates.insert("budget_headroom");
    }

    let state = if reasons.is_empty() && !incomplete_context {
        "eligible"
    } else if incomplete_context && unmet_gates.len() == 1 && unmet_gates.contains("live_evidence")
    {
        "unresolved"
    } else {
        "blocked"
    };
    let selectable = state == "eligible";

    json!({
        "state": state,
        "selectable": selectable,
        "reasons": reasons.into_iter().take(MAX_REASONS_IN_FACET).collect::<Vec<_>>(),
        "unmet_gates": unmet_gates.into_iter().take(MAX_REASONS_IN_FACET).collect::<Vec<_>>(),
        "manual_only": manual_only,
        "tool_only": tool_only,
        "live_facts": {
            "account_ready": card_state == "ok",
            "connected_hosts": connected_hosts.len(),
            "call_policy_revision": call_policy_rev,
            "frozen": frozen,
        },
    })
}

fn refusal_code(r: Refusal) -> &'static str {
    match r {
        Refusal::Budget => "budget",
        Refusal::Policy => "policy",
        Refusal::Frozen => "frozen",
        Refusal::Evidence => "evidence",
        Refusal::Quota => "quota",
        Refusal::Floor => "floor",
        _ => "context",
    }
}

/// Owner-only `budget` facet payload (settled, reserved, unknown, remaining
/// without double counting).
pub(crate) fn build_budget_facet(
    metrics: &P10OwnerAdmissionMetrics,
    profiles: &[P10ManagementProfileRecord],
) -> Value {
    let applicable_limits = if let Some((rec, policy)) = active_call_policy(profiles) {
        json!({
            "call_policy_slug": rec.slug,
            "call_policy_revision": rec.revision,
            "max_depth": policy.max_depth,
            "design_rounds": policy.design_rounds,
            "implementation_rounds": policy.implementation_rounds,
            "defer_above_used_percent": policy.defer_above_used_percent,
            "remaining_floor_percent": policy.remaining_floor_percent,
        })
    } else {
        json!({})
    };
    let pools: Vec<Value> = metrics
        .pools
        .iter()
        .take(MAX_POOLS_IN_FACET)
        .map(|p| {
            json!({
                "pool": p.pool,
                "window_id": p.window_id,
                "kind": p.kind,
                "limit": p.limit_amount,
                "settled": p.settled_amount,
                "reserved": p.reserved_amount,
                "unknown": p.unknown_amount,
                "remaining": p.remaining_amount,
            })
        })
        .collect();
    json!({
        "applicable_limits": applicable_limits,
        "settled": metrics.total_settled_usd_micros,
        "reserved": metrics.total_reserved_usd_micros,
        "unknown": metrics.total_unknown_usd_micros,
        "remaining": metrics.total_remaining_usd_micros,
        "pools": pools,
        "admission_counts": {
            "admitted": metrics.admitted_count,
            "denied": metrics.denied_count,
            "deferred": metrics.deferred_count,
        },
        "live_cutover_enabled": metrics.live_cutover_enabled,
    })
}

/// Attach requested P10-C facets (`placement`, `eligibility`, `budget`) onto
/// materialized Cards in `Snapshot`.
pub(crate) fn attach_for_plan(p: &Plan, s: &mut Snapshot) {
    let Some(facet) = p.q["facet"].as_str() else {
        return;
    };
    if !matches!(facet, "placement" | "eligibility" | "budget") {
        return;
    }
    let targets: Vec<String> = if p.refs.is_empty() {
        s.cards.keys().cloned().collect()
    } else {
        p.refs.clone()
    };
    for key in targets {
        let Some(mut row) = s.cards.get(&key).cloned() else {
            continue;
        };
        let Some((kind, id)) = key.split_once(':') else {
            continue;
        };
        match facet {
            "placement" => {
                let existing = s.facets.get(&(key.clone(), "placement".into())).cloned();
                let machine_hint = if kind == "machine" {
                    Some(id)
                } else {
                    row["links"].as_array().and_then(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .find_map(|l| l.strip_prefix("machine:"))
                    })
                };
                let data = build_placement_facet(
                    existing.as_ref(),
                    &p.inputs.p10_profiles,
                    &p.inputs.p10_connected_hosts,
                    machine_hint,
                );
                attach(s, &mut row, "placement", data, None);
            }
            "eligibility" => {
                let card_state = row["state"].as_str().unwrap_or("blocked");
                let task_hint = row["facts"]["task"]
                    .as_str()
                    .and_then(|t| serde_json::from_value::<Task>(json!(t)).ok());
                let data = evaluate_eligibility_facet(
                    kind,
                    id,
                    card_state,
                    task_hint,
                    p.inputs.p10_is_owner,
                    &p.inputs.p10_grantee_grants,
                    &p.inputs.p10_profiles,
                    p.inputs.p10_metrics.as_ref(),
                    &p.inputs.p10_connected_hosts,
                );
                attach(s, &mut row, "eligibility", data, None);
            }
            "budget" => {
                // Strictly owner-only: non-owner grantees never see owner metrics.
                if let Some(metrics) = p
                    .inputs
                    .p10_metrics
                    .as_ref()
                    .filter(|_| p.inputs.p10_is_owner)
                {
                    let data = build_budget_facet(metrics, &p.inputs.p10_profiles);
                    attach(s, &mut row, "budget", data, None);
                }
            }
            _ => {}
        }
        s.insert(row);
    }
}

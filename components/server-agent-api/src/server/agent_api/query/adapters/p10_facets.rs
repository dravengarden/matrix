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
    P10BindingTargetKind, P10GranteeGrantView, P10ManagementProfileRecord,
    P10OwnerAdmissionMetrics, P10ProfileBindingRecord, P10ProfileKind,
};
use crate::store::supply::{Card, Pin, Task};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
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
        .filter(|n| is_redacted_token(n))
        .take(MAX_PREFS_IN_FACET)
        .cloned()
        .collect()
}

/// Filter unauthorized supply cards BEFORE listing, counting, searching, or caching.
pub(crate) fn filter_authorized_supply(
    rows: Vec<(Pin, Card)>,
    is_owner: bool,
    grants: &[P10GranteeGrantView],
) -> Vec<(Pin, Card)> {
    if is_owner {
        return rows;
    }
    if grants.is_empty() {
        return Vec::new();
    }
    let allowed_offerings: BTreeSet<&str> = grants
        .iter()
        .flat_map(|g| g.allowed_offerings.iter().map(String::as_str))
        .collect();
    rows.into_iter()
        .filter(|(pin, card)| match card {
            Card::Offering { .. } => allowed_offerings.contains(pin.id.as_str()),
            Card::Provider { .. } | Card::Model { .. } => false,
        })
        .collect()
}

/// Pin bounded P10-C management inputs during Card query admission.
pub(crate) async fn pin_p10_inputs(p: &Plan, h: &Reader<'_>, inputs: &mut Inputs) -> Result<usize> {
    let facet = p.q["facet"].as_str();
    let needs_p10 = matches!(facet, Some("placement" | "eligibility" | "budget"))
        || p.cost
            .kinds
            .iter()
            .any(|k| matches!(*k, "offering" | "provider" | "model" | "agent" | "route"));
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
        if inputs.p10_grantee_grants.is_empty() {
            let grants = db
                .p10_list_grantee_active_grants(h.owner, now_ms)
                .await
                .map_err(refusal(UNAVAILABLE))?;
            reads += 1 + grants.len().min(32);
            inputs.p10_grantee_grants = grants;
        }
        // Supply strictly redacted host freshness (count tokens only, zero host
        // names/IPs/internals) so granted Offerings can evaluate as eligible.
        if !inputs.p10_grantee_grants.is_empty()
            && matches!(facet, Some("placement" | "eligibility"))
        {
            let machines = h
                .state
                .machine_snapshots
                .load()
                .await
                .map_err(refusal(UNAVAILABLE))?;
            let connected = machines.into_iter().filter(|m| m.connected).count().min(32);
            inputs.p10_connected_hosts = (1..=connected).map(|i| format!("host-{i}")).collect();
        }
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
        inputs.p10_bindings = db
            .p10_list_owner_profile_bindings(h.owner)
            .await
            .map_err(refusal(UNAVAILABLE))?;
        for b in inputs.p10_bindings.iter().take(64) {
            let key = (b.profile_kind, b.profile_slug.clone(), b.profile_revision);
            if !inputs.p10_bound_profiles.contains_key(&key)
                && let Ok(Some(rec)) = db
                    .p10_get_management_profile(
                        h.owner,
                        b.profile_kind,
                        &b.profile_slug,
                        Some(b.profile_revision),
                    )
                    .await
            {
                inputs.p10_bound_profiles.insert(key, rec);
            }
        }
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

/// Resolve the exact bound profile for a Card using `p10_profile_bindings`
/// (matching the target's exact revision for `agent`/`route`/`policy_profile`,
/// or a linked bound `agent`/`route` for `offering`). Never guesses an
/// arbitrary profile alphabetically by slug.
pub(crate) fn resolve_bound_profile<'a>(
    profile_kind: P10ProfileKind,
    card_kind: &str,
    card_id: &str,
    card_revision: Option<i64>,
    card_links: &[String],
    bindings: &'a [P10ProfileBindingRecord],
    bound_profiles: &'a BTreeMap<(P10ProfileKind, String, i64), P10ManagementProfileRecord>,
) -> Option<&'a P10ManagementProfileRecord> {
    let find_for_target = |t_kind: P10BindingTargetKind, t_id: &str, t_rev: Option<i64>| {
        bindings
            .iter()
            .find(|b| {
                b.target_kind == t_kind
                    && b.target_id == t_id
                    && b.profile_kind == profile_kind
                    && t_rev.is_none_or(|rev| b.target_revision == rev)
            })
            .and_then(|b| {
                bound_profiles.get(&(b.profile_kind, b.profile_slug.clone(), b.profile_revision))
            })
            .filter(|rec| !rec.archived)
    };
    match card_kind {
        "agent" => find_for_target(P10BindingTargetKind::Agent, card_id, card_revision),
        "route" => find_for_target(P10BindingTargetKind::Route, card_id, card_revision),
        "policy_profile" => {
            find_for_target(P10BindingTargetKind::PolicyProfile, card_id, card_revision)
        }
        "offering" => {
            for link in card_links {
                if let Some(aid) = link.strip_prefix("agent:")
                    && let Some(rec) = find_for_target(P10BindingTargetKind::Agent, aid, None)
                {
                    return Some(rec);
                }
                if let Some(rid) = link.strip_prefix("route:")
                    && let Some(rec) = find_for_target(P10BindingTargetKind::Route, rid, None)
                {
                    return Some(rec);
                }
            }
            None
        }
        _ => None,
    }
}

fn parse_placement_profile(
    rec: &P10ManagementProfileRecord,
) -> Option<(&P10ManagementProfileRecord, PlacementScope)> {
    serde_json::from_str::<PlacementScope>(&rec.payload_json)
        .ok()
        .map(|s| (rec, s))
}

fn parse_call_policy(
    rec: &P10ManagementProfileRecord,
) -> Option<(&P10ManagementProfileRecord, CallPolicy)> {
    serde_json::from_str::<CallPolicy>(&rec.payload_json)
        .ok()
        .map(|p| (rec, p))
}

/// Redacted `placement` facet projection (`req-v2a108`): required filters,
/// preferences, site roles, and evidence freshness. Strips any raw IP addresses,
/// proof bytes, secrets, or hidden candidates.
pub(crate) fn build_placement_facet(
    existing: Option<&Value>,
    bound_placement: Option<&P10ManagementProfileRecord>,
    connected_hosts: &[String],
    machine_hint: Option<&str>,
) -> Value {
    let mut out = existing
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    out.retain(|k, v| {
        is_redacted_token(k)
            && match v {
                Value::String(s) => is_redacted_token(s),
                _ => true,
            }
    });

    let (required_filters, preferences, site_roles, profile_meta) =
        if let Some((rec, scope)) = bound_placement.and_then(parse_placement_profile) {
            let rt_req = scope.runtime.required.as_ref().map(sanitize_names);
            let ex_req = scope.execution.required.as_ref().map(sanitize_names);
            let rt_prefs: Vec<Value> = scope
                .runtime
                .preferred
                .iter()
                .filter(|p| is_redacted_token(&p.enrollment))
                .take(MAX_PREFS_IN_FACET)
                .map(|p| json!({ "enrollment": p.enrollment, "weight": p.weight }))
                .collect();
            let ex_prefs: Vec<Value> = scope
                .execution
                .preferred
                .iter()
                .filter(|p| is_redacted_token(&p.enrollment))
                .take(MAX_PREFS_IN_FACET)
                .map(|p| json!({ "enrollment": p.enrollment, "weight": p.weight }))
                .collect();
            let mut roles = BTreeSet::new();
            if rt_req.is_some() || !rt_prefs.is_empty() {
                roles.insert("runtime");
            }
            if ex_req.is_some() || !ex_prefs.is_empty() {
                roles.insert("execution");
            }
            if scope.descendants.runtime.required.is_some()
                || scope.descendants.execution.required.is_some()
            {
                roles.insert("descendants");
            }
            if roles.is_empty() {
                roles.insert("runtime");
                roles.insert("execution");
            }
            (
                json!({ "runtime": rt_req, "execution": ex_req }),
                json!({ "runtime": rt_prefs, "execution": ex_prefs }),
                json!(roles.into_iter().collect::<Vec<_>>()),
                json!({ "slug": rec.slug, "revision": rec.revision }),
            )
        } else {
            let roles = if machine_hint.is_some_and(is_redacted_token) {
                json!(["runtime", "execution"])
            } else {
                json!([])
            };
            (
                json!({ "runtime": Value::Null, "execution": Value::Null }),
                json!({ "runtime": [], "execution": [] }),
                roles,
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

fn freeze_applies(
    scope: &str,
    capability: &str,
    card_kind: &str,
    card_id: &str,
    applicable_scopes: &[String],
    task_hint: Option<Task>,
) -> bool {
    let scoped_id = format!("{card_kind}:{card_id}");
    let scope_match = scope == "global"
        || scope == card_id
        || scope == scoped_id
        || applicable_scopes.iter().any(|s| s == scope);
    if !scope_match {
        return false;
    }
    let cap_lower = capability.to_ascii_lowercase();
    matches!(cap_lower.as_str(), "all" | "launch" | "call" | "execution")
        || task_hint.is_some_and(|t| format!("{t:?}").eq_ignore_ascii_case(&cap_lower))
}

fn pool_applies(pool: &str, card_id: &str, applicable_pools: &[String]) -> bool {
    matches!(pool, "global" | "owner" | "default")
        || pool == card_id
        || applicable_pools.iter().any(|p| p == pool)
}

/// Live Offering / Agent / Account eligibility projection (`req-v2a106`).
///
/// Mirrors `AdmissionEvaluator` gating:
/// - `eligible`: `selectable = true`, zero unmet gates.
/// - `blocked`: `selectable = false`, authorized entry with bounded refusal reasons.
/// - `unresolved`: `selectable = false`, incomplete live context (never promoted to default).
/// - Empty `call_policy.offerings` is DENY (never wildcard allow).
/// - Budget exhaustion and freeze checks are scoped to applicable current
///   windows/pools and applicable freeze scopes only.
#[allow(clippy::too_many_arguments)]
pub(crate) fn evaluate_eligibility_facet(
    card_kind: &str,
    card_id: &str,
    card_state: &str,
    task_hint: Option<Task>,
    is_owner: bool,
    active_grants: &[P10GranteeGrantView],
    bound_call_policy: Option<&P10ManagementProfileRecord>,
    metrics: Option<&P10OwnerAdmissionMetrics>,
    connected_hosts: &[String],
    applicable_scopes: &[String],
    applicable_pools: &[String],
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

    // 2. Scoped admission freeze gate (matching applicable freeze scopes only).
    let frozen = metrics.is_some_and(|m| {
        m.active_freeze_scopes.iter().any(|(scope, cap)| {
            freeze_applies(scope, cap, card_kind, card_id, applicable_scopes, task_hint)
        })
    });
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

    // 5. Bound Call Policy offering gate (empty `offerings` = DENY, matching AdmissionEvaluator).
    let call_policy_rev = if let Some((rec, policy)) = bound_call_policy.and_then(parse_call_policy)
    {
        if card_kind == "offering" && !policy.offerings.contains(card_id) {
            reasons.insert(refusal_code(Refusal::Policy));
            unmet_gates.insert("call_policy");
        }
        Some(rec.revision)
    } else {
        None
    };

    // 6. Scoped current-window hard budget exhaustion check (owner-scoped metrics only).
    if let Some(m) = metrics
        && m.pools.iter().any(|p| {
            p.is_current_window
                && p.limit_amount > 0
                && p.remaining_amount == 0
                && pool_applies(&p.pool, card_id, applicable_pools)
        })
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

/// Owner-only `budget` facet payload (distinct-effect settled/reserved/unknown
/// spend and tightest current-window remaining headroom without double counting).
pub(crate) fn build_budget_facet(
    metrics: &P10OwnerAdmissionMetrics,
    bound_call_policy: Option<&P10ManagementProfileRecord>,
) -> Value {
    let applicable_limits =
        if let Some((rec, policy)) = bound_call_policy.and_then(parse_call_policy) {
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
        .filter(|p| p.is_current_window)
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
        "remaining": metrics.tightest_remaining_usd_micros,
        "pools": pools,
        "admission_counts": {
            "admitted": metrics.admitted_count,
            "denied": metrics.denied_count,
            "deferred": metrics.deferred_count,
        },
        "live_cutover_enabled": metrics.live_cutover_enabled,
    })
}

fn card_link_list(row: &Value) -> Vec<String> {
    row["links"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn applicable_identifiers(card_links: &[String]) -> (Vec<String>, Vec<String>) {
    let mut scopes = Vec::new();
    let mut pools = Vec::new();
    for link in card_links {
        scopes.push(link.clone());
        if let Some((_, target_id)) = link.split_once(':') {
            scopes.push(target_id.to_owned());
            pools.push(target_id.to_owned());
            pools.push(format!("pool-{target_id}"));
        }
    }
    (scopes, pools)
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
        let links = card_link_list(&row);
        let card_revision = row["facts"]["revision"].as_i64();
        match facet {
            "placement" => {
                let existing = s.facets.get(&(key.clone(), "placement".into())).cloned();
                let machine_hint = if kind == "machine" {
                    Some(id)
                } else {
                    links.iter().find_map(|l| l.strip_prefix("machine:"))
                };
                let bound_placement = resolve_bound_profile(
                    P10ProfileKind::PlacementProfile,
                    kind,
                    id,
                    card_revision,
                    &links,
                    &p.inputs.p10_bindings,
                    &p.inputs.p10_bound_profiles,
                );
                let data = build_placement_facet(
                    existing.as_ref(),
                    bound_placement,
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
                let bound_policy = resolve_bound_profile(
                    P10ProfileKind::CallPolicy,
                    kind,
                    id,
                    card_revision,
                    &links,
                    &p.inputs.p10_bindings,
                    &p.inputs.p10_bound_profiles,
                );
                let (scopes, pools) = applicable_identifiers(&links);
                let data = evaluate_eligibility_facet(
                    kind,
                    id,
                    card_state,
                    task_hint,
                    p.inputs.p10_is_owner,
                    &p.inputs.p10_grantee_grants,
                    bound_policy,
                    p.inputs.p10_metrics.as_ref(),
                    &p.inputs.p10_connected_hosts,
                    &scopes,
                    &pools,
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
                    let bound_policy = resolve_bound_profile(
                        P10ProfileKind::CallPolicy,
                        kind,
                        id,
                        card_revision,
                        &links,
                        &p.inputs.p10_bindings,
                        &p.inputs.p10_bound_profiles,
                    );
                    let data = build_budget_facet(metrics, bound_policy);
                    attach(s, &mut row, "budget", data, None);
                }
            }
            _ => {}
        }
        s.insert(row);
    }
}

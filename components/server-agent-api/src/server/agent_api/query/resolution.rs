//! Side-effect-free selection. Read candidates through the same pinned
//! admission and override checks as Agent Get, in Route order.
use super::*;
const ABSENT: &str = "not_found";
pub(super) fn parse(q: &Value, r: &Value, profile: Profile) -> Result<Plan> {
    keys(q, "ref")?;
    keys(r, "ref workspace overrides")?;
    if !profile.allows("agent") || r["ref"] != q["ref"] {
        return Err(ABSENT);
    }
    let selector = r["ref"].as_str().ok_or(INVALID)?;
    let mut plan = plan::parse(json!({"ref":"agent:resolve"}))?;
    if let Some(id) = selector.strip_prefix("route:") {
        if !profile.allows("route") || id.is_empty() {
            return Err(ABSENT);
        }
        plan.cost.kinds.insert("route");
    } else if selector == "inherit" {
        if !profile.allows("session") {
            return Err(ABSENT);
        }
        plan.cost.kinds.insert("session");
    } else if !selector
        .strip_prefix("agent:")
        .is_some_and(|v| !v.is_empty())
    {
        return Err(INVALID);
    }
    if selector.len() > 320 {
        return Err(INVALID);
    }
    plan.resolver = r.clone();
    Ok(plan)
}
pub(super) async fn candidates(
    p: &Plan,
    h: &Reader<'_>,
    owner: &str,
    inputs: &mut admission::Inputs,
) -> Result<Vec<String>> {
    let db = h.state.store.as_ref().ok_or(ABSENT)?;
    let selector = p.resolver["ref"].as_str().ok_or(INVALID)?;
    if let Some(workspace) = p.resolver.get("workspace") {
        let id = h.session()?.workspace_id.as_deref().ok_or(ABSENT)?;
        if workspace != id && workspace != &format!("workspace:{}:{id}", h.session()?.machine_id) {
            return Err(ABSENT);
        }
    }
    if let Some(id) = selector.strip_prefix("agent:") {
        return Ok(vec![id.to_owned()]);
    }
    if selector == "inherit" {
        let active = db
            .session_agent_scope(&h.session()?.id, h.session()?.active_agent_no as i32)
            .await
            .map_err(refusal(ABSENT))?
            .ok_or(ABSENT)?;
        let id = active.agent_id.ok_or(ABSENT)?;
        inputs
            .pins
            .insert(id.clone(), active.agent_revision.ok_or(ABSENT)?);
        return Ok(vec![id]);
    }
    let id = selector.strip_prefix("route:").ok_or(INVALID)?;
    let (raw, pins) = db
        .card_route_members(owner, id)
        .await
        .map_err(refusal(ABSENT))?
        .ok_or(ABSENT)?;
    let ids: Vec<String> = serde_json::from_str(&raw).map_err(refusal(ABSENT))?;
    if ids.is_empty() || ids.len() > 16 {
        return Err(EXPENSIVE);
    }
    if let Some(pins) = pins {
        inputs.pins = serde_json::from_str(&pins).map_err(refusal(ABSENT))?;
        if ids.iter().any(|id| !inputs.pins.contains_key(id)) {
            return Err(ABSENT);
        }
    }
    Ok(ids)
}
pub(super) fn project(scope: &str, p: &Plan, data: &[eval::Snapshot]) -> Result<Value> {
    for id in &p.inputs.keys["agent"] {
        let key = format!("agent:{id}");
        let Some(card) = data[0].cards.get(&key) else {
            continue;
        };
        if card["facts"]["usable"] != true
            || p.inputs
                .pins
                .get(id)
                .is_some_and(|rev| card["facts"]["revision"].as_i64() != Some(*rev))
        {
            continue;
        }
        let get = plan::parse(json!({"ref":key}))?;
        return eval::execute(scope, &get, data);
    }
    Err(ABSENT)
}

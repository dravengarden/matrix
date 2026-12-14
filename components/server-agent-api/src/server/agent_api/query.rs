//! One authorization and reservation boundary for the pull SDK.
use super::{SessionHost, overflow};
use cowboy::portolan::cards::{INDEX, KINDS, Kind, REV};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
mod adapters;
mod budget;
pub(super) mod checker;
mod eval;
mod plan;
mod schema;
pub(super) use budget::Budget;
use budget::Cost;
use plan::Plan;
type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "invalid_query";
const EXPENSIVE: &str = "query_too_expensive";
fn kind(s: &str) -> Result<&'static Kind> {
    KINDS.iter().find(|k| k.name == s).ok_or("not_found")
}
fn keys(v: &Value, allowed: &str) -> Result<()> {
    if !v
        .as_object()
        .ok_or(INVALID)?
        .keys()
        .all(|k| allowed.split_whitespace().any(|s| s == k))
    {
        return Err(INVALID);
    }
    Ok(())
}
fn refusal<E>(code: &'static str) -> impl FnOnce(E) -> &'static str {
    move |cause| {
        tracing::debug!(
            code,
            cause_type = std::any::type_name_of_val(&cause),
            "Card read refused"
        );
        code
    }
}
fn digest(v: &Value) -> String {
    use sha2::{Digest, Sha256};
    format!(
        "{:x}",
        Sha256::digest(cowboy::portolan::compiler::canonical(v).as_bytes())
    )
}
fn problem(code: &str) -> Value {
    if matches!(code, EXPENSIVE | "unknown_field") {
        json!({"error":code,"suggested":{"describe":"domains"}})
    } else {
        json!({"error":code})
    }
}
fn basic(q: &Value) -> bool {
    let name = q["from"]
        .as_str()
        .or_else(|| q["describe"].as_str())
        .or_else(|| q["kind"].as_str())
        .or_else(|| {
            q["ref"]
                .as_str()
                .or_else(|| q["ref"][0].as_str())
                .and_then(|r| r.split_once(':').map(|(name, _)| name))
        });
    matches!(name, Some("session" | "call" | "model" | "domains"))
        && q.get("expand").is_none()
        && q["where"].get("link").is_none()
}
pub(super) async fn batch(
    host: &SessionHost<'_>,
    args: Value,
) -> std::result::Result<Value, String> {
    let principal =
        overflow::principal(&host.state.service_id, host.meta, host.grant).ok_or("not_found")?;
    let queries = args["queries"]
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= 16)
        .ok_or(INVALID)?;
    keys(&args, "queries resolve")?;
    if args
        .get("resolve")
        .is_some_and(|v| v.as_array().is_none_or(|r| r.len() != queries.len()))
    {
        return Err(INVALID.into());
    }
    let owner = super::actions::account_owner(host.state, host.meta)
        .await
        .is_ok();
    let principal = digest(&json!([principal, owner]));
    let plans = queries
        .iter()
        .enumerate()
        .map(|(i, q)| {
            if !owner && !basic(q) {
                return Err("not_found");
            }
            let r = &args["resolve"][i];
            if !r.is_null() {
                keys(q, "ref")?;
                keys(r, "ref overrides")?;
                if q["ref"] != r["ref"]
                    || !r["ref"].as_str().is_some_and(|s| s.starts_with("agent:"))
                {
                    return Err(INVALID);
                }
                return plan::parse(json!({"ref":r["ref"]}));
            }
            plan::parse(q.clone())
        })
        .collect::<Vec<_>>();
    let refusal = host
        .query_budget
        .reserve(&host.meta.id, &plans)
        .err()
        .or_else(|| {
            plans
                .iter()
                .find_map(|p| p.as_ref().err().map(|e| problem(e)))
        });
    if let Some(error) = refusal {
        return Ok(json!(vec![error; plans.len()]));
    }
    let mut out = vec![];
    for (i, p) in plans.into_iter().flatten().enumerate() {
        let r = &args["resolve"][i];
        if !r.is_null() && !resolvable(host, &p.refs[0][6..], &r["overrides"]).await {
            out.push(problem("not_found"));
            continue;
        }
        if !owner && p.q["describe"] == "domains" {
            out.push(json!("session call model"));
            continue;
        }
        out.push(
            run(host, &principal, &p, owner)
                .await
                .unwrap_or_else(problem),
        );
    }
    if owner
        && super::actions::account_owner(host.state, host.meta)
            .await
            .is_err()
    {
        return Ok(json!(vec![problem("not_found"); queries.len()]));
    }
    Ok(Value::Array(out))
}
async fn resolvable(host: &SessionHost<'_>, id: &str, overrides: &Value) -> bool {
    use crate::server::agents::{CallerKind, agent_initiated_allowed, resolve};
    let Some(owner) = host.meta.owner_user_id.as_deref() else {
        return false;
    };
    let Ok(binding) = resolve(host.state, owner, id, overrides, false).await else {
        return false;
    };
    agent_initiated_allowed(
        &host.state.accounts,
        owner,
        &binding.provider,
        &binding.account,
        CallerKind::AgentInitiated,
    )
    .await
    .is_ok()
}
async fn run(host: &SessionHost<'_>, scope: &str, p: &Plan, owner: bool) -> Result<Value> {
    if p.q["explain"] == true {
        return Ok(json!({"index":"ref","cost":p.cost,"select":p.q["select"]}));
    }
    if p.q.get("describe").is_some() {
        return schema::describe(p);
    }
    let mut data = adapters::load(host, p, scope).await?;
    if !owner {
        for snapshot in &mut data {
            for card in snapshot.cards.values_mut() {
                card["links"] = json!([]);
            }
        }
    }
    eval::execute(scope, p, &data)
}
#[cfg(test)]
mod tests;

//! One authorization and reservation boundary for the pull SDK.
use super::{SessionHost, overflow};
pub(super) use cowboy::portolan::cards::Profile;
use cowboy::portolan::cards::{INDEX, KINDS, Kind, REV};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
mod adapters;
mod admission;
mod budget;
pub(super) mod checker;
mod eval;
mod indexes;
mod plan;
mod resolution;
mod schema;
mod ui;
pub(in crate::server) use ui::product_query;

struct Reader<'a> {
    state: &'a std::sync::Arc<super::AppState>,
    meta: &'a super::SessionMeta,
    ledger: &'a super::Ledger,
    query_budget: &'a Budget,
}
use budget::Cost;
pub(super) use budget::{Budget, analytical};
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
fn refusals(error: Value, count: usize) -> Value {
    let small = if error.to_string().len() <= 512 {
        error
    } else {
        problem(EXPENSIVE)
    };
    Value::Array(vec![small; count])
}
fn narrow(code: &str, original: &Value) -> Value {
    if !matches!(code, EXPENSIVE | "unknown_field") {
        return problem(code);
    }
    let mut q = original.clone();
    if let Some(obj) = q.as_object_mut() {
        for key in ["expand", "cursor", "explain"] {
            obj.remove(key);
        }
        if obj.contains_key("from") || obj.contains_key("diff") {
            obj.insert("take".into(), json!(1));
        }
        if obj.contains_key("facet") || obj.contains_key("describe") {
            obj.remove("pointer");
            obj.remove("select");
            obj.remove("take");
        } else {
            obj.insert("select".into(), json!(["ref"]));
        }
    }
    if q != *original && q.to_string().len() <= 400 && plan::parse(q.clone()).is_ok() {
        return json!({"error":code,"suggested":q});
    }
    let name = original["from"]
        .as_str()
        .or(original["kind"].as_str())
        .or(original["describe"].as_str())
        .or_else(|| original["ref"].as_str()?.split_once(':').map(|x| x.0));
    let name = name.filter(|k| kind(k).is_ok()).unwrap_or("domains");
    json!({"error":code,"suggested":{"describe":name}})
}
fn permitted(q: &Value, profile: Profile) -> bool {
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
    name.is_some_and(|n| profile.allows(n) || n == "domains" && q["describe"] == "domains")
        && q.get("expand").is_none_or(|m| {
            m.as_object()
                .is_some_and(|o| o.keys().all(|k| profile.allows(k)))
        })
        && q["where"]
            .get("link")
            .is_none_or(|l| l["rel"].as_str().is_some_and(|r| profile.allows(r)))
}
pub(super) async fn batch(
    host: &SessionHost<'_>,
    args: Value,
) -> std::result::Result<Value, String> {
    let principal =
        overflow::principal(&host.state.service_id, host.meta, host.grant).ok_or("not_found")?;
    let reader = Reader {
        state: host.state,
        meta: host.meta,
        ledger: host.ledger,
        query_budget: &host.query_budget,
    };
    evaluate_batch(&reader, args, &principal).await
}

async fn evaluate_batch(
    host: &Reader<'_>,
    args: Value,
    principal: &str,
) -> std::result::Result<Value, String> {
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
    let profile = host.state.query_release().scoped(owner);
    if profile == Profile::OFF {
        return Ok(json!(vec![problem("not_found"); queries.len()]));
    }
    let principal = digest(&json!([
        principal,
        owner,
        profile.names().collect::<Vec<_>>()
    ]));
    let mut plans = queries
        .iter()
        .enumerate()
        .map(|(i, q)| {
            let r = &args["resolve"][i];
            if !r.is_null() {
                return resolution::parse(q, r, profile);
            }
            if !permitted(q, profile) {
                return Err("not_found");
            }
            plan::parse(q.clone())
        })
        .collect::<Vec<_>>();
    if let Err(error) = host.query_budget.admit(host, &mut plans, queries).await {
        if !host.query_budget.within_bytes() {
            return Err(EXPENSIVE.into());
        }
        return Ok(refusals(error, plans.len()));
    }
    let mut out = vec![];
    for p in plans.into_iter().flatten() {
        out.push(
            run(host, &principal, &p, profile)
                .await
                .unwrap_or_else(|code| narrow(code, &p.q)),
        );
    }
    if host.state.query_release().scoped(owner) != profile
        || super::actions::preference_owner(host.state, host.meta)
            .await
            .is_err()
        || super::actions::account_owner(host.state, host.meta)
            .await
            .is_ok()
            != owner
    {
        return Ok(json!(vec![problem("not_found"); queries.len()]));
    }
    let reply = Value::Array(out);
    if reply.to_string().len() > 49152 {
        return Ok(refusals(problem(EXPENSIVE), queries.len()));
    }
    Ok(reply)
}
async fn run(host: &Reader<'_>, scope: &str, p: &Plan, profile: Profile) -> Result<Value> {
    if p.q["explain"] == true {
        return Ok(json!({"index":"ref","cost":p.cost,"select":p.q["select"]}));
    }
    if p.q.get("describe").is_some() {
        return schema::describe(p, profile);
    }
    let mut data = adapters::load(host, p, scope, profile).await?;
    for snapshot in &mut data {
        for card in snapshot.cards.values_mut() {
            scope_links(card, profile);
        }
    }
    if !p.resolver.is_null() {
        return resolution::project(scope, p, &data);
    }
    eval::execute(scope, p, &data)
}
fn scope_links(card: &mut Value, profile: Profile) {
    if let Some(links) = card["links"].as_array_mut() {
        let previous = links.len();
        links.retain(|v| {
            v.as_str()
                .and_then(|s| s.split_once(':'))
                .is_some_and(|(k, _)| profile.allows(k))
        });
        if previous != links.len() && card.get("view_rev").is_some() {
            card["view_rev"] = json!(&digest(&json!([REV, card["ref"], card["links"]]))[..16]);
        }
    }
}
#[cfg(test)]
mod tests;

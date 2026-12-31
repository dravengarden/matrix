//! `matrix.query`, `matrix.describe` and `matrix.cards` of read programs,
//! after agent_api/query.rs at 444e09200a. The grammar, limits, answers and
//! suggestions are the old ones; only `adapters` reads the new service.
//!
//! There are no Agents, Routes and Runtimes here yet, so their kinds are not
//! visible, `cards.resolve` finds nothing and every source but `live` is
//! unavailable. The optional type check of a program before its start is not
//! moved: it needs a compiler beside the service.
use super::{Door, Mode, help::Topic};
use cards::{INDEX, KINDS, Kind, Profile, REV};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

mod adapters;
mod budget;
mod cards;
mod eval;
mod plan;
mod schema;

use adapters::Reader;
pub(super) use budget::Budget;
use budget::Cost;
use plan::Plan;

type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "invalid_query";
const EXPENSIVE: &str = "query_too_expensive";

/// The operation is answered inside a program only, with its budget.
pub(super) const OPERATION: &str = "query.batch";

fn open(door: &Door) -> bool {
    door.programs && door.policy.mode != Mode::List
}

pub(super) const TOPIC: Topic = Topic {
    name: "query",
    open,
    value: |_| json!({"types":"Start with await matrix.describe() (or matrix.cards.kinds()). For each visible kind use matrix[kind].describe({facet?,pointer?}), .find({where?,select?,take?,cursor?,expand?}), .get({ref,facet?,since?,take?,ifRev?}) or .diff({diff:[source,source]}). Indexed AND predicates only. Live by default. Up to 10 queries per program."}),
    actions: |_| String::new(),
    cards: &[],
};

pub(super) const CARDS_TOPIC: Topic = Topic {
    name: "cards",
    open,
    value: |_| json!({"types":"matrix.cards.kinds(), describe(kind,options?), list({kind,where?,take?}), get({ref}), facet({ref,facet,take?}), resolve({ref,overrides?}). Shared query limits. Pull only."}),
    actions: |_| String::new(),
    cards: &[],
};

/// The kinds that the SDK of this program has.
pub(super) fn kinds(door: &Door) -> Vec<&'static str> {
    adapters::profile(door)
        .map_or(Profile::OFF, |(_, profile)| profile)
        .names()
        .collect()
}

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
    move |_| code
}
fn digest(v: &Value) -> String {
    use sha2::{Digest, Sha256};
    let mut sorted = v.clone();
    sorted.sort_all_objects();
    format!("{:x}", Sha256::digest(sorted.to_string().as_bytes()))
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
/// One batch of a program. An error refuses the batch, everything else is an
/// answer per query.
pub(super) fn batch(
    door: &Door,
    budget: &Budget,
    args: &Value,
) -> std::result::Result<Value, String> {
    let (owner, profile) = adapters::profile(door).ok_or("not_found")?;
    let host = Reader { door, owner };
    let queries = args["queries"]
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= 16)
        .ok_or(INVALID)?;
    keys(args, "queries resolve")?;
    if args
        .get("resolve")
        .is_some_and(|v| v.as_array().is_none_or(|r| r.len() != queries.len()))
    {
        return Err(INVALID.into());
    }
    let binding = &door.binding;
    let scope = digest(&json!([
        binding.launch.session_id,
        binding.epoch,
        host.owner,
        profile.names().collect::<Vec<_>>()
    ]));
    let mut plans = queries
        .iter()
        .enumerate()
        .map(|(i, q)| {
            let r = &args["resolve"][i];
            if !r.is_null() {
                // Only an Agent or a Route resolves.
                keys(q, "ref")?;
                keys(r, "ref workspace overrides")?;
                return Err("not_found");
            }
            if !permitted(q, profile) {
                return Err("not_found");
            }
            plan::parse(q.clone())
        })
        .collect::<Vec<_>>();
    if let Err(error) = budget.admit(&host, &mut plans, queries) {
        if !budget.within_bytes() {
            return Err(EXPENSIVE.into());
        }
        return Ok(refusals(error, plans.len()));
    }
    let mut out = vec![];
    for p in plans.into_iter().flatten() {
        out.push(run(&host, &scope, &p, profile).unwrap_or_else(|code| narrow(code, &p.q)));
    }
    if adapters::profile(door) != Some((host.owner, profile)) {
        return Ok(json!(vec![problem("not_found"); queries.len()]));
    }
    let reply = Value::Array(out);
    if reply.to_string().len() > 49152 {
        return Ok(refusals(problem(EXPENSIVE), queries.len()));
    }
    Ok(reply)
}
fn run(host: &Reader<'_>, scope: &str, p: &Plan, profile: Profile) -> Result<Value> {
    if p.q["explain"] == true {
        return Ok(json!({"index":"ref","cost":p.cost,"select":p.q["select"]}));
    }
    if p.q.get("describe").is_some() {
        return schema::describe(p, profile);
    }
    let mut snapshot = adapters::load(host, p, scope, profile)?;
    for card in snapshot.cards.values_mut() {
        scope_links(card, profile);
    }
    eval::execute(scope, p, &snapshot)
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

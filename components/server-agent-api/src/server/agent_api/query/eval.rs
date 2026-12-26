use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use cowboy::portolan::cards::CursorKey;
use std::sync::LazyLock;
static KEY: LazyLock<CursorKey> = LazyLock::new(CursorKey::generate);
type Set = BTreeSet<String>;
#[derive(Default, Clone)]
pub(super) struct Snapshot {
    pub source_rev: String,
    pub cards: BTreeMap<String, Value>,
    pub tombstones: Set,
    pub evidence: BTreeMap<String, Value>,
    pub meta: Value,
    incoming: BTreeMap<String, Set>,
    indexes: BTreeMap<String, BTreeMap<String, Set>>,
    pub stream_bounds: Option<(u64, u64)>,
    pub facets: BTreeMap<(String, String), Value>,
}
impl Snapshot {
    pub fn insert(&mut self, v: Value) {
        let id = v["ref"].as_str().unwrap();
        if !adapters::safe(id) {
            return;
        }
        if let Some(previous) = self.cards.get(id) {
            for key in INDEX {
                if let Some(set) = self
                    .indexes
                    .get_mut(*key)
                    .and_then(|i| i.get_mut(previous[key].as_str()?))
                {
                    set.remove(id);
                }
            }
            for target in previous["links"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if let Some(set) = self.incoming.get_mut(target) {
                    set.remove(id);
                }
            }
        }
        for target in v["links"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            self.incoming
                .entry(target.into())
                .or_default()
                .insert(id.into());
        }
        for key in INDEX {
            self.indexes
                .entry((*key).into())
                .or_default()
                .entry(v[key].as_str().unwrap().into())
                .or_default()
                .insert(id.into());
        }
        self.cards.insert(id.into(), v);
    }
    pub(super) fn matching(&self, k: &str, w: &Value) -> Set {
        let mut ids = self
            .indexes
            .get("kind")
            .and_then(|i| i.get(k))
            .cloned()
            .unwrap_or_default();
        for (key, pred) in w.as_object().into_iter().flatten() {
            if key == "link" {
                let rel = pred["rel"].as_str().unwrap();
                let related = self.matching(rel, &pred["where"]);
                let hits = related
                    .iter()
                    .filter_map(|r| self.incoming.get(r))
                    .flatten()
                    .collect::<BTreeSet<_>>();
                ids.retain(|id| hits.contains(id));
                continue;
            }
            let Some(idx) = self.indexes.get(key) else {
                return Set::new();
            };
            let mut hits = Set::new();
            match pred {
                Value::String(v) => hits.extend(idx.get(v).into_iter().flatten().cloned()),
                Value::Array(a) => {
                    for v in a {
                        hits.extend(idx.get(v.as_str().unwrap()).into_iter().flatten().cloned())
                    }
                }
                _ if pred["not"].is_string() => {
                    if let Some(ex) = idx.get(pred["not"].as_str().unwrap()) {
                        ids.retain(|x| !ex.contains(x))
                    }
                    continue;
                }
                _ => {
                    let prefix = pred["prefix"].as_str().unwrap_or("");
                    let start = pred["gte"].as_str().unwrap_or(prefix);
                    for (v, set) in idx.range(start.to_owned()..) {
                        if !v.starts_with(prefix)
                            || pred["lte"].as_str().is_some_and(|end| v.as_str() > end)
                        {
                            break;
                        }
                        hits.extend(set.iter().cloned());
                    }
                }
            }
            ids.retain(|x| hits.contains(x));
        }
        ids
    }
    fn refine(&self, ids: &Set) -> Value {
        let mut values = json!({});
        if let Some(index) = self.indexes.get("state") {
            let mut counts = index
                .iter()
                .map(|(v, set)| (v, set.intersection(ids).count()))
                .filter(|(_, n)| *n > 0)
                .collect::<Vec<_>>();
            counts.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
            values["state"] = json!(counts.into_iter().take(5).collect::<Vec<_>>());
        }
        values
    }
}
fn links<'a>(card: &'a Value, kind: &'a str) -> impl Iterator<Item = &'a str> {
    card["links"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(move |s| s.split_once(':').is_some_and(|(t, _)| t == kind))
}
fn project(v: &Value, select: &Value, card: bool) -> Value {
    if card && select.is_null() {
        return v.clone();
    }
    let mut out = json!({"ref":v["ref"],"rev":v["rev"]});
    if card {
        for key in ["api_rev", "view_rev", "live_rev"] {
            if let Some(x) = v.get(key) {
                out[key] = x.clone()
            }
        }
    }
    if let Some(fields) = select.as_array() {
        for field in fields {
            let name = field.as_str().unwrap();
            if let Some(key) = name.strip_prefix("facts.") {
                if let Some(x) = v["facts"].get(key) {
                    out["facts"][key] = x.clone()
                }
            } else {
                out[name] = v[name].clone()
            }
        }
    } else {
        for key in INDEX {
            out[*key] = v[*key].clone()
        }
    }
    out
}
fn item(s: &Snapshot, p: &Plan, id: &str) -> Result<Value> {
    let Some(v) = s.cards.get(id) else {
        return Ok(problem("not_found"));
    };
    let mut out = project(v, &p.q["select"], !p.refs.is_empty());
    if out.to_string().len() > if p.refs.is_empty() { 320 } else { 2006 } {
        return Err(EXPENSIVE);
    }
    for (rel, opts) in p.q["expand"].as_object().into_iter().flatten() {
        out["expand"][rel] = Value::Array(
            links(v, rel)
                .filter_map(|r| s.cards.get(r))
                .take(opts["take"].as_u64().unwrap() as usize)
                .map(|v| project(v, &opts["select"], true))
                .collect(),
        );
    }
    if !p.refs.is_empty() {
        out["etag"] = json!(&digest(&out)[..32]);
    }
    if p.q.get("ifRev").is_some_and(|r| r == &out["etag"]) {
        return Ok(json!({"ref":id,"unchanged":true}));
    }
    Ok(out)
}
fn cursor(binding: &str, pos: u64, high: u64) -> String {
    let mut data = [pos.to_be_bytes(), high.to_be_bytes()].concat();
    data.extend(KEY.sign(&[binding.as_bytes(), &data].concat()));
    B64.encode(data)
}
pub(super) fn resume(p: &Plan, binding: &str) -> Result<Option<(u64, u64)>> {
    let Some(raw) = p.q["cursor"].as_str() else {
        return Ok(None);
    };
    let data = B64.decode(raw).map_err(refusal("invalid_cursor"))?;
    if data.len() != 48 || !KEY.verify(&[binding.as_bytes(), &data[..16]].concat(), &data[16..]) {
        return Err("invalid_cursor");
    }
    Ok(Some((
        u64::from_be_bytes(data[..8].try_into().unwrap()),
        u64::from_be_bytes(data[8..16].try_into().unwrap()),
    )))
}
pub(super) fn path_mut<'a>(mut v: &'a mut Value, field: &str) -> &'a mut Value {
    for segment in field.split('.') {
        v = &mut v[segment];
    }
    v
}
fn facet_projection(v: &Value, p: &Plan) -> Value {
    let Some(fields) = p.q["select"].as_array() else {
        return v.clone();
    };
    let mut out = json!({});
    for field in fields.iter().filter_map(Value::as_str) {
        if let Some(x) = field.split('.').try_fold(v, |obj, key| obj.get(key)) {
            *path_mut(&mut out, field) = x.clone();
        }
    }
    out
}
fn binding_scope(p: &Plan, scope: &str, rev: &str) -> String {
    digest(&json!([scope, p.hash, p.refs, rev]))
}
// Used only to bound the page buffer. The MAC is checked against the
// same statement's relationship digest before the buffer is observable.
pub(super) fn binding_hint(p: &Plan) -> Result<usize> {
    let Some(raw) = p.q["cursor"].as_str() else {
        return Ok(0);
    };
    let data = B64.decode(raw).map_err(refusal("invalid_cursor"))?;
    if data.len() != 48 {
        return Err("invalid_cursor");
    }
    Ok(u64::from_be_bytes(data[..8].try_into().unwrap()) as usize)
}
pub(super) fn binding_offset(p: &Plan, scope: &str, rev: &str) -> Result<usize> {
    Ok(resume(p, &binding_scope(p, scope, rev))?.map_or(0, |v| v.0 as usize))
}
fn facet(s: &Snapshot, p: &Plan, name: &str, scope: &str) -> Result<Value> {
    let id = &p.refs[0];
    let v = s.cards.get(id).ok_or("not_found")?;
    let data = s
        .facets
        .get(&(id.clone(), name.into()))
        .ok_or("source_unavailable")?;
    let mut out =
        json!({"ref":id,"facet":name,"rev":v["facets"][name]["rev"],"view_rev":v["view_rev"]});
    if name == "bindings" {
        let rev = out["rev"].as_str().ok_or(INVALID)?;
        let rows = data.as_array().ok_or(INVALID)?;
        let next = binding_offset(p, scope, rev)? + rows.len();
        let count = v["facts"]["bindings"].as_u64().ok_or(INVALID)?;
        if (next as u64) < count {
            out["next"] = json!(cursor(&binding_scope(p, scope, rev), next as u64, count));
        }
        out["data"] = Value::Array(rows.iter().map(|row| facet_projection(row, p)).collect());
        return Ok(out);
    }
    if name != "stream" {
        if p.q.get("cursor").is_some() {
            return Err("invalid_cursor");
        }
        out["data"] = facet_projection(data, p);
        return Ok(out);
    }
    let binding = digest(&json!([scope, p.hash, id, v["view_rev"]]));
    let rows = data.as_array().ok_or(INVALID)?;
    let last = rows
        .last()
        .and_then(|r| r["position"].as_u64())
        .unwrap_or(0);
    let first = rows
        .first()
        .and_then(|r| r["position"].as_u64())
        .unwrap_or(1);
    let (first, last) = s.stream_bounds.unwrap_or((first, last));
    let cursor_page = resume(p, &binding)?;
    let since = cursor_page.map(|c| c.0).or_else(|| p.q["since"].as_u64());
    let high = cursor_page.map_or(last, |c| c.1);
    let mut next = since.map_or(first, |n| n.saturating_add(1));
    if next < first || high > last {
        return Err("position_expired");
    }
    let mut page = vec![];
    for row in rows {
        let n = row["position"].as_u64().ok_or(INVALID)?;
        if since.is_some_and(|v| n <= v) {
            continue;
        }
        if n > high || page.len() == p.take {
            break;
        }
        if n != next {
            return Err("position_expired");
        }
        next = n.saturating_add(1);
        page.push(facet_projection(row, p));
    }
    if next <= high {
        if page.len() < p.take {
            return Err("position_expired");
        }
        out["next"] = json!(cursor(&binding, next - 1, high));
    }
    out["data"] = json!(page);
    out["take"] = json!(p.take);
    Ok(out)
}
pub(super) fn cause(evidence: &Value) -> &'static str {
    [
        "external_unavailability",
        "policy_narrowing",
        "runtime_override",
        "pending_activation",
    ]
    .into_iter()
    .find(|key| evidence[*key] == true)
    .unwrap_or("definition_drift")
}
fn difference(a: &Snapshot, b: &Snapshot, id: &str, p: &Plan) -> Option<Value> {
    let project_side = |s: &Snapshot| s.cards.get(id).map(|v| project(v, &p.q["select"], false));
    let (left, right) = (project_side(a), project_side(b));
    let change = match (&left, &right) {
        (Some(x), Some(y)) if x != y => "changed",
        (None, Some(_)) if a.tombstones.contains(id) => "added",
        (Some(_), None) if b.tombstones.contains(id) => "removed",
        _ => return None,
    };
    let mut v = json!({"ref":id,"change":change,"left":left,"right":right});
    if change == "changed" {
        let keys = v["left"]
            .as_object()?
            .keys()
            .filter(|k| k.as_str() != "rev" && v["left"][*k] == v["right"][*k])
            .cloned()
            .collect::<Vec<_>>();
        for side in ["left", "right"] {
            for key in &keys {
                v[side].as_object_mut()?.remove(key);
            }
        }
    }
    let live = match &p.q["diff"] {
        pair if pair == &json!(["accepted", "live"]) => Some(b),
        pair if pair == &json!(["live", "accepted"]) => Some(a),
        _ => None,
    };
    if let Some(live) = live {
        v["cause"] = json!(cause(live.evidence.get(id).unwrap_or(&Value::Null)))
    }
    Some(v)
}
pub(super) fn execute(scope: &str, p: &Plan, data: &[Snapshot]) -> Result<Value> {
    let s = &data[0];
    let mut result = if let Some(f) = p.q["facet"].as_str() {
        facet(s, p, f, scope)?
    } else if !p.refs.is_empty() {
        let mut slots = p
            .refs
            .iter()
            .map(|id| item(s, p, id))
            .collect::<Result<Vec<_>>>()?;
        if p.q["ref"].is_array() {
            Value::Array(slots)
        } else {
            slots.pop().unwrap()
        }
    } else {
        let mut ids = s.matching(p.kind.name, &p.q["where"]);
        let binding = digest(&json!([
            scope,
            p.hash,
            data.iter()
                .map(|s| (&s.cards, &s.meta, &s.tombstones, &s.source_rev))
                .collect::<Vec<_>>()
        ]));
        let start = resume(p, &binding)?.map_or(0, |v| v.0 as usize);
        let mut out = json!({});
        let mut changes = BTreeMap::new();
        if let Some(other) = data.get(1) {
            ids.extend(other.matching(p.kind.name, &p.q["where"]));
            ids.retain(|id| {
                if let Some(d) = difference(s, other, id, p) {
                    changes.insert(id.clone(), d);
                    true
                } else {
                    false
                }
            });
        } else {
            out["refine"] = s.refine(&ids)
        }
        out["total"] = json!(ids.len());
        let mut items = vec![];
        for id in ids.iter().skip(start).take(p.take) {
            let row = if data.len() == 2 {
                changes.remove(id).unwrap()
            } else {
                item(s, p, id)?
            };
            if row.to_string().len() + json!(items).to_string().len() > 7168 {
                if items.is_empty() {
                    return Err(EXPENSIVE);
                }
                break;
            }
            items.push(row)
        }
        let end = start + items.len();
        if end < ids.len() {
            out["next"] = json!(cursor(&binding, end as u64, 0))
        }
        out["take"] = json!(if end < ids.len() { items.len() } else { p.take });
        out["items"] = Value::Array(items);
        out
    };
    for side in data.iter().filter(|s| !s.meta.is_null()) {
        if let Some(slots) = result.as_array_mut() {
            for row in slots.iter_mut().filter(|v| v.get("error").is_none()) {
                row["main"] = side.meta.clone();
            }
        } else if result.get("error").is_none() {
            result["main"] = side.meta.clone();
        }
    }
    if result.to_string().len() > p.cost.bytes {
        return Err(EXPENSIVE);
    }
    Ok(result)
}

#[cfg(test)]
mod view_edges;

use super::*;

pub(super) struct Plan {
    pub q: Value,
    pub kind: &'static Kind,
    pub refs: Vec<String>,
    pub take: usize,
    pub cost: Cost,
    pub hash: String,
    pub inputs: adapters::Inputs,
}
impl Plan {
    /// Only root references can constrain a source. Related kinds have
    /// independent keys, even when a caller also specifies a root filter.
    pub fn direct(&self, name: &str) -> Option<Vec<String>> {
        if self.kind.name != name {
            return None;
        }
        if self.refs.is_empty() && matches!(name, "session" | "call") {
            match &self.q["where"]["name"] {
                Value::String(id) => return Some(vec![id.clone()]),
                Value::Array(ids) => {
                    return Some(
                        ids.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect(),
                    );
                }
                _ => {}
            }
        }
        let keys = if !self.refs.is_empty() {
            self.refs.iter().map(String::as_str).collect::<Vec<_>>()
        } else {
            match &self.q["where"]["ref"] {
                Value::String(r) => vec![r.as_str()],
                Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
                _ => return None,
            }
        };
        Some(
            keys.into_iter()
                .filter_map(|r| r.split_once(':'))
                .filter(|(k, _)| *k == name)
                .map(|(_, id)| id.to_owned())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
        )
    }
    pub fn index_find(&self, name: &str) -> bool {
        self.q["from"] == name && self.direct(name).is_none()
    }
    pub fn sides(&self) -> usize {
        if self.q["diff"].is_array() { 2 } else { 1 }
    }
}
fn slug(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}
fn source(v: &Value) -> bool {
    let Some(s) = v.as_str() else { return false };
    matches!(s, "live" | "main" | "accepted")
        || s.strip_prefix("proposal/").is_some_and(slug)
        || s.strip_prefix("commit:").is_some_and(|s| {
            matches!(s.len(), 40 | 64)
                && s.bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        })
}
fn count(v: &Value) -> Result<usize> {
    let n = v.as_u64().filter(|v| *v > 0).ok_or(INVALID)?;
    if n > 32 {
        return Err(EXPENSIVE);
    }
    Ok(n as usize)
}
fn select(v: &Value, k: &Kind, card: bool) -> Result<usize> {
    let fields = v.as_array().filter(|a| !a.is_empty()).ok_or(INVALID)?;
    let mut seen = BTreeSet::new();
    for f in fields {
        let s = f.as_str().ok_or(INVALID)?;
        if !seen.insert(s) {
            return Err(INVALID);
        }
        if !(INDEX.contains(&s)
            || card && k.facts.iter().any(|(key, _)| s == format!("facts.{key}")))
        {
            return Err("unknown_field");
        }
    }
    Ok(seen.len())
}
pub(super) fn target(k: &Kind, rel: &str) -> Result<(&'static Kind, usize)> {
    let (name, n) = k
        .links
        .iter()
        .find(|(r, _)| *r == rel)
        .ok_or("unknown_field")?;
    Ok((kind(name)?, *n))
}
fn filter(k: &Kind, w: &Value, hop: bool, c: &mut Cost) -> Result<()> {
    for (field, v) in w.as_object().ok_or(INVALID)? {
        if field == "link" && hop {
            keys(v, "rel where")?;
            let (other, _) = target(k, v["rel"].as_str().ok_or(INVALID)?)?;
            c.kinds.insert(other.name);
            filter(other, &v["where"], false, c)?;
            continue;
        }
        if !INDEX.contains(&field.as_str()) {
            return Err("unknown_field");
        }
        let scalar = |x: &Value| x.as_str().is_some_and(|s| s.len() <= 320);
        let ok = match v {
            Value::Array(a) => (1..=16).contains(&a.len()) && a.iter().all(scalar),
            Value::Object(m) if !m.is_empty() => m.iter().all(|(op, x)| {
                scalar(x)
                    && match op.as_str() {
                        "prefix" => m.len() == 1 && x != "",
                        "not" => m.len() == 1,
                        "gte" | "lte" => true,
                        _ => false,
                    }
            }),
            _ => scalar(v),
        };
        if !ok {
            return Err(INVALID);
        }
    }
    Ok(())
}
fn root(q: &Value, refs: &mut Vec<String>) -> Result<&'static Kind> {
    let (name, opts) = if let Some(v) = q.get("from") {
        (
            v.as_str(),
            "from source where select expand take cursor explain",
        )
    } else if let Some(v) = q.get("ref") {
        let list = v.as_array().map_or(std::slice::from_ref(v), Vec::as_slice);
        if list.is_empty() {
            return Err(INVALID);
        }
        if list.len() > 8 {
            return Err(EXPENSIVE);
        }
        let mut name = None;
        for r in list {
            let r = r.as_str().ok_or(INVALID)?;
            let (t, id) = r.split_once(':').ok_or(INVALID)?;
            if id.is_empty() || r.len() > 320 || name.replace(t).is_some_and(|prev| prev != t) {
                return Err(INVALID);
            }
            refs.push(r.into());
        }
        (
            name,
            if v.is_string() && q.get("facet").is_some() {
                "ref source facet select take cursor since explain"
            } else {
                "ref source select expand ifRev explain"
            },
        )
    } else if let Some(v) = q.get("diff") {
        if !v
            .as_array()
            .is_some_and(|a| a.len() == 2 && a.iter().all(source))
        {
            return Err(INVALID);
        }
        (
            q["kind"].as_str(),
            "diff kind where select take cursor explain",
        )
    } else {
        (
            q["describe"].as_str(),
            if q["describe"] == "domains" {
                "describe explain"
            } else {
                "describe facet pointer explain"
            },
        )
    };
    keys(q, opts)?;
    let name = name.ok_or(INVALID)?;
    if name == "domains" && q["describe"] == "domains" {
        return Ok(&KINDS[0]);
    }
    kind(name)
}
pub(super) fn parse(mut q: Value) -> Result<Plan> {
    let mut refs = vec![];
    let k = root(&q, &mut refs)?;
    if q.get("explain").is_some_and(|v| v != true)
        || q.get("source").is_some_and(|s| !source(s))
        || ["facet", "cursor", "pointer", "ifRev"]
            .iter()
            .any(|key| q.get(key).is_some_and(|v| !v.is_string()))
        || q.get("since")
            .is_some_and(|v| !v.is_u64() || q["facet"] != "stream")
    {
        return Err(INVALID);
    }
    let describe = q.get("describe").is_some();
    let diff = q.get("diff").is_some();
    let facet_name = q["facet"].clone();
    let facet = facet_name.as_str();
    if let Some(f) = facet
        && !schema::facets(k).contains(f)
    {
        return Err("unknown_field");
    }
    if !describe && !diff && q.get("source").is_none() {
        q["source"] = json!("live")
    }
    // Only the Agents and Routes of the old Matrix had a history.
    if !describe && q["source"] != "live" && !diff
        || diff && q["diff"].as_array().unwrap().iter().any(|x| x != "live")
    {
        return Err("source_unavailable");
    }
    let card = !refs.is_empty() && facet.is_none();
    let mut c = Cost::default();
    if q["describe"] != "domains" {
        c.kinds.insert(k.name);
    }
    if let Some(w) = q.get("where") {
        filter(k, w, true, &mut c)?
    }
    let mut leaves = if let Some(v) = q.get("select") {
        if let Some(f) = facet {
            let fields = v.as_array().filter(|a| !a.is_empty()).ok_or(INVALID)?;
            let mut seen = BTreeSet::new();
            for field in fields {
                let field = field.as_str().ok_or(INVALID)?;
                if !seen.insert(field) {
                    return Err(INVALID);
                }
                if !schema::facet_leaf(f, field) {
                    return Err("unknown_field");
                }
            }
            seen.len()
        } else {
            select(v, k, card)?
        }
    } else {
        INDEX.len() + if card { k.facts.len() } else { 0 }
    };
    let mut take = if card {
        refs.len()
    } else if describe {
        0
    } else {
        q.get("take").map(count).transpose()?.unwrap_or(8)
    };
    let mut fan = 0;
    if let Some(ex) = q.get("expand") {
        let ex = ex.as_object().filter(|x| !x.is_empty()).ok_or(INVALID)?;
        if ex.len() > 2 {
            return Err(EXPENSIVE);
        }
        for (r, v) in ex {
            keys(v, "select take")?;
            let (other, max) = target(k, r)?;
            let n = count(&v["take"])?;
            if n > max {
                return Err(EXPENSIVE);
            }
            leaves += select(&v["select"], other, true)?;
            fan += n;
            c.kinds.insert(other.name);
        }
    }
    if leaves > 32 || take * fan > 32 {
        return Err(EXPENSIVE);
    }
    let sides = if diff { 2 } else { 1 };
    let unit = if card {
        if q.get("select").is_some() {
            640
        } else if k.name == "machine" {
            2048
        } else {
            1000
        }
    } else if diff {
        960
    } else {
        320
    } + fan * 640;
    if !card && !describe && facet.is_none() {
        take = take.min(6144 / (unit + 1))
    }
    if !describe && take == 0 {
        return Err(EXPENSIVE);
    }
    c.bytes = if describe {
        2048
    } else if facet.is_some() {
        8192
    } else {
        (if card { 2 } else { 2048 }) + take * (unit + 1)
    };
    if c.bytes > 8192 {
        return Err(EXPENSIVE);
    }
    c.expanded = take * fan;
    c.heavy = usize::from(!describe && facet.is_some());
    c.cards = if card { take } else { 0 };
    c.rows = if refs.is_empty() { take * sides } else { 0 };
    let matched = q["where"]["ref"]
        .as_array()
        .map_or(take, |a| a.len().max(take));
    c.nodes = matched * sides + c.expanded + c.heavy;
    if !card && !describe {
        q["take"] = json!(take)
    }
    let mut canonical = q.clone();
    if canonical
        .as_object_mut()
        .unwrap()
        .remove("cursor")
        .is_some()
    {
        c.page = true
    }
    let hash = digest(&canonical);
    Ok(Plan {
        q,
        kind: k,
        refs,
        take,
        cost: c,
        hash,
        inputs: Default::default(),
    })
}

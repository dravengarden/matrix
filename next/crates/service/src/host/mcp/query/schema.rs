use super::*;

pub(super) fn facets(k: &Kind) -> BTreeSet<&'static str> {
    k.facets.iter().copied().collect()
}
pub(super) fn facet_leaf(f: &str, path: &str) -> bool {
    f == "stream" && matches!(path, "position" | "status")
}
fn title(k: &Kind) -> String {
    format!("{}{}", k.name[..1].to_uppercase(), &k.name[1..])
}
fn stubs(k: &Kind, profile: Profile) -> String {
    let n = title(k);
    let fields = k
        .facts
        .iter()
        .map(|(s, t)| format!("{s}?:{t}"))
        .collect::<Vec<_>>()
        .join(";");
    let paths = INDEX
        .iter()
        .map(|s| format!("'{s}'"))
        .chain(k.facts.iter().map(|(s, _)| format!("'facts.{s}'")))
        .collect::<Vec<_>>()
        .join("|");
    let expand = k
        .links
        .iter()
        .filter(|(name, _)| profile.allows(name))
        .map(|(s, cap)| {
            format!(
                "{s}?:{{select:{}Select[],take:{}}}",
                title(kind(s).unwrap()),
                (1..=*cap)
                    .map(|n| n.to_string())
                    .collect::<Vec<_>>()
                    .join("|")
            )
        })
        .collect::<Vec<_>>()
        .join(";");
    let expanded_fields = k
        .links
        .iter()
        .filter(|(name, _)| profile.allows(name))
        .map(|(s, _)| format!("{s}?:{}Card[]", title(kind(s).unwrap())))
        .collect::<Vec<_>>()
        .join(";");
    let expanded_prop = if expanded_fields.is_empty() {
        String::new()
    } else {
        format!(",expand?:{{{expanded_fields}}}")
    };
    let link = if !expand.is_empty() {
        format!("&{{link?:{{rel:keyof {n}Expand,where:{{[P in keyof {n}Index]?:Predicate}}}}}}")
    } else {
        String::new()
    };
    let index = INDEX
        .iter()
        .map(|s| format!("{s}:string"))
        .collect::<Vec<_>>()
        .join(";");
    format!(
        "type {n}Index={{{index}}}\ntype {n}Card={n}Index&{{api_rev:'{REV}',view_rev:string,live_rev?:string,facts:{{{fields}}},links:string[],facets:object,actions:string[]{expanded_prop}}}\ntype {n}Where={{[P in keyof {n}Index]?:Predicate}}{link}\ntype {n}Select={paths}\ntype {n}Expand={{{expand}}}\n"
    )
}
pub(super) fn describe(p: &Plan, profile: Profile) -> Result<Value> {
    let k = p.kind;
    if p.q["describe"] == "domains" {
        return Ok(json!(
            KINDS
                .iter()
                .filter(|k| profile.allows(k.name))
                .map(|k| k.name)
                .collect::<Vec<_>>()
                .join(" ")
        ));
    }
    let mut tree = json!({});
    let facet = p.q["facet"].as_str();
    let (text, cap) = if let Some(f) = facet {
        if f == "stream" {
            tree = json!({"position":"number","status":"string"})
        }
        (
            format!(
                "type {}Facet={}\n// {f} take 1..32, 8192 bytes",
                title(k),
                tree
            ),
            2048,
        )
    } else {
        for name in INDEX {
            tree[*name] = json!("string")
        }
        for (name, t) in k.facts {
            tree["facts"][*name] = json!(t)
        }
        (
            format!(
                "{}// facets {}\n// sources live\n// limits take 8/32, bulk 8, leaves 32, expand 1 hop, 8192 bytes",
                stubs(k, profile),
                facets(k).into_iter().collect::<Vec<_>>().join(" ")
            ),
            1536,
        )
    };
    let (text, cap) = if let Some(ptr) = p.q["pointer"].as_str() {
        (tree.pointer(ptr).ok_or("unknown_field")?.to_string(), 512)
    } else {
        (text, cap)
    };
    if text.len() > cap {
        return Err(EXPENSIVE);
    }
    Ok(json!(text))
}

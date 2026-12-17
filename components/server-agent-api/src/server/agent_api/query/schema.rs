use super::*;
use cowboy::portolan::cards::sections;

pub(super) fn facets(k: &Kind) -> BTreeSet<&'static str> {
    k.facets
        .iter()
        .copied()
        .chain(sections(k.name).filter_map(|s| s.key.split('.').nth(1)))
        .collect()
}
pub(super) fn facet_leaf(k: &Kind, f: &str, path: &str) -> bool {
    match f {
        "quota_pools" => matches!(path, "ids" | "more"),
        "bindings" => matches!(path, "agent" | "revision"),
        "usage" => matches!(path, "sessions" | "bindings"),
        "stream" => matches!(path, "position" | "status"),
        "placement" => matches!(
            path,
            "agent_mode"
                | "hosts_projects"
                | "required_filters"
                | "preferences"
                | "site_roles"
                | "evidence_freshness"
                | "profile"
        ),
        "eligibility" => matches!(
            path,
            "state"
                | "selectable"
                | "reasons"
                | "unmet_gates"
                | "manual_only"
                | "tool_only"
                | "live_facts"
        ),
        "budget" => matches!(
            path,
            "applicable_limits"
                | "settled"
                | "reserved"
                | "unknown"
                | "remaining"
                | "pools"
                | "admission_counts"
                | "live_cutover_enabled"
        ),
        "projects" => matches!(path, "id" | "machine"),
        "environment" => matches!(
            path,
            "covered"
                | "reason"
                | "profile"
                | "toolchain"
                | "limits_enforced"
                | "limits"
                | "memory_peak_mib"
                | "out_of_memory_kills"
                | "outside_limits"
                | "isolated"
                | "security_boundary"
                | "overridden"
                | "document"
                | "revision"
                | "writable"
        ),
        _ => path.rsplit_once('.').is_some_and(|(field, leaf)| {
            (matches!(leaf, "effective" | "activation")
                || k.name == "service" && leaf == "persisted"
                || k.name == "machine" && matches!(leaf, "declared" | "observed_at_ms"))
                && sections(k.name).any(|s| {
                    s.key.split_once('.').is_some_and(|(_, key)| {
                        key == format!("{f}.{field}")
                            || f == "declared_budgets"
                                && field.contains("budget")
                                && key.ends_with(&format!(".{field}"))
                    })
                })
        }),
    }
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
/// What a project asks for, or what a session runs with.
fn environment(workspace: bool) -> Value {
    if workspace {
        json!({
            "document": "string|null, edit with admission.profile_plan kind project_environment",
            "revision": "number|null",
            "profile": "standard|heavy-build|host-admin",
            "toolchain": "{kind:auto|host}",
            "access": "string[], names the Machine grants to an isolated session",
            "write": "string[], further directories an isolated session may change",
            "limits": "{memory_mib,cpu_weight,tasks_max}, requested; the Machine may lower them",
            "overridden": "string[]",
            "writable": "boolean",
            "access_writable": "boolean, for host-admin, access and write"
        })
    } else {
        json!({
            "covered": "boolean",
            "reason": "string",
            "profile": "standard|heavy-build|host-admin",
            "toolchain": "{kind:host|nix,state:pending|ready|active|failed|stale,reason,dropped}",
            "overridden": "string[]",
            "limits_enforced": "boolean",
            "limits": "{memory_mib,cpu_weight,tasks_max}",
            "memory_peak_mib": "number",
            "out_of_memory_kills": "number",
            "outside_limits": "string[]",
            "isolated": "boolean, whether only listed paths can be changed",
            "access": "string[], granted names",
            "write": "string[], the project's own further directories; write_total when shortened",
            "machine_writable": "number, caches the Machine keeps writable",
            "security_boundary": "boolean, false: isolation stops accidents only"
        })
    }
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
        for s in sections(k.name) {
            if let Some((section, key)) = s.key.split_once('.').and_then(|(_, p)| p.split_once('.'))
                && (section == f || f == "declared_budgets" && key.contains("budget"))
            {
                *eval::path_mut(&mut tree, key) =
                    json!({"type":s.value_type,"activation":format!("{:?}",s.activation)});
            }
        }
        if f == "placement" {
            tree = if k.name == "workspace" {
                json!({
                    "agent_mode": "string",
                    "hosts_projects": "boolean",
                    "required_filters": "object",
                    "preferences": "object[]",
                    "site_roles": "object",
                    "evidence_freshness": "object",
                    "profile": "object|null"
                })
            } else {
                json!({
                    "required_filters": "object",
                    "preferences": "object[]",
                    "site_roles": "object",
                    "evidence_freshness": "object",
                    "profile": "object|null"
                })
            };
        }
        if f == "eligibility" {
            tree = json!({
                "state": "string",
                "selectable": "boolean",
                "reasons": "string[]",
                "unmet_gates": "string[]",
                "manual_only": "boolean",
                "tool_only": "boolean",
                "live_facts": "object"
            });
        }
        if f == "budget" {
            tree = json!({
                "applicable_limits": "object",
                "settled": "number",
                "reserved": "number",
                "unknown": "number",
                "remaining": "number",
                "pools": "object[]",
                "admission_counts": "object",
                "live_cutover_enabled": "boolean"
            });
        }
        if f == "projects" {
            tree = json!({"id":"string","machine":"string"})
        }
        if f == "quota_pools" {
            tree = json!({"ids":"string[]","more":"boolean"})
        }
        if f == "bindings" {
            tree = json!({"agent":"string","revision":"number"})
        }
        if f == "usage" {
            tree = json!({"sessions":"number","bindings":"number"})
        }
        if f == "environment" {
            tree = environment(k.name == "workspace");
        }
        if f == "stream" {
            tree = json!({"position":"number","status":"string"})
        }
        let observation = if k.name == "machine" {
            "; Hello snapshot: declared, effective (CLI capacity), observed_at_ms"
        } else {
            ""
        };
        (
            format!(
                "type {}Facet={}\n// {f} take 1..32, 8192 bytes{observation}",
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
        let sources = if matches!(k.name, "agent" | "route") {
            "live accepted main proposal/<name> commit:<oid>"
        } else {
            "live"
        };
        (
            format!(
                "{}// facets {}\n// sources {sources}\n// limits take 8/32, bulk 8, leaves 32, expand 1 hop, 8192 bytes",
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
pub(super) fn declarations(profile: Profile) -> String {
    let mut d = String::from(include_str!("core.d.ts"));
    let mut methods = String::new();
    let mut types = String::new();
    for k in KINDS.iter().filter(|k| profile.allows(k.name)) {
        d.push_str(&stubs(k, profile));
        let n = title(k);
        let key = k.name;
        d.push_str(&format!("type {n}Find=Page&{{where?:{n}Where,select?:(keyof {n}Index)[],expand?:{n}Expand}}\ntype {n}Get=Page&({{ref:string|string[],select?:{n}Select[],expand?:{n}Expand,ifRev?:string,facet?:never}}|{{ref:string,facet:string,select?:string[],since?:number}})\n"));
        let expanded_fields = k
            .links
            .iter()
            .filter(|(name, _)| profile.allows(name))
            .map(|(s, _)| format!("{s}?:{}Card[]", title(kind(s).unwrap())))
            .collect::<Vec<_>>()
            .join(";");
        let find_item = if expanded_fields.is_empty() {
            format!("{n}Index")
        } else {
            format!("{n}Index&{{expand?:{{{expanded_fields}}}}}")
        };
        types.push_str(&format!(
            "{key}:{{index:{find_item},card:{n}Card,find:{n}Find,get:{n}Get}};"
        ));
        methods.push_str(&format!("{key}:{{find<Q extends {n}Find={{}}>(q?:Q):Promise<FindResult<Q,{find_item}>>;get<Q extends {n}Get|string>(q:Q):Promise<GetResult<Q,{n}Card>>;diff(q:Diff):Promise<any>;describe(q?:Detail):Promise<string>;[key:string]:any}};"));
    }
    d.push_str(&format!("type Registry={{{types}}};declare const matrix:Queries&{{describe(kind?:Kind|(Detail&{{kind:Kind}}),options?:Detail|string):Promise<string>;{methods}[key:string]:any}};declare const cowboy:typeof matrix;"));
    d
}

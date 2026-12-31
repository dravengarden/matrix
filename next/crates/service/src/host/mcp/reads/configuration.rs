use super::*;
use sha2::{Digest, Sha256};
family!(
    "configuration",
    ["configuration.read"],
    |_: &Door| true,
    r#"export interface Cowboy{configuration: {read(scope:"service"|"session"|"tools"|"mcp",q?:Selection&{session_id?:string}):Promise<Selected&{revision:string}>}}
// service: public settings; session: options+prefs; tools: policy; mcp: bindings+readiness.
// Same owner, no wake; typed prefs, not raw settings.
"#
);

fn canonical_digest(value: &serde_json::Value) -> String {
    fn sorted(value: &serde_json::Value) -> serde_json::Value {
        match value {
            serde_json::Value::Object(fields) => {
                let mut keys: Vec<_> = fields.keys().collect();
                keys.sort();
                serde_json::Value::Object(
                    keys.into_iter()
                        .map(|key| (key.clone(), sorted(&fields[key])))
                        .collect(),
                )
            }
            serde_json::Value::Array(values) => {
                serde_json::Value::Array(values.iter().map(sorted).collect())
            }
            other => other.clone(),
        }
    }
    let bytes = serde_json::to_vec(&sorted(value)).expect("JSON value serializes");
    format!("sha256:{:x}", Sha256::digest(bytes))
}
fn read(r: &Reader, _: &str, args: &Value) -> Read {
    const S: &str = "invalid_argument: scope must be service, session, tools or mcp";
    only_keys(
        args,
        &[
            "scope",
            "session_id",
            "path",
            "offset",
            "limit",
            "chars",
            "describe",
        ],
    )?;
    let scope = args["scope"].as_str().ok_or(S)?;
    let d = r.door;
    let value = if scope == "service" {
        if args.get("session_id").is_some() {
            return Err("invalid_argument: omit session_id with scope:service".into());
        }
        d.sources.service.clone()
    } else {
        let id = if args.get("session_id").is_some() {
            arg_str(args, "session_id")?
        } else {
            &d.binding.launch.session_id
        };
        let reg = registration(r.tx, id)
            .map_err(|_| "unavailable")?
            .filter(|v| v["owner"]["Person"] == r.owner)
            .ok_or("not_found")?;
        let view = binding(r.tx, id)
            .map_err(|_| "unavailable")?
            .filter(|v| !v.binding.launch.system && reg["provider"] == v.binding.launch.provider)
            .ok_or("not_found")?;
        let l = &view.binding.launch;
        match scope {
            "session" => d
                .root
                .observed_options(r.tx, id, &l.provider, &l.provider_version)
                .map_err(|_| "unavailable")?,
            "tools" => d
                .root
                .call_policy(r.tx, id, r.owner, &l.provider, d.policy.limits.open)
                .map_err(|_| "unavailable")?,
            "mcp" => {
                json!({"session_id":id,"extensions":l.extensions,"connected":(view.binding==d.binding).then_some(true)})
            }
            _ => return Err(S.into()),
        }
    };
    Ok(
        json!({"scope":scope,"revision":canonical_digest(&value),"page":json_reads::select(&value,args)?}),
    )
}

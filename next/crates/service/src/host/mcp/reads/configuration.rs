use super::*;
use sha2::{Digest, Sha256};
family!(
    "configuration",
    ["configuration.read", "configuration.schema"],
    |_: &Door| true,
    r#"export interface Cowboy{configuration: {
schema(scope:"service"|"device",q?:Selection):Promise<Selected&{scope:string;storage:"config_file"}>;
read(scope:"service"|"session"|"tools"|"mcp",q?:Selection&{session_id?:string}):Promise<Selected&{revision:string}>}}
// schema: everyday Service limits and Device capacity. /fields contains the registered TOML values.
// File values are bounded by deployment policy. No file override means the launch settings apply.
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
// Use the same registry for discovery and reads. Only publish the everyday
// fields wired into this Service and the Machine capacity controls.
fn public_fields(mut value: Value, scope: matrix_config::Scope) -> Value {
    use matrix_config::{Scope, schema as keys};
    let allowed: &[&str] = match scope {
        Scope::Service => &[
            keys::SESSIONS_HIBERNATE_AFTER.path,
            keys::ACCOUNT_MAX_SESSIONS.path,
            keys::ACCOUNT_MAX_TURNS.path,
            keys::ACCOUNT_MAX_STARTS_PER_HOUR.path,
            keys::CALLS_MAX_ACTIVE_PER_PARENT.path,
            keys::CALLS_MAX_CHILDREN_PER_PARENT.path,
            keys::CALLS_MAX_PER_HOUR_PER_PARENT.path,
            keys::CALLS_MAX_PER_HOUR.path,
        ],
        Scope::Device => &[keys::DEVICE_MAX_SESSIONS.path, keys::DEVICE_DRAINING.path],
    };
    if let Some(fields) = value["fields"].as_array_mut() {
        fields.retain(|f| f["key"].as_str().is_some_and(|key| allowed.contains(&key)));
    }
    value
}

fn read(r: &Reader, op: &str, args: &Value) -> Read {
    use matrix_config::Scope;
    if op == "configuration.schema" {
        only_keys(
            args,
            &["scope", "path", "offset", "limit", "chars", "describe"],
        )?;
        let scope = match args["scope"].as_str() {
            Some("service") => Scope::Service,
            Some("device") => Scope::Device,
            _ => return Err("invalid_argument: scope must be service or device".into()),
        };
        let mut schema = public_fields(matrix_config::json_schema(scope), scope);
        schema["file"] = json!(format!(
            "matrix-{}.toml",
            args["scope"].as_str().unwrap_or_default()
        ));
        return Ok(
            json!({"scope":scope,"storage":"config_file","page":json_reads::select(&schema,args)?}),
        );
    }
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
        let current = d.sources.everyday.handle().current();
        let mut service = d.sources.service.clone();
        if !service.is_object() {
            service = json!({});
        }
        let mut live = public_fields(current.to_json(), Scope::Service);
        service["fields"] = live["fields"].take();
        service["scope"] = json!("service");
        let idle = matrix_config::schema::SESSIONS_HIBERNATE_AFTER;
        if current.source(idle.path) == Some(matrix_config::Source::File) {
            service["idle_hibernate_ms"] = json!(current.get(&idle).as_millis());
        }
        service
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

#[tokio::test]
async fn schema_names_only_supported_settings_and_uses_the_live_handle() -> anyhow::Result<()> {
    use crate::host::mcp::sessions::tests::{fixture_of, invoke};
    let (_dir, mut door) = fixture_of("mine")?;
    door.sources = std::sync::Arc::new(Sources {
        owner: "me".into(),
        service: json!({"folders":true}),
        ..Default::default()
    });
    for (scope, key) in [
        ("service", "sessions.hibernate_after"),
        ("device", "capacity.max_sessions"),
    ] {
        let answer = invoke(
            &door,
            "configuration.schema",
            json!({"scope":scope,"path":"/fields"}),
        )
        .await;
        let fields = answer["value"]["page"]["data"]
            .as_array()
            .expect("field list");
        assert!(fields.iter().any(|f| f["key"] == key));
        assert!(
            fields
                .iter()
                .all(|f| f["key"] != "auth.pinned_custody_allowed"
                    && f["key"] != "accounts.native_claude_login")
        );
    }
    let answer = invoke(
        &door,
        "configuration.read",
        json!({"scope":"service","path":"/fields"}),
    )
    .await;
    assert!(
        answer["value"]["page"]["data"]
            .as_array()
            .is_some_and(|fields| fields.iter().any(|f| f["key"] == "calls.max_per_hour"))
    );
    let change = matrix_config::check_text(
        matrix_config::Scope::Service,
        "schema = 1\n[sessions]\nhibernate_after = \"12m\"\n",
        None,
    );
    assert!(door.sources.everyday.handle().reload(&change).is_some());
    let live = invoke(
        &door,
        "configuration.read",
        json!({"scope":"service","path":"/idle_hibernate_ms"}),
    )
    .await;
    assert_eq!(live["value"]["page"]["data"], 720000);
    assert_ne!(live["value"]["revision"], answer["value"]["revision"]);
    Ok(())
}

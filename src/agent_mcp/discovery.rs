//! A single resident catalog, with legacy initialization and stateless
//! 2026-07-28 discovery over the same frozen session surface.

use std::sync::LazyLock;

use blitz_discovery::ToolCatalog;
use blitz_protocol::rmcp::model::{CacheScope, ServerConfig};
use serde_json::{Value, json};

use super::{
    EXECUTE_DESCRIPTION, INSTRUCTIONS, PROTOCOL_VERSIONS, READ_DESCRIPTION, RECEIPT_DESCRIPTION,
    RESIDENT_BUDGET, STATUS_DESCRIPTION, Surface,
};

const TTL_MS: u64 = 300_000;
// Each spelling has the original compact budget. Both are advertised
// during the transition, with identical contracts and guarded dispatch.

fn tool_definitions(actions: bool) -> Vec<Value> {
    let mut tools = vec![
        json!({
            "name": "matrix_status",
            "description": STATUS_DESCRIPTION,
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false},
            "outputSchema": {"type":"object","properties":{
                "api":{"type":"string"}, "revision":{"type":"string"},
                "blitz_manifest_revision":{"type":"string"}, "session":{"type":"object"},
                "actions":{"type":"boolean"}, "calls":{"type":"object"}
            }},
            "annotations": {"readOnlyHint": true, "openWorldHint": false},
        }),
        json!({
            "name": "matrix_read",
            "description": READ_DESCRIPTION,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "code": {"type": "string", "description":"Read program or module."},
                    "help": {"type":"string","description":"Topic(s) or operation; instead of code."},
                    "language": {"type":"string","enum": ["ts", "js"],"description":"Source language."},
                    "format": {"type":"string","enum": ["body", "module"],"description":"Program format."},
                    "timeout_ms": {"type": "integer", "minimum": 1, "maximum": 60000,"description":"Deadline in milliseconds."},
                },
                "additionalProperties": false,
            },
            "annotations": {"readOnlyHint": true, "openWorldHint": false},
        }),
    ];
    if actions {
        tools.extend([
            json!({
                "name":"matrix_execute","description":EXECUTE_DESCRIPTION,
                "inputSchema":{"type":"object","properties":{
                    "action":{"type":"string","description":"Action name from help."},
                    "arguments":{"type":"object","description":"Action-specific input."},
                    "operation":{"type":"string","description":"Stable operation ID."}
                },"required":["action","arguments","operation"],"additionalProperties":false},
                "annotations":{"readOnlyHint":false,"destructiveHint":true,"idempotentHint":true,"openWorldHint":true}
            }),
            json!({
                "name":"matrix_receipt","description":RECEIPT_DESCRIPTION,
                "inputSchema":{"type":"object","properties":{
                    "domain":{"type":"string","description":"Receipt domain from help."},
                    "operation":{"type":"string","description":"Original operation ID."}
                },"required":["domain","operation"],"additionalProperties":false},
                "outputSchema":{"type":"object","properties":{
                    "status":{"type":"string"}, "state":{"type":"string"}, "call_id":{"type":"string"}
                }},
                "annotations":{"readOnlyHint":true,"openWorldHint":false}
            }),
        ]);
    }
    let canonical = tools.clone();
    for mut tool in canonical {
        let name = tool["name"].as_str().expect("resident name");
        tool["name"] = json!(name.replacen("matrix_", "cowboy_", 1));
        tools.push(tool);
    }
    tools
}

fn catalog(actions: bool) -> &'static ToolCatalog {
    static ALL: LazyLock<ToolCatalog> = LazyLock::new(|| validated_catalog(true));
    static READ_ONLY: LazyLock<ToolCatalog> = LazyLock::new(|| validated_catalog(false));
    if actions { &ALL } else { &READ_ONLY }
}

/// Bytes of the resident tool definitions and initialization instructions
/// advertised by the Matrix MCP shim.
pub fn resident_footprint() -> (usize, usize) {
    static FOOTPRINT: LazyLock<(usize, usize)> =
        LazyLock::new(|| (catalog_bytes(catalog(true)), INSTRUCTIONS.len()));
    *FOOTPRINT
}

fn catalog_bytes(catalog: &ToolCatalog) -> usize {
    serde_json::to_vec(catalog.tools())
        .expect("tool JSON")
        .len()
}

fn validated_catalog(actions: bool) -> ToolCatalog {
    let catalog = ToolCatalog::from_wire(&tool_definitions(actions), RESIDENT_BUDGET)
        .expect("Matrix resident tool definitions must be valid MCP");
    let size = catalog_bytes(&catalog) + INSTRUCTIONS.len();
    assert!(
        size < RESIDENT_BUDGET,
        "resident tool definitions exceed budget"
    );
    catalog
}

pub(super) fn list_tools(surface: &Surface) -> Value {
    if !surface.enabled {
        return json!({"tools":[]});
    }
    json!({"tools": catalog(surface.actions).tools()})
}

fn capabilities(surface: &Surface) -> Value {
    let mut value = json!({"tools": {}, "resources": {}});
    if surface.enabled {
        value["prompts"] = json!({});
        value["extensions"] = json!({"io.modelcontextprotocol/skills": {}});
    }
    value
}

pub(super) fn initialize(params: &Value, surface: &Surface) -> Value {
    let version = params["protocolVersion"]
        .as_str()
        .filter(|version| PROTOCOL_VERSIONS.contains(version))
        .unwrap_or(PROTOCOL_VERSIONS[0]);
    // Legacy clients still consume these extension indicators. The modern
    // profile does not advertise experimental capabilities.
    let mut experimental = json!({
        "cowboyCommands": {"enabled": surface.commands},
        "cowboyOrchestrator": {"accepted": surface.orchestrator_accepted},
        "cowboySubagents": {"enabled": surface.subagents_enabled, "worktrees": surface.subagents_worktrees},
        "cowboySwarm": {"enabled": surface.swarm_enabled},
        "cowboyWorkflows": {"enabled": surface.workflows_enabled}
    });
    if let Some(assigned) = surface.launch_profile.profile.as_deref() {
        experimental["cowboyMcpProfile"] = json!({
            "profile": "v2_compact",
            "assigned_profile": assigned,
            "catalog_digest": surface.launch_profile.catalog_digest,
        });
    }
    let mut capabilities = capabilities(surface);
    capabilities["experimental"] = experimental;
    json!({
        "protocolVersion": version,
        "capabilities": capabilities,
        "serverInfo": {"name":"matrix","version":env!("CARGO_PKG_VERSION")},
        "instructions": if surface.enabled { INSTRUCTIONS } else { "" },
    })
}

pub(super) fn discover(surface: &Surface) -> Result<Value, (i64, String)> {
    let config: ServerConfig = blitz_protocol::from_json(json!({
        "protocolVersion": blitz_protocol::VERSION,
        "capabilities": capabilities(surface),
        "serverInfo": {"name":"matrix","version":env!("CARGO_PKG_VERSION")},
        "instructions": if surface.enabled { INSTRUCTIONS } else { "" },
    }))
    .map_err(|_| discovery_error())?;
    let result = blitz_discovery::discover(config, TTL_MS, CacheScope::Private)
        .map_err(|_| discovery_error())?;
    blitz_protocol::to_json(&result).map_err(|_| discovery_error())
}

fn discovery_error() -> (i64, String) {
    (-32603, "discovery unavailable; retry server/discover or use tools/list in the connected Matrix session".into())
}

/// A v2 client carries its version in each request, not in transport state.
/// The legacy initialize/list wire remains usable by existing providers.
pub(super) fn complete_modern_result(method: &str, params: &Value, result: &mut Value) {
    if params["_meta"]["io.modelcontextprotocol/protocolVersion"] != blitz_protocol::VERSION {
        return;
    }
    let ttl = match method {
        "tools/list"
        | "resources/list"
        | "resources/templates/list"
        | "skills/list"
        | "skills/get"
        | "prompts/list" => Some(TTL_MS),
        "resources/read" => Some(0),
        "tools/call" | "prompts/get" | "ping" => None,
        // server/discover already uses the typed modern result.
        _ => return,
    };
    result["resultType"] = json!("complete");
    if let Some(ttl) = ttl
        && let Some(map) = result.as_object_mut()
    {
        map.entry("ttlMs").or_insert(json!(ttl));
        map.entry("cacheScope").or_insert(json!("private"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blitz_security::{AuditOptions, ToolBehavior, audit_tools};

    #[test]
    fn resident_tools_and_compatibility_aliases_pass_static_audit_and_budget() {
        let tools = list_tools(&Surface::from(true));
        let tools = tools["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 8);
        let names: Vec<_> = tools
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "cowboy_execute",
                "cowboy_read",
                "cowboy_receipt",
                "cowboy_status",
                "matrix_execute",
                "matrix_read",
                "matrix_receipt",
                "matrix_status",
            ]
        );
        let mut options = AuditOptions::default();
        for name in ["cowboy_execute", "matrix_execute"] {
            options.behaviors.insert(
                name.into(),
                ToolBehavior {
                    writes: true,
                    deletes: true,
                    idempotent: true,
                    open_world: true,
                },
            );
        }
        for (legacy, canonical) in tools[..4].iter().zip(&tools[4..]) {
            let mut canonical = canonical.clone();
            canonical["name"] = legacy["name"].clone();
            assert_eq!(legacy, &canonical);
        }
        let canonical_size = serde_json::to_vec(&tools[4..]).unwrap().len() + INSTRUCTIONS.len();
        assert!(
            canonical_size < RESIDENT_BUDGET / 2,
            "{canonical_size} bytes"
        );
        let findings = audit_tools(tools, &options);
        assert!(findings.is_empty(), "{findings:?}");
        let bytes = serde_json::to_vec(tools).unwrap().len() + INSTRUCTIONS.len();
        assert!(bytes < RESIDENT_BUDGET, "{bytes} bytes");
    }

    #[test]
    fn stateless_discovery_is_valid_and_private() {
        for enabled in [false, true] {
            let value = discover(&Surface::from(enabled)).unwrap();
            assert_eq!(
                initialize(&json!({}), &Surface::from(enabled))["serverInfo"]["name"],
                "matrix"
            );
            assert_eq!(value["supportedVersions"], json!([blitz_protocol::VERSION]));
            assert_eq!(value["ttlMs"], TTL_MS);
            assert_eq!(value["cacheScope"], "private");
            assert_eq!(
                value["instructions"],
                if enabled { INSTRUCTIONS } else { "" }
            );
            assert!(value["capabilities"].get("experimental").is_none());
            blitz_protocol::profile::check("core", "DiscoverResult", &value).unwrap();
        }
    }
}

//! Which MCP revision an opened server speaks. The relay and the native bridge
//! use the initialize-based binding contract; a server of revision 2026-07-28
//! has no handshake, so this Machine answers it and sends every request with
//! its own version and capabilities instead.
//!
//! <https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning>
use std::collections::HashSet;
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use serde_json::{Value, json};

use super::McpServerSelection;

pub(super) const STATELESS_VERSION: &str = "2026-07-28";
/// Assumed for a client that names no version.
const BINDING_VERSION: &str = "2025-06-18";
/// A server of an earlier revision may stay silent on an unknown request.
pub(super) const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const DISCOVER_ID: &str = "matrix-discover";
const UNSUPPORTED_VERSION: i64 = -32022;

const VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";
const CAPABILITIES_KEY: &str = "io.modelcontextprotocol/clientCapabilities";
const CLIENT_KEY: &str = "io.modelcontextprotocol/clientInfo";
const SERVER_KEY: &str = "io.modelcontextprotocol/serverInfo";

/// The era belongs to a signed generation, so a known handshake server is
/// never probed again by this process.
static HANDSHAKE: std::sync::LazyLock<parking_lot::Mutex<HashSet<(String, String)>>> =
    std::sync::LazyLock::new(Default::default);

fn generation(server: &McpServerSelection) -> (String, String) {
    (server.plugin_id.clone(), server.generation_digest.clone())
}

pub(super) fn known_handshake(server: &McpServerSelection) -> bool {
    HANDSHAKE.lock().contains(&generation(server))
}

pub(super) fn remember_handshake(server: &McpServerSelection) {
    let mut known = HANDSHAKE.lock();
    // Installed generations are few; this only bounds a pathological churn.
    if known.len() >= 256 {
        known.clear();
    }
    known.insert(generation(server));
}

pub(super) fn discover() -> Value {
    stateless_request(&json!({"jsonrpc":"2.0","id":DISCOVER_ID,"method":"server/discover"}))
}

/// The request as a stateless server receives it. The version and capability
/// fields are this client's: one from the caller is replaced.
pub(super) fn stateless_request(message: &Value) -> Value {
    let mut message = message.clone();
    if !message["params"].is_object() {
        message["params"] = json!({});
    }
    let params = &mut message["params"];
    if !params["_meta"].is_object() {
        params["_meta"] = json!({});
    }
    params["_meta"][VERSION_KEY] = json!(STATELESS_VERSION);
    params["_meta"][CAPABILITIES_KEY] = json!({});
    params["_meta"][CLIENT_KEY] = json!({"name":"matrix-binding","version":"1"});
    message
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Probe {
    /// A `DiscoverResult` naming the stateless revision, with its identity.
    Stateless(Value),
    /// Another answer: an earlier revision on a process that still runs.
    Handshake,
}

/// Classify the answer to [`discover`]. A server that speaks per-request
/// versions but shares none with this client is an error, not a fallback.
pub(super) fn classify(response: &Value) -> Result<Probe> {
    if let Some(error) = response.get("error") {
        if error["code"] != UNSUPPORTED_VERSION {
            return Ok(Probe::Handshake);
        }
        let supported = error["data"]["supported"].as_array();
        ensure!(
            supported.is_some_and(|versions| versions.iter().any(|version| {
                version
                    .as_str()
                    .is_some_and(|version| crate::agent_mcp::PROTOCOL_VERSIONS.contains(&version))
            })),
            "MCP server supports no protocol version this Machine speaks"
        );
        return Ok(Probe::Handshake);
    }
    let result = &response["result"];
    let complete = result
        .get("resultType")
        .is_none_or(|kind| kind == "complete");
    let stateless = result["supportedVersions"]
        .as_array()
        .is_some_and(|versions| versions.iter().any(|version| version == STATELESS_VERSION));
    if complete && stateless && result["capabilities"].is_object() {
        return Ok(Probe::Stateless(result["_meta"][SERVER_KEY].clone()));
    }
    Ok(Probe::Handshake)
}

/// What the client's `initialize` gets from a server without a handshake.
pub(super) fn initialized(message: &Value, server: &McpServerSelection, identity: &Value) -> Value {
    let version = message["params"]["protocolVersion"]
        .as_str()
        .unwrap_or(BINDING_VERSION);
    let identity = if identity["name"].is_string() && identity["version"].is_string() {
        json!({"name":identity["name"],"version":identity["version"]})
    } else {
        json!({"name":server.plugin_id,"version":"unknown"})
    };
    json!({"jsonrpc":"2.0","id":message["id"],"result":{
        "protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":identity
    }})
}

/// A stateless result as the binding contract carries it. A server that asks
/// for input did not finish, and no client of a binding can provide it.
pub(super) fn handshake_response(mut response: Value) -> Result<Value> {
    let Some(result) = response.get_mut("result") else {
        return Ok(response);
    };
    let result = result.as_object_mut().context("invalid MCP result")?;
    let kind = result.remove("resultType");
    if kind.as_ref().is_some_and(|kind| kind != "complete") {
        return Ok(json!({"jsonrpc":"2.0","id":response["id"],"error":{
            "code":-32603,"message":"MCP server needs input that this binding cannot provide"
        }}));
    }
    result.remove("ttlMs");
    result.remove("cacheScope");
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn discovered(result: &Value) -> Value {
        json!({"jsonrpc":"2.0","id":DISCOVER_ID,"result":result})
    }

    /// Shapes of the published 2026-07-28 discovery conformance vectors.
    #[test]
    fn discovery_follows_the_published_vectors() {
        assert_eq!(
            discover(),
            json!({"jsonrpc":"2.0","id":DISCOVER_ID,"method":"server/discover","params":{"_meta":{
                "io.modelcontextprotocol/protocolVersion":"2026-07-28",
                "io.modelcontextprotocol/clientCapabilities":{},
                "io.modelcontextprotocol/clientInfo":{"name":"matrix-binding","version":"1"}
            }}})
        );
        let identity = json!({"name":"example.test/sample","version":"2.0.0"});
        let result = json!({
            "resultType":"complete","ttlMs":60000,"cacheScope":"public",
            "supportedVersions":["2026-07-28"],
            "capabilities":{"tools":{"listChanged":true},"extensions":{"io.modelcontextprotocol/ui":{}}},
            "_meta":{"io.modelcontextprotocol/serverInfo":identity}
        });
        assert_eq!(
            classify(&discovered(&result)).unwrap(),
            Probe::Stateless(identity)
        );
        for (field, value) in [
            ("supportedVersions", json!(["2025-11-25"])),
            ("supportedVersions", json!("2026-07-28")),
            ("capabilities", Value::Null),
            ("resultType", json!("input_required")),
        ] {
            let mut other = result.clone();
            other[field] = value;
            assert_eq!(
                classify(&discovered(&other)).unwrap(),
                Probe::Handshake,
                "{field}"
            );
        }
    }

    #[test]
    fn only_a_recognized_version_error_refuses_the_handshake() {
        let error = |code: i64, data: Value| json!({"jsonrpc":"2.0","id":DISCOVER_ID,"error":{"code":code,"message":"no","data":data}});
        for code in [-32601, -32600, -32602, -32000] {
            assert_eq!(
                classify(&error(code, Value::Null)).unwrap(),
                Probe::Handshake
            );
        }
        assert_eq!(
            classify(&error(-32022, json!({"supported":["2025-06-18"]}))).unwrap(),
            Probe::Handshake
        );
        for data in [json!({"supported":["2027-03-30"]}), Value::Null] {
            assert!(classify(&error(-32022, data)).is_err());
        }
    }

    #[test]
    fn requests_carry_this_clients_version_and_results_lose_the_envelope() {
        let sent = stateless_request(
            &json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{
            "name":"read","arguments":{"a":1},"_meta":{
                "progressToken":7,"io.modelcontextprotocol/protocolVersion":"1900-01-01",
                "io.modelcontextprotocol/clientCapabilities":{"sampling":{}}
            }}}),
        );
        let meta = &sent["params"]["_meta"];
        assert_eq!(
            meta["io.modelcontextprotocol/protocolVersion"],
            "2026-07-28"
        );
        assert_eq!(
            meta["io.modelcontextprotocol/clientCapabilities"],
            json!({})
        );
        assert_eq!(meta["progressToken"], 7);
        assert_eq!(sent["params"]["arguments"], json!({"a":1}));
        assert_eq!(
            handshake_response(json!({"jsonrpc":"2.0","id":3,"result":{
                "resultType":"complete","ttlMs":1,"cacheScope":"private","content":[]}}))
            .unwrap(),
            json!({"jsonrpc":"2.0","id":3,"result":{"content":[]}})
        );
        let refused = handshake_response(
            json!({"jsonrpc":"2.0","id":3,"result":{"resultType":"input_required","inputRequests":{}}}),
        )
        .unwrap();
        assert_eq!(refused["error"]["code"], -32603);
        assert!(refused.get("result").is_none());
    }
}

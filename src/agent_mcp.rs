//! `matrix mcp`: a stdio MCP server for the agent of a Matrix session.
//!
//! It forwards each tool call as one gateway action and holds no connection
//! between calls, so an idle server costs nothing. Outside a Cowboy session,
//! it advertises no tools. A bound parent retains its small discovery surface
//! while its gateway starts; every operation still requires a live grant.

use serde_json::{Value, json};
use tokio::io::{
    AsyncBufReadExt as _, AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, BufReader,
};
use tokio::sync::Mutex;

use crate::managed_calls::cli::{exchange, wiring};
use crate::managed_calls::protocol::{Action, MAX_WAIT_MS};

// The resident tool surface. The on-demand SDK catalog behind it is served
// by the Controller (`matrix_server::agent_api`), so catalog edits do not
// recompile this crate.
pub const EXECUTE_DESCRIPTION: &str = "Perform one scoped Matrix action; discover arguments with matrix_read(help). action + arguments, and a stable operation ID for writes. Reuse identical input/ID after uncertainty; query matrix_receipt. Actions have individual receipts, never a cross-action transaction. Calls obey the session's Tools policy.";

pub const RECEIPT_DESCRIPTION: &str = "Resolve an uncertain action without running code. Supply its original operation and domain from live help. unknown does not prove failure; never retry under a new ID blindly.";

pub const STATUS_DESCRIPTION: &str = "This Matrix session in one call: status, queue/draft counts, placement, and whether managed agent calls are enabled. No arguments.";

pub const READ_DESCRIPTION: &str = "Read Matrix state and preferences. Pass help:'index', comma-batched help:'calls,review', or exact help:'review.start'; or code: body of async ({matrix}) => { CODE } (cowboy also works). TS/JS; <=16 calls, inline result <=16KiB, timeout_ms<=60000. Full SDK: cowboy://sdk/v1.";

pub const INSTRUCTIONS: &str = "Prefer Matrix MCP for Matrix state/control; CLI is a fallback. cowboy_* are compatibility aliases for matrix_*. Batch help (help:'calls,review' or exact help:'review.start'); reuse its revision. For calls.result pass {chars:12000} to minimize pagination. matrix_status needs no program.\nPresent reviewable resources, workspace documents and Markdown plans via docs.present (help:\"docs\" for active review guidance).\nKeep them session-bound rather than copying into standalone Drafts.";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct LaunchProfile {
    profile: Option<String>,
    catalog_digest: Option<String>,
    min_shim_version: Option<String>,
}

impl LaunchProfile {
    fn validate_shim_version(&self) -> bool {
        let Some(min_ver) = self.min_shim_version.as_deref() else {
            return true;
        };
        let Ok(required) = semver::Version::parse(min_ver) else {
            return false;
        };
        let Ok(current) = semver::Version::parse(env!("CARGO_PKG_VERSION")) else {
            return true;
        };
        current >= required
    }
}

/// Resolve the immutable Matrix MCP launch profile directly from the
/// authenticated `MATRIX_CALL_CONTEXT` or `MATRIX_SESSION_EXTENSIONS`
/// descriptor prepared before `matrix mcp` starts — never waiting on
/// `AgentStatus` so `tools/list` and `instructions` remain deterministic across
/// gateway startup delays or reconnects.
fn launch_profile_from_descriptors() -> LaunchProfile {
    if let Ok(w) = wiring()
        && w.cowboy_mcp_profile().is_some()
    {
        return LaunchProfile {
            profile: w.cowboy_mcp_profile().map(str::to_owned),
            catalog_digest: w.catalog_digest().map(str::to_owned),
            min_shim_version: w.min_shim_version().map(str::to_owned),
        };
    }
    if let Some(ext_path) =
        crate::config::compat::env_os("MATRIX_SESSION_EXTENSIONS", "COWBOY_SESSION_EXTENSIONS")
        && ext_path != "disabled"
        && std::path::Path::new(&ext_path).is_absolute()
        && let Ok(bytes) = std::fs::read(&ext_path)
        && bytes.len() <= 65_536
        && let Ok(val) = serde_json::from_slice::<Value>(&bytes)
        && let Some(cm) = val.get("cowboy_mcp").and_then(Value::as_object)
    {
        return LaunchProfile {
            profile: cm.get("profile").and_then(Value::as_str).map(str::to_owned),
            catalog_digest: cm
                .get("catalog_digest")
                .and_then(Value::as_str)
                .map(str::to_owned),
            min_shim_version: cm
                .get("min_shim_version")
                .and_then(Value::as_str)
                .map(str::to_owned),
        };
    }
    LaunchProfile::default()
}

pub const PROTOCOL_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const SDK_URI: &str = "cowboy://sdk/v1";
/// The original 4 KiB resident catalog plus its transition-compatible aliases.
pub const RESIDENT_BUDGET: usize = 8192;
const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
const MAX_IN_FLIGHT: usize = 16;

#[derive(clap::Args)]
pub struct McpArgs {
    /// Private Machine-prepared descriptor for an explicitly admitted MCP binding.
    #[arg(long, conflicts_with = "binding_capabilities")]
    pub binding: Option<std::path::PathBuf>,
    /// Report this exact CLI's native binding protocol without opening a gateway.
    #[arg(long)]
    pub binding_capabilities: bool,
}

mod binding;
mod discovery;
mod encoding;
pub use discovery::resident_footprint;
mod observation;
mod overflow;
mod problems;
mod skills;
pub use overflow::{OVERFLOW_ROOT, overflow_read_code, overflow_read_uri};

#[derive(Clone, Default)]
struct Surface {
    enabled: bool,
    actions: bool,
    commands: bool,
    orchestrator_accepted: bool,
    subagents_enabled: bool,
    subagents_worktrees: bool,
    swarm_enabled: bool,
    workflows_enabled: bool,
    launch_profile: LaunchProfile,
}

impl From<bool> for Surface {
    fn from(enabled: bool) -> Self {
        Self {
            enabled,
            actions: enabled,
            commands: false,
            orchestrator_accepted: false,
            subagents_enabled: false,
            subagents_worktrees: false,
            swarm_enabled: false,
            workflows_enabled: false,
            launch_profile: LaunchProfile::default(),
        }
    }
}

/// Discovery is not authorization. A new parent's gateway is reconciled only
/// after its worker is ready, which can depend on MCP initialization finishing.
/// Do not freeze a temporary absence into an empty tool set or wait for that
/// cycle here. Invalid local descriptors advertise nothing; a bound
/// parent keeps the stable surface through startup/reconnect and each call
/// re-reads its context and is authorized by the Controller.
fn available() -> Surface {
    let Some(path) = crate::config::compat::env_os("MATRIX_CALL_CONTEXT", "COWBOY_CALL_CONTEXT")
    else {
        return Surface::default();
    };
    if !std::path::Path::new(&path).is_absolute() {
        return Surface::default();
    }
    let launch_profile = launch_profile_from_descriptors();
    if !launch_profile.validate_shim_version() {
        return Surface::default();
    }
    if !matches!(wiring(), Ok(_) | Err("context_unavailable")) {
        return Surface::default();
    }
    let mut surface = Surface::from(true);
    surface.launch_profile = launch_profile;
    surface
}

#[cfg(test)]
fn startup_surface(reply: &Value) -> Surface {
    if reply["state"] == "ok" {
        Surface {
            enabled: true,
            actions: reply["actions"] == true,
            commands: reply["commands"]["enabled"] == true,
            orchestrator_accepted: reply["orchestrator_accepted"] == true,
            subagents_enabled: reply["subagents"]["enabled"] == true,
            subagents_worktrees: reply["subagents"]["worktrees"] == true,
            swarm_enabled: reply["swarm"]["enabled"] == true,
            workflows_enabled: reply["workflows"]["enabled"] == true,
            launch_profile: LaunchProfile::default(),
        }
    } else if matches!(
        reply["error"]["code"].as_str(),
        Some("gateway_unavailable" | "permission_denied")
    ) {
        // An installed context can precede its Controller acknowledgement, or
        // refer to a grant being replaced. Neither grants access to a call.
        Surface::from(true)
    } else {
        Surface::default()
    }
}

/// The managed-call wire and its receipts keep their existing identities.
/// Map both public spellings onto a single internal dispatch name.
fn tool_name(name: &str) -> Option<&'static str> {
    match name {
        "matrix_status" | "cowboy_status" => Some("cowboy_status"),
        "matrix_read" | "cowboy_read" => Some("cowboy_read"),
        "matrix_execute" | "cowboy_execute" => Some("cowboy_execute"),
        "matrix_receipt" | "cowboy_receipt" => Some("cowboy_receipt"),
        _ => None,
    }
}

fn action(name: &str, arguments: &Value) -> Result<Action, String> {
    let name = tool_name(name).ok_or(problems::UNKNOWN_TOOL)?;
    let arguments = match arguments {
        Value::Null => json!({}),
        // The tag selects the action; a tool argument never may.
        Value::Object(map) if !map.contains_key("kind") => arguments.clone(),
        _ => return Err("arguments must be a JSON object without `kind`".into()),
    };
    let mut tagged = arguments;
    if name == "cowboy_read" && tagged.get("help").is_some() {
        let topic = help_topic(&tagged).ok_or(HELP_USAGE)?;
        if help_topics(topic).is_none() {
            return Err("invalid help topic; help:'index' lists the topics".into());
        }
        return Ok(Action::AgentRead {
            code: format!(
                "return await cowboy.api.help({});",
                serde_json::to_string(topic).unwrap()
            ),
            language: Some("js".into()),
            format: None,
            // The caller's deadline also bounds the Controller's slot wait.
            timeout_ms: match tagged.get("timeout_ms") {
                None | Some(Value::Null) => None,
                Some(value) => Some(
                    value
                        .as_u64()
                        .filter(|ms| (1..=MAX_WAIT_MS).contains(ms))
                        .ok_or(HELP_USAGE)?,
                ),
            },
        });
    }
    if name == "cowboy_receipt" {
        if tagged.as_object().is_none_or(|map| map.len() != 2)
            || tagged["domain"]
                .as_str()
                .is_none_or(|id| !crate::managed_calls::valid_id(id))
            || tagged["operation"]
                .as_str()
                .is_none_or(|id| !crate::managed_calls::valid_id(id))
        {
            return Err("receipt takes exactly `domain` and `operation` IDs".into());
        }
        return Ok(Action::AgentInvoke {
            action: "receipts.get".into(),
            arguments: tagged,
            operation: None,
            peer_wait_ms: None,
        });
    }
    tagged["kind"] = json!(match name {
        "cowboy_status" => "agent_status",
        "cowboy_read" => "agent_read",
        "cowboy_execute" => "agent_invoke",
        _ => return Err(problems::UNKNOWN_TOOL.into()),
    });
    let action: Action =
        serde_json::from_value(tagged).map_err(|error| problems::argument_message(name, &error))?;
    if action.validate().is_err() {
        return Err(read_problem(&action)
            .map(str::to_owned)
            .unwrap_or_else(|| problems::invalid_contract(name)));
    }
    Ok(action)
}

/// Name the rule a rejected read broke; "invalid_contract" alone made agents
/// guess (a timeout_ms above the maximum was the usual cause).
fn read_problem(action: &Action) -> Option<&'static str> {
    let Action::AgentRead {
        code,
        language,
        format,
        timeout_ms,
    } = action
    else {
        return None;
    };
    Some(
        if timeout_ms.is_some_and(|ms| ms == 0 || ms > MAX_WAIT_MS) {
            "invalid arguments: timeout_ms must be an integer from 1 to 60000"
        } else if language
            .as_deref()
            .is_some_and(|l| !matches!(l, "ts" | "js"))
        {
            "invalid arguments: language must be ts or js"
        } else if format
            .as_deref()
            .is_some_and(|f| !matches!(f, "body" | "module"))
        {
            "invalid arguments: format must be body or module"
        } else if code.trim().is_empty() {
            "invalid arguments: code is empty"
        } else {
            "invalid arguments: code is too large or contains a NUL byte"
        },
    )
}

const HELP_USAGE: &str =
    "help takes one topic string and optional timeout_ms; send code in a separate call";

/// A help request's topic. `timeout_ms` is tolerated because agents attach it
/// to every read; `code`, `language` and `format` make the request ambiguous.
fn help_topic(arguments: &Value) -> Option<&str> {
    let map = arguments.as_object()?;
    if map.keys().any(|key| key != "help" && key != "timeout_ms") {
        return None;
    }
    map["help"].as_str().filter(|topic| !topic.is_empty())
}

/// Validate the same bounded topic grammar in the shim and Controller.
pub fn help_topics(topic: &str) -> Option<Vec<&str>> {
    if topic.len() > 96 {
        return None;
    }
    let mut topics = Vec::new();
    for part in topic.split(',').map(str::trim) {
        if part.is_empty()
            || part.len() > 64
            || topics.len() == 4
            || topics.contains(&part)
            || !part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        {
            return None;
        }
        topics.push(part);
    }
    Some(topics)
}

/// The same validated and name-sorted definitions used in tools/list.
pub fn resident_tools() -> Value {
    discovery::list_tools(&Surface::from(true))["tools"].clone()
}

/// One compact text block: the gateway envelope minus its wire schema.
fn tool_result(mut reply: Value) -> Value {
    let failed = reply.get("state").and_then(Value::as_str) != Some("ok");
    if failed {
        problems::complete(&mut reply);
    }
    if let Some(object) = reply.as_object_mut() {
        object.remove("schema");
        if !failed {
            object.remove("state");
        }
    }
    if !failed
        && reply
            .as_object()
            .is_some_and(|o| o.len() == 1 && o.contains_key("value"))
    {
        reply = reply["value"].take();
    } else if !failed && reply["value"]["encoding"] == "rows" {
        let Some(rows) = encoding::rows(&reply["value"]) else {
            return encoding::encode(json!({"error":{"code":"incompatible_rows"}}), true);
        };
        reply["value"] = rows;
    }
    encoding::encode(reply, failed)
}

fn tool_result_for(name: &str, mut reply: Value) -> Value {
    let name = tool_name(name).unwrap_or_default();
    // A link is controller-owned envelope metadata, never a user's returned
    // JSON value. Only the read tool may promote it into an MCP content block.
    let link = if name == "cowboy_read" && reply["state"] == "ok" {
        reply
            .as_object_mut()
            .and_then(|map| map.remove("resource_link"))
    } else {
        None
    };
    let mut result = tool_result(reply);
    if name == "cowboy_read"
        && let Some(link) = link.filter(overflow::valid_link)
    {
        result["content"]
            .as_array_mut()
            .expect("text content")
            .push(link);
    }
    if matches!(name, "cowboy_status" | "cowboy_receipt")
        && result["isError"] == false
        && let Some(value) = result["content"][0]["text"]
            .as_str()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
            .filter(Value::is_object)
    {
        result["structuredContent"] = value;
        result["content"].as_array_mut().unwrap().remove(0);
    }
    result
}

async fn handle(
    method: &str,
    params: &Value,
    surface: impl Into<Surface>,
) -> Result<Value, (i64, String)> {
    let surface = surface.into();
    let trace = observation::trace(params);
    let trace_valid = trace.is_ok();
    let mut result = match trace {
        Ok(_) => handle_request(method, params, &surface).await,
        Err(error) => Err(error),
    };
    observation::record(method, params, trace_valid, &result);
    // Legacy peers receive their established result shapes. Modern requests
    // explicitly carry the stateless protocol version on every request.
    if let Ok(value) = &mut result {
        discovery::complete_modern_result(method, params, value);
    }
    result
}

async fn handle_request(
    method: &str,
    params: &Value,
    surface: &Surface,
) -> Result<Value, (i64, String)> {
    let enabled = surface.enabled;
    let actions = surface.actions;
    match method {
        "initialize" => Ok(discovery::initialize(params, surface)),
        "server/discover" => discovery::discover(surface),
        "skills/list" | "skills/get" | "prompts/list" | "prompts/get" => {
            skills::discover(method, params, enabled)
        }

        "ping" => Ok(json!({})),
        "tools/list" => Ok(discovery::list_tools(surface)),
        "resources/list" => Ok(json!({"resources": if enabled {
            json!([{"uri": SDK_URI, "name": "Matrix agent SDK", "mimeType": "text/typescript"}])
        } else {
            json!([])
        }})),
        "resources/templates/list" => Ok(json!({"resourceTemplates":[]})),
        "resources/read" => {
            let uri = skills::uri(params)?;
            if enabled && uri.starts_with(OVERFLOW_ROOT) {
                overflow::read(uri).await
            } else if enabled && uri == SDK_URI {
                let reply = discover(&json!({"help":"read"})).await;
                let types = reply
                    .pointer("/value/types")
                    .and_then(Value::as_str)
                    .ok_or((-32002, "Controller SDK unavailable; retry resources/read or matrix_read({help:\"read\"}) when the session is connected".into()))?;
                Ok(
                    json!({"contents": [{"uri": SDK_URI, "mimeType": "text/typescript", "text": types}]}),
                )
            } else {
                skills::read(uri, enabled).await
            }
        }
        "tools/call" => call_tool(params, enabled, actions).await,
        _ => Err((-32601, "method not found; use tools/list, resources/list, skills/list or prompts/list to discover this server".into())),
    }
}

async fn call_tool(params: &Value, enabled: bool, actions: bool) -> Result<Value, (i64, String)> {
    if !enabled {
        return Err((-32602, "Matrix agent tools are unavailable here; use them in a live Matrix session with its advertised tools/list".into()));
    }
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .and_then(tool_name)
        .ok_or((-32602, problems::UNKNOWN_TOOL.into()))?;
    if !actions && matches!(name, "cowboy_execute" | "cowboy_receipt") {
        return Ok(tool_result(problems::error("unsupported_capability")));
    }
    if name == "cowboy_read" && params["arguments"].get("help").is_some() {
        let mut reply = match help_topic(&params["arguments"]) {
            Some(_) => discover(&params["arguments"]).await,
            None => {
                json!({"schema":1,"state":"error","error":{"code":"invalid_help","message":HELP_USAGE}})
            }
        };
        if !actions && let Some(value) = reply.get_mut("value") {
            value["available_actions"] = json!([]);
            if value.get("actions").is_some() {
                value["actions"] = json!([]);
            }
        }
        return Ok(tool_result_for(name, reply));
    }
    let action = match action(name, params.get("arguments").unwrap_or(&Value::Null)) {
        Ok(action) => action,
        Err(message) => {
            return Ok(tool_result(
                json!({"schema":1,"state":"error","error":{"code":"invalid_argument","message":message}}),
            ));
        }
    };
    let Ok(context) = wiring() else {
        return Ok(tool_result(problems::error("context_unavailable")));
    };
    let mut reply = exchange_agent_action(context, action).await;
    if name == "cowboy_status" && reply["state"] == "ok" {
        reply["client"] = json!({"action_catalog":true,"receipt_domains":"dynamic"});
    }
    Ok(tool_result_for(name, reply))
}

async fn exchange_agent_action(
    context: crate::managed_calls::cli::Wiring,
    mut action: Action,
) -> Value {
    let requested = match &action {
        Action::AgentInvoke {
            action, arguments, ..
        } => crate::managed_calls::protocol::peer_wait_requested(action, arguments),
        _ => None,
    };
    let Some(requested) = requested else {
        let timeout = action.wait_ms();
        return exchange(context, action, timeout).await;
    };
    exchange_peer_wait(context, &mut action, requested).await
}

async fn exchange_peer_wait(
    context: crate::managed_calls::cli::Wiring,
    action: &mut Action,
    requested: u64,
) -> Value {
    let mut legacy_wait = false;
    if let Action::AgentInvoke {
        arguments,
        peer_wait_ms,
        ..
    } = &mut *action
    {
        let status = exchange(context.clone(), Action::AgentStatus {}, 0).await;
        let limit = status["peer_wait_limit_ms"].as_u64();
        if status["state"] == "ok" && limit.is_none() {
            if let Some(input) = arguments["input"].as_object_mut() {
                input.remove("wait_ms_before_async");
            }
            legacy_wait = true;
        }
        let wait = requested
            .min(limit.unwrap_or_default())
            .min(crate::managed_calls::protocol::MAX_WAIT_MS);
        *peer_wait_ms = (wait > 0).then_some(wait);
    }
    // Status is read-only preflight with its own timeout. Start the
    // submission deadline only when the negotiated action is ready to send.
    let deadline = tokio::time::Instant::now()
        + std::time::Duration::from_millis(crate::managed_calls::reply_budget::client_ms(action));
    let opted_in = action.peer_reply_budget_ms().is_some();
    match tokio::time::timeout_at(
        deadline,
        exchange_peer_submission(context, action, opted_in, legacy_wait),
    )
    .await
    {
        Ok(reply) => reply,
        Err(_) => {
            let mut reply = problems::error("outcome_unknown");
            reply["error"]["admission"] = json!("unknown");
            reply
        }
    }
}

async fn exchange_peer_submission(
    context: crate::managed_calls::cli::Wiring,
    action: &Action,
    opted_in: bool,
    mut legacy_wait: bool,
) -> Value {
    let mut reply = exchange(context.clone(), action.clone(), action.wait_ms()).await;
    if opted_in
        && matches!(
            reply.pointer("/error/code").and_then(Value::as_str),
            Some("unsupported_capability" | "invalid_contract")
        )
        && reply.pointer("/error/admission").and_then(Value::as_str) == Some("not_submitted")
        && let Action::AgentInvoke {
            mut arguments,
            action,
            operation,
            ..
        } = action.clone()
    {
        // A downgrade between preflight and dispatch was rejected
        // before any effect. Retry through the legacy envelope.
        let status = exchange(context.clone(), Action::AgentStatus {}, 0).await;
        if status["state"] == "ok"
            && status.get("peer_wait_limit_ms").is_none()
            && let Some(input) = arguments["input"].as_object_mut()
        {
            input.remove("wait_ms_before_async");
            legacy_wait = true;
        }
        reply = exchange(
            context,
            Action::AgentInvoke {
                action,
                operation,
                arguments,
                peer_wait_ms: None,
            },
            0,
        )
        .await;
    }
    if legacy_wait && reply["value"]["notify"] == true {
        reply["value"]["waited_ms"] = json!(0);
        reply["value"]["wait_limit_ms"] = json!(0);
    }
    reply
}

async fn discover(arguments: &Value) -> Value {
    let action = match action("cowboy_read", arguments) {
        Ok(action) => action,
        Err(message) => {
            return json!({"schema":1,"state":"error","error":{"code":"invalid_help","message":message}});
        }
    };
    let Ok(context) = wiring() else {
        return problems::error("context_unavailable");
    };
    let timeout = action.wait_ms();
    exchange(context, action, timeout).await
}

pub async fn serve(args: McpArgs) -> anyhow::Result<()> {
    if args.binding_capabilities {
        println!(
            "{}",
            serde_json::to_string(&crate::mcp_binding::NativeBridgeCapabilities::current())?
        );
        return Ok(());
    }
    if let Some(path) = args.binding {
        return binding::serve(&path).await;
    }
    // The stdio shim has no Controller log subscriber. Diagnostics belong
    // on stderr (never the JSON-RPC stream), using Cowboy's usual filtering.
    crate::logs::init_stderr();
    serve_io(tokio::io::stdin(), tokio::io::stdout(), available()).await
}

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

async fn write_reply(
    output: &Mutex<impl AsyncWrite + Unpin>,
    reply: &Value,
) -> std::io::Result<()> {
    let mut bytes = serde_json::to_vec(reply)?;
    bytes.push(b'\n');
    let mut output = output.lock().await;
    output.write_all(&bytes).await?;
    output.flush().await
}

async fn confirm_inline_handoff(params: &Value, reply: &Value) {
    if params["name"].as_str().and_then(tool_name) != Some("cowboy_execute")
        || params["arguments"]["action"] != "control.apply"
    {
        return;
    }
    let Some(operation) = params
        .pointer("/arguments/operation")
        .and_then(Value::as_str)
    else {
        return;
    };
    let Some(receipt) = reply
        .pointer("/result/content/0/text")
        .and_then(Value::as_str)
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
    else {
        return;
    };
    if receipt["notify"] == "delivered_inline"
        && let Ok(context) = wiring()
    {
        let _ = exchange(
            context,
            Action::AgentInvoke {
                action: "control.peer_inline_handoff".into(),
                operation: Some(operation.to_owned()),
                arguments: json!({}),
                peer_wait_ms: None,
            },
            0,
        )
        .await;
    }
}

fn peer_wait_call(method: &str, params: &Value) -> bool {
    method == "tools/call"
        && params["name"].as_str().and_then(tool_name) == Some("cowboy_execute")
        && params["arguments"]["action"]
            .as_str()
            .is_some_and(|action| {
                crate::managed_calls::protocol::peer_wait_requested(
                    action,
                    &params["arguments"]["arguments"],
                )
                .is_some_and(|wait| wait > 0)
            })
}

async fn serve_io(
    input: impl AsyncRead + Unpin,
    output: impl AsyncWrite + Unpin + Send + 'static,
    surface: Surface,
) -> anyhow::Result<()> {
    let output = std::sync::Arc::new(Mutex::new(output));
    let mut lines = BufReader::new(input);
    let mut tasks = tokio::task::JoinSet::new();
    let mut inline_calls =
        std::collections::HashMap::<String, tokio::sync::oneshot::Sender<()>>::new();
    loop {
        let mut line = Vec::new();
        let read = (&mut lines)
            .take(MAX_MESSAGE_BYTES as u64 + 1)
            .read_until(b'\n', &mut line)
            .await?;
        if read == 0 {
            break;
        }
        if read > MAX_MESSAGE_BYTES {
            // Drain this frame, without buffering it. Its suffix must never
            // become a new request (and could otherwise execute an action).
            while !line.ends_with(b"\n") {
                line.clear();
                if (&mut lines)
                    .take(MAX_MESSAGE_BYTES as u64 + 1)
                    .read_until(b'\n', &mut line)
                    .await?
                    == 0
                {
                    break;
                }
            }
            write_reply(
                &output,
                &rpc_error(
                    Value::Null,
                    -32600,
                    "message too large; one JSON-RPC message may be at most 1 MiB",
                ),
            )
            .await?;
            continue;
        }
        let Ok(message) = serde_json::from_slice::<Value>(&line) else {
            write_reply(
                &output,
                &rpc_error(
                    Value::Null,
                    -32700,
                    "parse error; send one valid JSON-RPC 2.0 object per line",
                ),
            )
            .await?;
            continue;
        };
        let valid_id = message
            .get("id")
            .is_none_or(|id| id.is_string() || id.is_i64() || id.is_u64());
        if !message.is_object()
            || message["jsonrpc"] != "2.0"
            || !message["method"].is_string()
            || !valid_id
        {
            write_reply(&output, &rpc_error(Value::Null, -32600, "invalid request; use a JSON-RPC 2.0 object with a method and a string or integer request id")).await?;
            continue;
        }
        // Notifications never have replies. Cancellation does not roll back
        // domain writes; their original operation/receipt remains authoritative.
        let Some(id) = message.get("id").cloned() else {
            if message["method"] == "notifications/cancelled"
                && let Some(task) = inline_calls.remove(&message["params"]["requestId"].to_string())
            {
                let _ = task.send(());
            }
            continue;
        };
        if message
            .get("params")
            .is_some_and(|params| !params.is_object())
        {
            write_reply(
                &output,
                &rpc_error(
                    id,
                    -32602,
                    "invalid params; use a JSON object matching the method schema from discovery",
                ),
            )
            .await?;
            continue;
        }
        let method = message
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        // Backpressure bounds both running requests and completed replies
        // waiting for stdout; idle servers still hold no gateway connection.
        while let Some(result) = tasks.try_join_next() {
            check_reply_task(result)?;
        }
        if tasks.len() >= MAX_IN_FLIGHT
            && let Some(result) = tasks.join_next().await
        {
            check_reply_task(result)?;
        }
        inline_calls.retain(|_, task| !task.is_closed());
        let inline_id = peer_wait_call(&method, &params).then(|| id.to_string());
        let output = std::sync::Arc::clone(&output);
        let surface = surface.clone();
        let cancellation = inline_id.map(|id| {
            let (cancel, receive) = tokio::sync::oneshot::channel();
            inline_calls.insert(id, cancel);
            receive
        });
        tasks.spawn(async move {
            let Some(handled) =
                cancellable_reply(cancellation, handle(&method, &params, surface)).await
            else {
                return Ok(());
            };
            let reply = match handled {
                Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                Err((code, message)) => {
                    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
                }
            };
            write_reply(&output, &reply).await?;
            confirm_inline_handoff(&params, &reply).await;
            Ok::<(), std::io::Error>(())
        });
    }
    for task in inline_calls.into_values() {
        let _ = task.send(());
    }
    while let Some(result) = tasks.join_next().await {
        check_reply_task(result)?;
    }
    Ok(())
}

async fn cancellable_reply<T>(
    cancelled: Option<tokio::sync::oneshot::Receiver<()>>,
    handle: impl std::future::Future<Output = T>,
) -> Option<T> {
    let Some(mut cancelled) = cancelled else {
        return Some(handle.await);
    };
    tokio::select! {
        biased;
        _ = &mut cancelled => None,
        handled = handle => Some(handled),
    }
}

fn check_reply_task(
    result: Result<std::io::Result<()>, tokio::task::JoinError>,
) -> anyhow::Result<()> {
    match result {
        Err(error) if error.is_cancelled() => Ok(()),
        result => Ok(result??),
    }
}

#[cfg(test)]
mod tests;

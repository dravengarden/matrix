//! Controller side of the Agent API (`docs/agent-api.md`).
//!
//! An action arrives through the managed-call gateway after the coordinator
//! authorized the parent, so every operation here acts for exactly that
//! session and its owner. A read program runs exclusively in the Cowboy sandbox
//! (`workerd` + `esbuild` + pinned Bubblewrap namespaces without network +
//! `cowboy-sandbox-supervisor` with seccomp-BPF, delegated cgroup v2, and an independent
//! wall-clock deadline); it reaches Cowboy only through the Unix-socket broker
//! below, which validates every operation and bounds every reply. There is no
//! Bun or unsandboxed fallback.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use matrix_codeact_runtime::{BoxFuture, CallBudget};
use serde_json::{Map, Value, json};
use tokio::sync::Semaphore;

use super::AppState;
use crate::agent_api::{API_VERSION, MAX_LOG_BYTES, MAX_RESULT_BYTES};
use crate::core::{Envelope, Event, QueuedMessage, SessionInfo, SessionMeta};
use crate::machine_control::ConnectionToken;
use crate::managed_calls::protocol::{Action, Grant};
use crate::managed_calls::service::Ledger;

#[cfg(test)]
use crate::agent_api::MAX_REPLY_BYTES;

mod experiments_runtime;
mod host;
mod inherited_calls;
use host::Host;
mod sandbox;
use sandbox::Sandbox;
mod account_actions;
mod actions;
mod admission;
mod automation_actions;
mod bridge;
pub use bridge::Bridge;
mod code_reads;
pub use code_reads::maintain_holdings;
pub use code_reads::post_edit_inspect::api_machine_post_edit_inspect;
mod command_actions;
mod control;
mod docs;
mod errors;
use errors::{ActionError, action_error, bounded, call_error, error};
mod event_reads;
mod json_reads;
mod manifest;
mod observations;
mod overflow;
pub(super) mod query;
mod result_window;
mod subagent_actions;
mod swarm_actions;
mod workflow_actions;
use result_window::result_window;
mod review_defaults;
mod session_reads;
mod skills_reads;
mod usage_reads;
mod widget_app_messages;
mod widget_images;
mod widget_interactions;
mod widgets;
pub(super) use actions::invoke;
pub(super) use widget_app_messages::api_widget_app_message;
pub(super) use widget_interactions::{api_widget_interaction, recover_decisions};
/// Raw hot-log events one `session.events` call may coalesce.
const EVENT_WINDOW: usize = 2000;

pub(super) struct Program {
    pub code: String,
    pub typescript: bool,
    pub module: bool,
    pub timeout_ms: u64,
}

use manifest::control_supported;
pub(super) use manifest::status;
#[cfg(test)]
use manifest::status_view;

pub(super) async fn read(
    state: &Arc<AppState>,
    connection: &ConnectionToken,
    grant: &Grant,
    meta: &SessionMeta,
    ledger: &Ledger,
    mut program: Program,
) -> Value {
    let started = tokio::time::Instant::now();
    let active_assignment = match experiments_runtime::resolve_cowboy_mcp_context(state, meta).await
    {
        Ok(ctx) => ctx,
        Err(code) => return error(code),
    };
    // Resource retrieval is a bounded cache read, not a JavaScript program.
    // It deliberately uses the existing authenticated read envelope so
    // retained workers need no new wire action or separate credential.
    if !program.module
        && !program.typescript
        && let Some(uri) = cowboy::agent_mcp::overflow_read_uri(&program.code)
    {
        return overflow::read_for_parent(state, meta, grant, uri).await;
    }
    let admission = &*admission::ADMISSION;
    let wait = admission::Admission::wait_budget(program.timeout_ms);
    let _slot = match admission.acquire(&meta.id, wait).await {
        Ok(slot) => {
            // Time spent queued comes out of the program's own deadline, so
            // the caller's total wall time stays what it asked for.
            let waited = u64::try_from(slot.waited.as_millis()).unwrap_or(u64::MAX);
            program.timeout_ms = program.timeout_ms.saturating_sub(waited);
            slot
        }
        Err(scope) => return admission.refusal(scope, &meta.id, wait),
    };
    if program.timeout_ms == 0 {
        return error("timeout");
    }
    let resolve_started = tokio::time::Instant::now();
    let sandbox = match Sandbox::resolve(Duration::from_millis(program.timeout_ms)).await {
        Ok(sandbox) => sandbox,
        Err(code) => return error(code),
    };
    let resolve_elapsed = u64::try_from(resolve_started.elapsed().as_millis()).unwrap_or(u64::MAX);
    program.timeout_ms = program.timeout_ms.saturating_sub(resolve_elapsed);
    if program.timeout_ms == 0 {
        return error("timeout");
    }
    let host = SessionHost {
        query_budget: Default::default(),
        state,
        connection,
        grant,
        meta,
        ledger,
        exposure: manifest::exposure(state, meta),
        observed_ops: parking_lot::Mutex::new(Vec::new()),
        observed_help_topic: parking_lot::Mutex::new(None),
        observed_skills: parking_lot::Mutex::new(Vec::new()),
        observed_paginated: std::sync::atomic::AtomicBool::new(false),
        reserved_relays: parking_lot::Mutex::new(Vec::new()),
        unresolved_notice_settlements: parking_lot::Mutex::new(Vec::new()),
    };
    let mut value = sandbox.execute(&program, &host).await;
    let unresolved = std::mem::take(&mut *host.unresolved_notice_settlements.lock());
    if !unresolved.is_empty()
        && let Some(object) = value.as_object_mut()
    {
        object.insert(
            "unresolved_notice_settlements".to_owned(),
            json!(unresolved),
        );
    }
    let telemetry = experiments_runtime::ReadTelemetry {
        ops: std::mem::take(&mut *host.observed_ops.lock()),
        help_topic: host.observed_help_topic.lock().take(),
        paginated: host
            .observed_paginated
            .load(std::sync::atomic::Ordering::Relaxed),
        skills: std::mem::take(&mut *host.observed_skills.lock()),
    };
    experiments_runtime::record_cowboy_read_telemetry(
        state,
        meta,
        telemetry,
        active_assignment.as_ref(),
        &value,
        started.elapsed(),
    )
    .await;
    value
}

// ---------------------------------------------------------------------------
// Operations

struct SessionHost<'a> {
    query_budget: query::Budget,
    state: &'a Arc<AppState>,
    connection: &'a ConnectionToken,
    grant: &'a Grant,
    meta: &'a SessionMeta,
    ledger: &'a Ledger,
    exposure: crate::agent_api::HelpExposure,
    observed_ops: parking_lot::Mutex<Vec<String>>,
    observed_skills: parking_lot::Mutex<Vec<skills_reads::SkillRead>>,
    observed_help_topic: parking_lot::Mutex<Option<String>>,
    observed_paginated: std::sync::atomic::AtomicBool,
    reserved_relays: parking_lot::Mutex<Vec<String>>,
    unresolved_notice_settlements: parking_lot::Mutex<Vec<String>>,
}

impl Drop for SessionHost<'_> {
    fn drop(&mut self) {
        let remaining = std::mem::take(&mut *self.reserved_relays.lock());
        for completion_id in remaining {
            self.state
                .hub
                .release_result_relay(&self.meta.id, &completion_id);
        }
    }
}

fn arg_str<'v>(args: &'v Value, key: &str) -> Result<&'v str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|value| crate::managed_calls::valid_id(value))
        .ok_or_else(|| format!("invalid_argument: {key} must be an id string"))
}

// Name the violated bound: a bare code made callers guess and retry.
fn arg_u64(args: &Value, key: &str, default: u64, max: u64) -> Result<u64, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => value
            .as_u64()
            .filter(|value| *value <= max)
            .ok_or_else(|| format!("invalid_argument: {key} must be an integer 0..={max}")),
    }
}

// A text window larger than the bound is a request for "as much as fits":
// clamp it and let range.next continue, instead of a refusal and a retry.
fn arg_chars(args: &Value, default: u64, max: u64) -> Result<u64, String> {
    match args.get("chars") {
        None | Some(Value::Null) => Ok(default),
        Some(value) => value
            .as_u64()
            .filter(|chars| *chars > 0)
            .map(|chars| chars.min(max))
            .ok_or_else(|| format!("invalid_argument: chars must be an integer 1..={max}")),
    }
}

fn page_limit(args: &Value, default: u64, max: u64) -> Result<usize, String> {
    let limit = arg_u64(args, "limit", default, max)?;
    if limit == 0 {
        return Err(format!("invalid_argument: limit must be 1..={max}"));
    }
    usize::try_from(limit).map_err(|_| "invalid_argument".into())
}

fn explicit_arg(args: &Value, key: &str) -> bool {
    args.get(key).is_some_and(|value| !value.is_null())
}

fn require_page(args: &Value, count: usize, limit: usize) -> Result<(), String> {
    if count > limit && !explicit_arg(args, "limit") {
        return Err("page_required".into());
    }
    Ok(())
}

fn after_id(args: &Value) -> Result<Option<&str>, String> {
    args.get("after")
        .map(|_| arg_str(args, "after"))
        .transpose()
}

fn rejected_option_hint(key: &str, allowed: &[&str]) -> &'static str {
    if key == "cursor" && (allowed.contains(&"after") || allowed.contains(&"before")) {
        " (paginate with after/before instead of cursor)"
    } else if key == "after" && !allowed.contains(&"after") && allowed.contains(&"before") {
        " (history pages backward with before; use events() for forward after)"
    } else if key == "limit" && allowed.contains(&"offset") && allowed.contains(&"chars") {
        " (window text with offset and chars instead of limit)"
    } else if key == "chars" && allowed.contains(&"max_bytes") {
        " (use max_bytes and offset instead of chars)"
    } else {
        ""
    }
}

// Name the rejected key and the accepted ones; a bare code was the most
// common reason agents retried a read with another guessed option.
fn only_keys(args: &Value, allowed: &[&str]) -> Result<(), String> {
    let Value::Object(map) = args else {
        return Err("invalid_argument: options must be an object".to_owned());
    };
    match map.keys().find(|key| !allowed.contains(&key.as_str())) {
        None => Ok(()),
        Some(key) if allowed.is_empty() => Err(format!(
            "invalid_argument: {} is not accepted; this operation takes no options",
            errors::rejected_field(key)
        )),
        Some(key) => Err(format!(
            "invalid_argument: {} is not accepted; options are {}{}",
            errors::rejected_field(key),
            allowed.join(", "),
            rejected_option_hint(key, allowed),
        )),
    }
}

impl Host for SessionHost<'_> {
    fn query_profile(&self) -> BoxFuture<'_, query::Profile> {
        Box::pin(async move {
            let release = self.state.query_release();
            if release == query::Profile::OFF {
                return release;
            }
            let Ok(owner) = actions::preference_owner(self.state, self.meta).await else {
                return query::Profile::OFF;
            };
            query::current_profile(self.state, &owner)
                .await
                .unwrap_or_default()
        })
    }

    fn spill(&self, value: &Value) -> Option<Value> {
        if self
            .observed_ops
            .lock()
            .iter()
            .any(|op| op == "query.batch")
        {
            return None;
        }
        let scope = overflow::principal(&self.state.service_id, self.meta, self.grant)?;
        overflow::spill(&scope, value)
    }

    fn call<'a>(
        &'a self,
        op: &'a str,
        args: Value,
        remaining: Duration,
    ) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            // Programs can run for a minute. A parent may close, change owner or
            // lose its account while a preceding operation is awaiting a reply.
            if !skills_reads::is_skills_read(op, &args) {
                actions::read_parent(&self.state.hub, self.state.store.as_ref(), self.meta).await?;
            }
            authorize_tool(self.state, self.meta, op).await?;
            automation_actions::enforce_read_scope(self.state, self.meta, op, &args).await?;
            if self.meta.swarm_member_id.is_some() {
                let allowed = match op {
                    "swarm.status" | "swarm.models" | "swarm.read" | "session.info" => true,
                    "api.help" => args
                        .get("topic")
                        .and_then(Value::as_str)
                        .is_none_or(|t| matches!(t, "swarm" | "index")),
                    _ => false,
                };
                if !allowed {
                    return Err("swarm_worker_read_forbidden".to_owned());
                }
            }
            if let Some(value) = self.discovery(op, &args).await? {
                return Ok(value);
            }
            match op {
                "query.batch" => query::batch(self, args).await,
                op if op.starts_with("code.") => self.code(op, &args).await,
                op if op.starts_with("skills.") => {
                    skills_reads::read(self.state, self.meta, op, &args, &self.observed_skills)
                        .await
                }
                "session.event" | "sessions.event" | "session.search" | "sessions.search"
                | "session.history" | "sessions.history" => {
                    let value = event_reads::transcript(
                        &self.state.hub,
                        self.state.store.as_ref(),
                        self.meta,
                        op,
                        args,
                    )
                    .await?;
                    actions::read_parent(&self.state.hub, self.state.store.as_ref(), self.meta)
                        .await?;
                    Ok(value)
                }
                "calls.list" => self.list_calls(&args).await,
                "session.info" | "session.usage" | "session.queue" | "session.drafts"
                | "session.message" | "session.events" | "sessions.info" | "sessions.usage"
                | "sessions.queue" | "sessions.drafts" | "sessions.message" | "sessions.events" => {
                    session_reads::read(
                        &self.state.hub,
                        &self.state.provider_catalog,
                        self.meta,
                        op,
                        args,
                    )
                    .await
                }
                "usage.list" | "usage.read" => {
                    usage_reads::read(self.state, self.meta, op, &args).await
                }
                "preferences.schema" => {
                    only_keys(&args, &[])?;
                    Ok(crate::store::preferences::schema())
                }
                "accounts.list" => {
                    only_keys(&args, &[])?;
                    let owner = actions::account_owner(self.state, self.meta).await?;
                    super::provider_accounts::read_value(&self.state.accounts, &owner)
                        .await
                        .map_err(str::to_owned)
                }
                "accounts.transition_status" => {
                    only_keys(&args, &["operation"])?;
                    let operation = arg_str(&args, "operation")?;
                    if !crate::managed_calls::valid_id(operation) {
                        return Err("invalid_argument".into());
                    }
                    let owner = actions::account_owner(self.state, self.meta).await?;
                    let mut value = super::provider_accounts::transitions::status(
                        &self.state.accounts,
                        &owner,
                        &actions::document_operation(&self.meta.id, operation),
                    )
                    .await
                    .map_err(str::to_owned)?;
                    value["operation"] = json!(operation);
                    Ok(value)
                }
                "accounts.revocation_status" => {
                    only_keys(&args, &["account_id"])?;
                    let owner = actions::account_owner(self.state, self.meta).await?;
                    let account = crate::provider_account::ProviderAccountId::try_from(
                        arg_str(&args, "account_id")?.to_owned(),
                    )
                    .map_err(|_| "invalid_argument".to_owned())?;
                    super::provider_accounts::lifecycle::status(
                        &self.state.accounts,
                        &owner,
                        &account,
                    )
                    .await
                    .map_err(str::to_owned)
                }
                "accounts.logins" | "accounts.login_status" => {
                    only_keys(
                        &args,
                        if op == "accounts.logins" {
                            &["account_id", "after_machine", "limit"]
                        } else {
                            &["account_id", "request_id"]
                        },
                    )?;
                    let owner = actions::account_owner(self.state, self.meta).await?;
                    let account = crate::provider_account::ProviderAccountId::try_from(
                        arg_str(&args, "account_id")?.to_owned(),
                    )
                    .map_err(|_| "invalid_argument".to_owned())?;
                    if op == "accounts.login_status" {
                        return super::provider_accounts::login::continue_request(
                            &self.state.accounts,
                            &owner,
                            &account,
                            arg_str(&args, "request_id")?,
                            false,
                        )
                        .await
                        .map_err(str::to_owned);
                    }
                    let mut query = args;
                    query
                        .as_object_mut()
                        .ok_or("invalid_argument")?
                        .remove("account_id");
                    let query =
                        serde_json::from_value(query).map_err(|_| "invalid_argument".to_owned())?;
                    super::provider_accounts::login::logins_value(
                        &self.state.accounts,
                        &owner,
                        &account,
                        query,
                    )
                    .await
                    .map_err(str::to_owned)
                }
                "accounts.usage" => self.account_usage(&args).await,
                "accounts.browser" => self.account_browser(&args).await,
                "browsers.list" => {
                    only_keys(&args, &[])?;
                    let owner = actions::account_owner(self.state, self.meta).await?;
                    super::standalone_browsers::list_value(&self.state.accounts, &owner)
                        .await
                        .map_err(str::to_owned)
                }
                "accounts.login_options" => {
                    only_keys(&args, &["account_id", "machine_id"])?;
                    let owner = actions::account_owner(self.state, self.meta).await?;
                    let account = crate::provider_account::ProviderAccountId::try_from(
                        arg_str(&args, "account_id")?.to_owned(),
                    )
                    .map_err(|_| "invalid_argument".to_owned())?;
                    super::provider_accounts::login::options_value(
                        &self.state.accounts,
                        &owner,
                        &account,
                        arg_str(&args, "machine_id")?,
                    )
                    .await
                    .map_err(str::to_owned)
                }
                "preferences.get" => self.preference_read(&args).await,
                "models.resolve" => self.resolve_models(args).await,
                "calls.capabilities" => self.call_capabilities(&args).await,
                "calls.inspect" => {
                    only_keys(&args, &["call_id"])?;
                    let call_id = arg_str(&args, "call_id")?.to_owned();
                    self.calls(Action::Inspect { call_id }).await
                }
                "calls.result" => self.read_call_result(&args, None).await,
                "calls.wait" => {
                    only_keys(&args, &["call_id", "timeout_ms"])?;
                    let call_id = arg_str(&args, "call_id")?.to_owned();
                    let requested = arg_u64(
                        &args,
                        "timeout_ms",
                        30_000,
                        crate::managed_calls::protocol::MAX_WAIT_MS,
                    )?;
                    // Leave the program time to use what it waited for.
                    let budget = remaining.saturating_sub(Duration::from_millis(1000));
                    let timeout_ms = requested.min(u64::try_from(budget.as_millis()).unwrap_or(0));
                    self.calls(Action::Wait {
                        call_id,
                        timeout_ms,
                    })
                    .await
                }
                "calls.observe" => {
                    only_keys(&args, &["request_id"])?;
                    let request_id = arg_str(&args, "request_id")?.to_owned();
                    self.calls(Action::Observe { request_id }).await
                }
                "commands.list" => command_actions::read_list(self.state, self.meta, &args).await,
                "commands.read" => command_actions::read_one(self.state, self.meta, &args).await,
                "subagents.list" => subagent_actions::read_list(self.state, self.meta, &args).await,
                "subagents.read" => subagent_actions::read_one(self.state, self.meta, &args).await,
                "swarm.status" => swarm_actions::read_status(self.state, self.meta, &args).await,
                "swarm.models" => swarm_actions::read_models(self.state, self.meta, &args),
                "swarm.read" => swarm_actions::read_board_peek(self.state, self.meta, &args).await,
                "workflows.list" => workflow_actions::read_list(self.state, self.meta, &args).await,
                "workflows.get" => workflow_actions::read_get(self.state, self.meta, &args).await,
                "sessions.list" => {
                    session_reads::list(&self.state.hub, self.meta.owner_user_id.as_deref(), &args)
                }
                "documents.list" | "documents.read" => {
                    let owner = self.meta.owner_user_id.as_deref().ok_or("unavailable")?;
                    let store = self.state.store.as_ref().ok_or("unavailable")?;
                    if op == "documents.list" {
                        document_page(store, owner, &args).await
                    } else {
                        only_keys(&args, &["id", "offset", "chars", "include_deleted"])?;
                        let id = arg_str(&args, "id")?;
                        let deleted = optional_bool(&args, "include_deleted")?;
                        let document = store
                            .draft_document(owner, id)
                            .await
                            .map_err(|_| "unavailable")?
                            .filter(|document| deleted || !document.deleted)
                            .ok_or("not_found")?;
                        let mut value = document_view(&document, true);
                        text_window(&mut value, "body", &args)?;
                        Ok(value)
                    }
                }
                _ => Err("unknown_operation".into()),
            }
        })
    }

    fn call_with_budget<'a>(
        &'a self,
        op: &'a str,
        args: Value,
        remaining: Duration,
        budget: &'a CallBudget<'_>,
    ) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            authorize_tool(self.state, self.meta, op).await?;
            automation_actions::enforce_read_scope(self.state, self.meta, op, &args).await?;
            if op == "calls.result" {
                actions::read_parent(&self.state.hub, self.state.store.as_ref(), self.meta).await?;
                return self.stage_call_result(&args, budget).await;
            }
            self.call(op, args, remaining).await
        })
    }

    fn authorize_before_relay<'a>(
        &'a self,
        op: &'a str,
        args: &'a Value,
        reply: &'a Value,
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            authorize_tool(self.state, self.meta, op).await?;
            automation_actions::enforce_read_scope(self.state, self.meta, op, args).await?;
            if skills_reads::is_skills_read(op, args) && reply.get("ok").is_some() {
                super::cowboy_skills::resolve_skills_owner(self.state, self.meta).await?;
                super::managed_calls::authorize(self.state, self.connection, self.grant)
                    .map_err(str::to_owned)?;
            }
            if matches!(op, "docs.list" | "docs.read" | "query.batch") {
                actions::read_parent(&self.state.hub, self.state.store.as_ref(), self.meta).await?;
                super::managed_calls::authorize(self.state, self.connection, self.grant)
                    .map_err(str::to_owned)?;
            }
            if op != "calls.result" {
                return Ok(());
            }
            let Some(ok_payload) = reply.get("ok") else {
                return Ok(());
            };
            if ok_payload.get("state").and_then(Value::as_str) == Some("error") {
                return Ok(());
            }
            // Round 3 #4: run awaited policy/store reads FIRST, then run the
            // synchronous live worker grant check LAST at the exact relay boundary.
            actions::read_parent(&self.state.hub, self.state.store.as_ref(), self.meta).await?;
            if super::superagent::restricted(self.state, self.meta).await? {
                return Err("superagent_scope_denied".to_owned());
            }
            super::managed_calls::authorize(self.state, self.connection, self.grant)
                .map_err(str::to_owned)?;
            // Round 3 #5: reserve the notice synchronously across the sandbox write
            // + flush so the dispatcher cannot claim it before `commit_after_relay`.
            if let Ok(call_id) = arg_str(args, "call_id") {
                let completion_id = format!("{}{call_id}", crate::agent_model::CALL_NOTICE_PREFIX);
                if !self
                    .state
                    .hub
                    .try_reserve_result_relay(&self.meta.id, &completion_id)
                {
                    return Err("notice_dispatching".to_owned());
                }
                self.reserved_relays.lock().push(completion_id);
            }
            Ok(())
        })
    }

    fn commit_after_relay<'a>(
        &'a self,
        op: &'a str,
        args: &'a Value,
        reply: &'a Value,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            if op != "calls.result" {
                return;
            }
            let Some(ok_payload) = reply.get("ok") else {
                return;
            };
            if ok_payload.get("state").and_then(Value::as_str) == Some("error") {
                return;
            }
            let Ok(call_id) = arg_str(args, "call_id") else {
                return;
            };
            let completion_id = format!("{}{call_id}", crate::agent_model::CALL_NOTICE_PREFIX);
            // Round 3 #5: synchronously promote the pre-relay reservation into a
            // durable `pending_result_consumptions` fence BEFORE any await, then
            // run bounded settlement retries in a tracked background task that
            // survives beyond the CodeAct broker deadline and drains on shutdown.
            {
                let mut reserved = self.reserved_relays.lock();
                if let Some(pos) = reserved.iter().position(|id| id == &completion_id) {
                    reserved.swap_remove(pos);
                }
            }
            self.state.hub.promote_result_relay_to_pending_consumption(
                &self.meta.id,
                call_id,
                &completion_id,
            );
            let rx = super::managed_calls::spawn_commit_windowed_result(
                self.state,
                &self.meta.id,
                call_id,
                &completion_id,
            );
            if matches!(rx.await, Ok(Err(()))) {
                self.unresolved_notice_settlements
                    .lock()
                    .push(call_id.to_owned());
            }
        })
    }
}

impl SessionHost<'_> {
    async fn list_calls(&self, args: &Value) -> Result<Value, String> {
        only_keys(args, &["before", "limit"])?;
        let before = args
            .get("before")
            .map(|_| arg_str(args, "before"))
            .transpose()?;
        let limit = page_limit(args, 20, 100)?;
        let rows = self.ledger.list(before).await.map_err(|_| "unavailable")?;
        let next = (rows.len() >= limit).then(|| rows[limit - 1].call_id.clone());
        let page: Vec<_> = rows.iter().take(limit).collect();
        let opted_in_ids: Vec<String> = page
            .iter()
            .filter(|row| row.labels.get("notify").map(String::as_str) == Some("parent"))
            .map(|row| row.call_id.clone())
            .collect();
        let deliveries = if opted_in_ids.is_empty() {
            std::collections::HashMap::new()
        } else if let Some(store) = self.state.store.as_ref() {
            store
                .call_notice_deliveries_for_parent(&self.meta.id, &opted_in_ids)
                .await
                .unwrap_or_default()
        } else {
            std::collections::HashMap::new()
        };
        actions::read_parent(&self.state.hub, self.state.store.as_ref(), self.meta).await?;
        let mut calls = Vec::with_capacity(page.len());
        for row in page {
            let summary = row.summary();
            let mut item = json!({"call_id":row.call_id,"request_id":row.request_id,"provider":row.provider,
                    "state":row.state,"purpose":row.purpose,"updated_at_ms":row.updated_at_ms,
                    "created_at_ms":row.created_at_ms,"started_at_ms":row.started_at_ms,"finished_at_ms":row.finished_at_ms,
                    "configuration":row.configuration,"preset":row.preset,"provider_account_id":row.provider_account_id,
                    "labels":row.labels,"input_revision":row.input_revision,
                    "usage":summary.usage,"reused_from":summary.reused_from,
                    "has_result":summary.has_result,"verdict":summary.verdict,"findings":summary.finding_count});
            if let Some(delivery) = deliveries.get(&row.call_id) {
                item["notice_delivery"] = json!(delivery);
            }
            super::managed_calls::waiting_for::add(self.state, row, &mut item).await;
            calls.push(item);
        }
        Ok(json!({"calls":calls,"next_before":next}))
    }

    async fn stage_call_result(
        &self,
        args: &Value,
        budget: &matrix_codeact_runtime::CallBudget<'_>,
    ) -> Result<Value, String> {
        only_keys(args, &["call_id", "offset", "chars", "compact"])?;
        self.observed_ops.lock().push("calls.result".to_owned());
        if args.get("offset").and_then(Value::as_u64).unwrap_or(0) > 0 {
            self.observed_paginated
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let call_id = arg_str(args, "call_id")?.to_owned();
        let inherited =
            inherited_calls::ledger(self.state, self.meta, self.ledger, &call_id).await?;
        super::managed_calls::prepare_windowed_result(
            self.state,
            self.meta,
            inherited.as_ref().unwrap_or(self.ledger),
            &call_id,
            budget,
            |result| result_window(result, args),
        )
        .await
        .map(errors::pending_call_result)
    }

    async fn read_call_result(
        &self,
        args: &Value,
        budget: Option<&matrix_codeact_runtime::CallBudget<'_>>,
    ) -> Result<Value, String> {
        only_keys(args, &["call_id", "offset", "chars", "compact"])?;
        self.observed_ops.lock().push("calls.result".to_owned());
        if args.get("offset").and_then(Value::as_u64).unwrap_or(0) > 0 {
            self.observed_paginated
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let call_id = arg_str(args, "call_id")?.to_owned();
        let inherited =
            inherited_calls::ledger(self.state, self.meta, self.ledger, &call_id).await?;
        super::managed_calls::read_windowed_result(
            self.state,
            self.meta,
            inherited.as_ref().unwrap_or(self.ledger),
            &call_id,
            budget,
            |result| result_window(result, args),
        )
        .await
        .map(errors::pending_call_result)
    }
    async fn preference_read(&self, args: &Value) -> Result<Value, String> {
        only_keys(args, &["scope"])?;
        if args["scope"] == crate::store::preferences::SKILLS_SCOPE {
            let owner = super::cowboy_skills::resolve_skills_owner(self.state, self.meta).await?;
            return super::preferences::read_value(
                self.state,
                &owner,
                crate::store::preferences::SKILLS_SCOPE,
            )
            .await
            .map_err(str::to_owned);
        }
        let owner = self
            .meta
            .owner_user_id
            .as_deref()
            .ok_or("permission_denied")?;
        if let Some(scope) = crate::review_directory::scope_arg(&args["scope"]) {
            return review_defaults::read(self.state, self.meta, owner, scope)
                .await
                .map_err(str::to_owned);
        }
        super::preferences::read_value(self.state, owner, arg_str(args, "scope")?)
            .await
            .map(crate::superagent::settings_discovery)
            .map_err(str::to_owned)
    }

    async fn discovery(&self, op: &str, args: &Value) -> Result<Option<Value>, String> {
        authorize_tool(self.state, self.meta, op).await?;
        automation_actions::enforce_read_scope(self.state, self.meta, op, args).await?;
        if super::superagent::restricted(self.state, self.meta).await?
            && !matches!(
                op,
                "api.help" | "superagent.catalog" | "superagent.document" | "superagent.context"
            )
        {
            return Err("superagent_scope_denied".into());
        }
        self.observed_ops.lock().push(op.to_owned());
        Ok(Some(match op {
            "automations.list"
            | "automations.get"
            | "automations.runs"
            | "automations.run_detail"
            | "automations.triage" => {
                automation_actions::read(self.state, self.meta, op, args.clone()).await?
            }
            "superagent.catalog" | "superagent.document" | "superagent.context" => {
                super::superagent::read(self.state, self.meta, op, args.clone()).await?
            }
            "control.list" | "control.describe" | "control.read" => {
                control::read(self.state, self.meta, op, args.clone()).await?
            }
            "machines.list"
            | "machines.read"
            | "configuration.schema"
            | "configuration.read"
            | "usage.diagnostics" => observations::read(self.state, self.meta, op, args).await?,
            "api.help" => {
                if let Some(topic) = args.get("topic").and_then(Value::as_str) {
                    *self.observed_help_topic.lock() = Some(topic.to_owned());
                }
                let mut value = manifest::help(args, &self.exposure, self.meta)?;
                crate::agent_api::append_docs_guidance(
                    args["topic"].as_str().unwrap_or_default(),
                    &mut value,
                    || super::pinned_docs::review_guidance(self.state, self.meta),
                )
                .await;
                value
            }
            "widgets.list" | "widgets.read" => {
                widgets::read(self.state, self.meta, op, args).await?
            }
            "docs.list" | "docs.read" => docs::read(self.state, self.meta, op, args).await?,
            _ => return Ok(None),
        }))
    }

    /// Call observations share the gateway's exact contract.
    async fn code(&self, op: &str, args: &Value) -> Result<Value, String> {
        code_reads::read(self.state, self.meta, op, args).await
    }

    async fn account_usage(&self, args: &Value) -> Result<Value, String> {
        only_keys(args, &["account_id"])?;
        let owner = actions::account_owner(self.state, self.meta).await?;
        let account = arg_str(args, "account_id")?
            .parse()
            .map_err(str::to_owned)?;
        let value =
            super::provider_accounts::usage::read_one(&self.state.accounts, &owner, &account)
                .await
                .map_err(str::to_owned)?;
        actions::read_parent(&self.state.hub, self.state.store.as_ref(), self.meta).await?;
        Ok(value)
    }

    async fn account_browser(&self, args: &Value) -> Result<Value, String> {
        only_keys(args, &["account_id", "machine_id"])?;
        let owner = actions::account_owner(self.state, self.meta).await?;
        let account = crate::provider_account::ProviderAccountId::try_from(
            arg_str(args, "account_id")?.to_owned(),
        )
        .map_err(|_| "invalid_argument".to_owned())?;
        let machine = match args.get("machine_id") {
            None | Some(Value::Null) => None,
            Some(_) => Some(arg_str(args, "machine_id")?),
        };
        super::provider_accounts::browser::state_value(
            &self.state.accounts,
            &owner,
            &account,
            machine,
        )
        .await
        .map_err(str::to_owned)
    }

    async fn resolve_models(&self, args: Value) -> Result<Value, String> {
        let result =
            super::managed_calls::resolve_models(self.state, self.meta, self.ledger, args).await?;
        actions::read_parent(&self.state.hub, self.state.store.as_ref(), self.meta).await?;
        Ok(result)
    }

    async fn call_capabilities(&self, args: &Value) -> Result<Value, String> {
        only_keys(args, &["capability", "if_revision"])?;
        if let Some(capability) = args.get("capability") {
            let capability = capability.as_str().ok_or("invalid_argument")?;
            if !cowboy_provider_sdk::ManagedRuntimeProfile::ImageV1
                .capabilities()
                .contains(&capability)
            {
                return Err("unsupported_capability".into());
            }
            let if_revision = args
                .get("if_revision")
                .map(|value| value.as_str().ok_or("invalid_argument"))
                .transpose()?;
            let value = super::managed_calls::image_capabilities(
                self.state,
                self.meta,
                self.ledger,
                capability,
                if_revision,
            )
            .await;
            actions::read_parent(&self.state.hub, self.state.store.as_ref(), self.meta).await?;
            return Ok(value);
        }
        if args.get("if_revision").is_some() {
            return Err("invalid_argument".into());
        }
        self.calls(Action::Capabilities {}).await
    }

    async fn calls(&self, action: Action) -> Result<Value, String> {
        let mut value =
            super::managed_calls::dispatch_calls(self.state, self.meta, self.ledger, action).await;
        if let Some(error) = errors::managed_call_failure(&value) {
            return Err(error);
        }
        if let Some(object) = value.as_object_mut() {
            // CLI-only fields: the program needs no argv or wire schema.
            object.remove("schema");
            object.remove("next");
        }
        Ok(value)
    }
}

fn session_view(info: &SessionInfo) -> Value {
    let meta = &info.meta;
    json!({
        "id": meta.id,
        "title": meta.title,
        "provider": meta.provider,
        "provider_account_id": meta.provider_account_id,
        "provider_version": meta.provider_version,
        "status": meta.status,
        "machine": meta.machine_id,
        "workspace": meta.workspace_name.as_ref().or(meta.workspace_id.as_ref()),
        "cwd": meta.cwd,
        "execution": meta.execution_binding.as_ref().and_then(|b| b.for_runtime(&meta.machine_id, &meta.cwd).ok())
            .map(|b| json!({"machine":b.environment.machine_id,"workspace":b.workspace.id,"cwd":b.workspace.cwd})),
        "paused": meta.paused,
        "queued": info.queue_count,
        "drafts": info.drafts_count,
        "events": info.event_count,
        "background_tasks": meta.background_tasks,
        "context": (meta.context_size > 0).then(|| {
            let mut context = json!({"used": meta.context_used, "size": meta.context_size});
            // A completed compaction made the reading history until the next report.
            if meta.context_usage_stale() {
                context["stale_after_compaction"] = json!(true);
            }
            context
        }),
    })
}

fn message_view(message: &QueuedMessage) -> Value {
    let mut view = json!({
        "id": message.id,
        "text": message.text,
        "attachments": message.content.iter()
            .filter(|block| block.get("type").and_then(Value::as_str) != Some("text"))
            .count(),
    });
    if message.text.is_empty() {
        view["text"] = json!(content_text(&message.content));
    }
    if let Some(schedule) = &message.schedule {
        view["scheduled_at_ms"] = json!(schedule.fire_at_ms);
    }
    view
}

fn message_page(messages: &[QueuedMessage], args: &Value) -> Result<Value, String> {
    let limit = page_limit(args, 20, 100)?;
    let start = after_id(args)?
        .map(|id| {
            messages
                .iter()
                .position(|message| message.id == id)
                .map(|index| index + 1)
                .ok_or_else(|| "invalid_cursor: after message id not found in current queue/drafts; restart without after".to_owned())
        })
        .transpose()?
        .unwrap_or(0);
    require_page(args, messages.len().saturating_sub(start), limit)?;
    let chars = arg_chars(args, 400, 4000)?;
    messages
        .iter()
        .skip(start)
        .take(limit)
        .map(|message| {
            let mut value = message_view(message);
            if !explicit_arg(args, "chars")
                && value["text"]
                    .as_str()
                    .is_some_and(|text| text.chars().count() > chars as usize)
            {
                return Err("text_window_required".into());
            }
            text_window(&mut value, "text", &json!({"chars":chars}))?;
            Ok(value)
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Value::Array)
}

async fn document_page(
    store: &crate::store::Store,
    owner: &str,
    args: &Value,
) -> Result<Value, String> {
    only_keys(args, &["after", "limit", "include_deleted"])?;
    let after = after_id(args)?;
    let deleted = optional_bool(args, "include_deleted")?;
    let limit = page_limit(args, 50, 200)?;
    // One lookahead row distinguishes a complete legacy read from a page.
    // The default is 50, so lookahead stays inside the store's 200-row bound.
    let fetch = limit + usize::from(!explicit_arg(args, "limit"));
    let documents = store
        .draft_documents_page(owner, after, fetch as i64, deleted)
        .await
        .map_err(|_| "unavailable")?;
    require_page(args, documents.len(), limit)?;
    Ok(Value::Array(
        documents
            .iter()
            .map(|document| document_view(document, false))
            .collect(),
    ))
}

fn document_view(document: &crate::store::draft_documents::DraftDocument, body: bool) -> Value {
    let mut view = serde_json::to_value(document).unwrap_or(Value::Null);
    if let Some(object) = view.as_object_mut() {
        let attachments = object
            .remove("attachments")
            .and_then(|value| value.as_array().map(Vec::len))
            .unwrap_or(0);
        if body {
            object.insert("attachments".into(), json!(attachments));
        } else {
            object.remove("body");
        }
    }
    view
}

fn optional_bool(args: &Value, key: &str) -> Result<bool, String> {
    match args.get(key) {
        None => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(format!("invalid_argument: {key} must be a boolean")),
    }
}

/// Unicode scalar offsets, never byte slices. Explicit windows let a program
/// read a large retained value without first exceeding the broker's budget.
fn text_window(value: &mut Value, field: &str, args: &Value) -> Result<(), String> {
    let offset = usize::try_from(arg_u64(args, "offset", 0, u64::from(u32::MAX))?)
        .map_err(|_| "invalid_argument")?;
    let count = usize::try_from(arg_chars(args, 1000, 4000)?).map_err(|_| "invalid_argument")?;
    if let Some(text) = value[field].as_str() {
        let total = text.chars().count();
        // Older callers may append to an unwindowed document or treat a call
        // result as complete. Never silently turn that full read into a prefix.
        if !explicit_arg(args, "offset") && !explicit_arg(args, "chars") && total > count {
            return Err("text_window_required".into());
        }
        let offset = offset.min(total);
        let body: String = text.chars().skip(offset).take(count).collect();
        let end = offset + body.chars().count();
        value[field] = json!(body);
        value["range"] = json!({"offset":offset,"next":(end<total).then_some(end),"total":total});
    }
    Ok(())
}

fn content_text(content: &[Value]) -> String {
    content
        .iter()
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
}

// ---------------------------------------------------------------------------
// Transcript projection: chunks coalesce into messages, tool updates into
// their call, thoughts are omitted.

const EVENT_KINDS: &[&str] = &[
    "user",
    "agent",
    "tool",
    "plan",
    "permission",
    "turn_end",
    "lifecycle",
];

/// Accepts the Provider-transcript names agents guess (`assistant`,
/// `user_message`, `tool_call`, `tool_use`) for Cowboy's kinds.
fn normalize_event_kind(kind: &str) -> &str {
    match kind.strip_suffix("_message").unwrap_or(kind) {
        "assistant" => "agent",
        "tool_call" | "tool_use" => "tool",
        kind => kind,
    }
}

struct EventQuery {
    after: Option<u64>,
    before: Option<u64>,
    limit: usize,
    chars: usize,
    kinds: Vec<String>,
}

impl EventQuery {
    fn parse(args: &Value) -> Result<Self, String> {
        let optional = |key: &str| match args.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(value) => value
                .as_u64()
                .map(Some)
                .ok_or_else(|| format!("invalid_argument: {key} must be an event seq integer")),
        };
        let invalid_kinds = |kind: &Value| {
            format!(
                "invalid_argument: kinds must be an array of {}; {kind} is not one",
                EVENT_KINDS.join(", ")
            )
        };
        let kinds = match args.get("kinds") {
            None | Some(Value::Null) => EVENT_KINDS
                .iter()
                .filter(|kind| **kind != "lifecycle")
                .map(|kind| (*kind).to_owned())
                .collect(),
            Some(Value::Array(kinds)) => kinds
                .iter()
                .map(|kind| {
                    kind.as_str()
                        .map(normalize_event_kind)
                        .filter(|kind| EVENT_KINDS.contains(kind))
                        .map(str::to_owned)
                        .ok_or_else(|| invalid_kinds(kind))
                })
                .collect::<Result<_, _>>()?,
            Some(other) => return Err(invalid_kinds(other)),
        };
        Ok(Self {
            after: optional("after")?,
            before: optional("before")?,
            limit: page_limit(args, 20, 100)?,
            chars: usize::try_from(arg_chars(args, 400, 4000)?).unwrap_or(4000),
            kinds,
        })
    }

    fn page(&self, window: &[Envelope], reached_start: bool) -> Value {
        // Select raw boundaries before folding tools across messages. Otherwise
        // reverse paging can discard a tool's final update with its older start.
        // Contiguous message chunks still count as one group, so streaming does
        // not turn a message into hundreds of tiny pages.
        let mut groups: Vec<Item> = coalesce(window, false)
            .into_iter()
            .filter(|item| self.kinds.iter().any(|kind| kind == item.kind))
            .collect();
        let (more, next, selected) = if self.after.is_some() {
            let more = groups.len() > self.limit || window.len() == EVENT_WINDOW;
            let cursor = groups
                .get(self.limit)
                .map(|item| item.seq.saturating_sub(1))
                .or_else(|| window.last().map(|event| event.seq));
            let end = cursor.map_or(window.len(), |seq| {
                window.partition_point(|event| event.seq <= seq)
            });
            (
                more,
                cursor.map(|after| json!({"after":after})),
                &window[..end],
            )
        } else {
            let more = groups.len() > self.limit || !reached_start;
            let trimmed = groups.len() > self.limit;
            groups.drain(..groups.len().saturating_sub(self.limit));
            let cursor = if trimmed {
                groups.first().map(|item| item.seq)
            } else {
                window.first().map(|event| event.seq)
            };
            let start = cursor.map_or(0, |seq| window.partition_point(|event| event.seq < seq));
            (
                more,
                cursor.map(|before| json!({"before":before})),
                &window[start..],
            )
        };
        let items: Vec<Item> = coalesce(selected, true)
            .into_iter()
            .filter(|item| self.kinds.iter().any(|kind| kind == item.kind))
            .collect();
        let more = more && next.is_some();
        json!({
            "items": items.iter().map(|item| item.view(self.chars)).collect::<Vec<_>>(),
            "reached_start": reached_start && !more,
            "more": more,
            "next": if more { next } else { None },
        })
    }
}

struct Item {
    seq: u64,
    to: u64,
    kind: &'static str,
    text: String,
    tool: Option<Map<String, Value>>,
}

impl Item {
    fn view(&self, chars: usize) -> Value {
        let mut view = json!({"seq": self.seq, "to": self.to, "kind": self.kind});
        if !self.text.is_empty() {
            let mut text: String = self.text.chars().take(chars).collect();
            if text.len() < self.text.len() {
                view["truncated"] = json!(true);
            } else {
                text = self.text.clone();
            }
            view["text"] = json!(text);
        }
        if let Some(tool) = &self.tool {
            view["tool"] = Value::Object(tool.clone());
        }
        view
    }
}

fn block_text(block: &Value) -> String {
    match block.get("type").and_then(Value::as_str) {
        Some("text") => block
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        Some(other) => format!("[{other}]"),
        None => String::new(),
    }
}

fn coalesce(window: &[Envelope], fold_tools: bool) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::new();
    let mut tools: HashMap<String, usize> = HashMap::new();
    for envelope in window {
        let seq = envelope.seq;
        let (kind, text, tool): (&'static str, String, Option<Map<String, Value>>) = match &envelope
            .event
        {
            Event::Update { update } => match update.get("sessionUpdate").and_then(Value::as_str) {
                Some("user_message_chunk") => ("user", block_text(&update["content"]), None),
                Some("agent_message_chunk") => ("agent", block_text(&update["content"]), None),
                Some(tag @ ("tool_call" | "tool_call_update")) => {
                    let id = update
                        .get("toolCallId")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    let mut fields = Map::new();
                    for (from, to) in [("title", "title"), ("status", "status"), ("kind", "kind")] {
                        if let Some(value) = update.get(from).filter(|v| !v.is_null()) {
                            fields.insert(to.into(), value.clone());
                        }
                    }
                    if fold_tools && let Some(index) = tools.get(&id).copied() {
                        let item = &mut items[index];
                        item.to = seq;
                        if let Some(tool) = &mut item.tool {
                            tool.extend(fields);
                        }
                        continue;
                    }
                    if tag == "tool_call_update" && id.is_empty() {
                        continue;
                    }
                    fields.insert("id".into(), json!(id));
                    tools.insert(id, items.len());
                    ("tool", String::new(), Some(fields))
                }
                Some("plan") => {
                    let text = update
                        .get("entries")
                        .and_then(Value::as_array)
                        .map(|entries| {
                            entries
                                .iter()
                                .map(|entry| {
                                    format!(
                                        "[{}] {}",
                                        entry["status"].as_str().unwrap_or("?"),
                                        entry["content"].as_str().unwrap_or_default()
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join("\n")
                        })
                        .unwrap_or_default();
                    ("plan", text, None)
                }
                _ => continue,
            },
            Event::PermissionRequest { tool_call, .. } => (
                "permission",
                tool_call["title"].as_str().unwrap_or_default().to_owned(),
                None,
            ),
            Event::Lifecycle { status, detail } => (
                "lifecycle",
                format!(
                    "{}{}",
                    serde_json::to_value(status)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_owned))
                        .unwrap_or_default(),
                    detail
                        .as_ref()
                        .map(|d| format!(": {d}"))
                        .unwrap_or_default()
                ),
                None,
            ),
            Event::TurnEnd { stop_reason, .. } => ("turn_end", stop_reason.clone(), None),
            Event::PermissionResolved { .. } => continue,
        };
        if matches!(kind, "user" | "agent")
            && let Some(last) = items.last_mut()
            && last.kind == kind
        {
            last.text.push_str(&text);
            last.to = seq;
            continue;
        }
        items.push(Item {
            seq,
            to: seq,
            kind,
            text,
            tool,
        });
    }
    items
}

// ---------------------------------------------------------------------------
/// The three largest top-level fields (or array items) of an oversized
/// result, so the caller can project it in one retry instead of guessing.
fn largest_fields(result: &Value) -> Value {
    let size = |value: &Value| serde_json::to_vec(value).map_or(0, |bytes| bytes.len());
    let mut fields: Vec<(String, usize)> = match result {
        Value::Object(map) => map
            .iter()
            .map(|(key, value)| (bounded(key, 40), size(value)))
            .collect(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(index, value)| (format!("[{index}]"), size(value)))
            .collect(),
        _ => Vec::new(),
    };
    fields.sort_by_key(|field| std::cmp::Reverse(field.1));
    fields.truncate(3);
    Value::Array(
        fields
            .into_iter()
            .map(|(field, bytes)| json!({"field":field,"bytes":bytes}))
            .collect(),
    )
}

fn finish(done: bool, mut frame: Value, spill: impl FnOnce(&Value) -> Option<Value>) -> Value {
    let logs = frame
        .get("logs")
        .and_then(Value::as_str)
        .filter(|logs| !logs.is_empty())
        .map(|logs| logs[..logs.floor_char_boundary(MAX_LOG_BYTES.min(logs.len()))].to_owned());
    let mut value = if done {
        let result = frame.get_mut("value").map_or(Value::Null, Value::take);
        let size = serde_json::to_vec(&result).map_or(usize::MAX, |bytes| bytes.len());
        if size > MAX_RESULT_BYTES {
            spill(&result).unwrap_or_else(|| json!({"schema":1,"state":"error","error":{"code":"result_too_large","bytes":size,
                "limit":MAX_RESULT_BYTES,"largest":largest_fields(&result),
                "message":"return a projection: map to the needed fields or pass a smaller limit; calls.result accepts up to chars:12000 (auto-fitted to 16 KiB) and other text reads up to chars:4000, continuing from range.next"}}))
        } else {
            json!({"schema":1,"state":"ok","value":result})
        }
    } else {
        // Only a bounded code and message cross back; a thrown object is
        // program-controlled and must not bypass the result budget.
        let failure = frame.get("error");
        let code = failure
            .and_then(|error| error.get("code"))
            .and_then(Value::as_str)
            .filter(|code| {
                !code.is_empty()
                    && code.len() <= 64
                    && code
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
            })
            .unwrap_or("program_error");
        let mut error = errors::read_problem(code);
        if let Some(message) = failure
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .filter(|message| !message.is_empty())
        {
            error["message"] =
                if matches!(code, "program_error" | "compile_error" | "result_not_json") {
                    json!(format!(
                        "{}; {}",
                        bounded(message, 1700),
                        error["message"].as_str().unwrap_or_default()
                    ))
                } else {
                    json!(message.chars().take(2000).collect::<String>())
                };
        }
        json!({"schema":1,"state":"error","error":error})
    };
    if let Some(logs) = logs {
        value["logs"] = json!(logs);
    }
    value
}

async fn authorize_tool(
    state: &AppState,
    meta: &SessionMeta,
    op: &str,
) -> Result<(), &'static str> {
    match Box::pin(crate::server::agents::policy::current(state, &meta.id)).await {
        Ok(None) => Ok(()),
        Ok(Some(policy)) if policy.permits_tool(op) => Ok(()),
        _ => Err("mandatory_policy_denied"),
    }
}

#[cfg(test)]
mod tests;

//! Same-owner session observations. Queue/log visibility is checked under the
//! Hub lock that copies the data; no worker is started or woken by these reads.
use super::*;

#[cfg(test)]
mod tests;

fn visible(meta: &SessionMeta, owner: Option<&str>) -> bool {
    !meta.system && !meta.closing && meta.owner_user_id.as_deref() == owner
}

pub(super) struct ListFilter {
    query: Option<String>,
    exact: Vec<(&'static str, String)>,
}

impl ListFilter {
    pub(super) fn parse(args: &Value) -> Result<Self, String> {
        let query = match args.get("query") {
            None => None,
            Some(Value::String(text))
                if !text.trim().is_empty() && text.len() <= 256 && !text.contains('\0') =>
            {
                Some(text.to_lowercase())
            }
            _ => {
                return Err(
                    "invalid_argument: query must be non-empty text up to 256 bytes".into(),
                );
            }
        };
        let mut exact = Vec::new();
        for key in ["provider", "machine", "workspace"] {
            if args.get(key).is_some() {
                exact.push((key, arg_str(args, key)?.to_owned()));
            }
        }
        Ok(Self { query, exact })
    }

    pub(super) fn matches(&self, meta: &SessionMeta) -> bool {
        self.exact.iter().all(|(key, value)| match *key {
            "provider" => meta.provider == *value,
            "machine" => meta.machine_id == *value,
            _ => {
                meta.workspace_id.as_deref() == Some(value)
                    || meta.workspace_name.as_deref() == Some(value)
            }
        }) && self.query.as_ref().is_none_or(|query| {
            [
                &meta.id,
                &meta.title,
                &meta.cwd,
                &meta.provider,
                &meta.machine_id,
            ]
            .into_iter()
            .chain(meta.workspace_name.iter())
            .chain(meta.workspace_id.iter())
            .any(|field| field.to_lowercase().contains(query))
        })
    }
}

/// One page of the owner's visible sessions in stable ID order. `next` is the
/// cursor for the following page and `null` only when this page reached the
/// end: a bare array made a full first page indistinguishable from the whole
/// set (2026-10-31: an operator's idle-session sweep missed every session
/// after the default 50).
pub(super) fn list(
    hub: &crate::core::Hub,
    owner: Option<&str>,
    args: &Value,
) -> Result<Value, String> {
    only_keys(
        args,
        &[
            "status",
            "limit",
            "after",
            "query",
            "provider",
            "machine",
            "workspace",
        ],
    )?;
    let filter = ListFilter::parse(args)?;
    let status = match args.get("status") {
        None | Some(Value::Null) => None,
        Some(Value::String(status)) if status.len() <= 32 => Some(status.as_str()),
        Some(_) => {
            return Err("invalid_argument: status must be a string of at most 32 bytes".into());
        }
    };
    let limit = page_limit(args, 50, 200)?;
    let after = after_id(args)?;
    let mut rows = hub.session_list_filtered(|row| row == owner);
    rows.sort_by(|a, b| a.id.cmp(&b.id));
    let mut sessions: Vec<Value> = rows
        .into_iter()
        .filter(|meta| visible(meta, owner) && after.is_none_or(|after| meta.id.as_str() > after))
        .filter_map(|meta| hub.session_info(&meta.id))
        .filter(|info| visible(&info.meta, owner) && filter.matches(&info.meta))
        .map(|info| session_view(&info))
        .filter(|view| status.is_none_or(|status| view["status"] == status))
        .take(limit + 1)
        .collect();
    let next = (sessions.len() > limit).then(|| {
        sessions.truncate(limit);
        sessions[limit - 1]["id"].clone()
    });
    Ok(json!({"sessions": sessions, "next": next}))
}

fn history_query(args: &Value) -> Result<(EventQuery, u64), String> {
    only_keys(args, &["before", "limit", "chars", "kinds"])?;
    let query = EventQuery::parse(args)?;
    let before = query.before.unwrap_or(i64::MAX as u64);
    if before > i64::MAX as u64 {
        return Err(format!(
            "invalid_argument: before must be an integer 0..={}",
            i64::MAX
        ));
    }
    Ok((query, before))
}

/// Unregistered read edge for the session actor. The caller supplies fresh
/// metadata from the same ownership lifetime, including after storage I/O.
pub async fn actor_transcript(
    view: &mut crate::core::TranscriptView,
    current: impl Fn() -> Option<SessionMeta>,
    parent: &SessionMeta,
    op: &str,
    mut args: Value,
) -> Result<Value, String> {
    let (namespace, method) = op.split_once('.').ok_or("unknown_operation")?;
    let id = match namespace {
        "session" => parent.id.clone(),
        "sessions" => {
            let id = arg_str(&args, "session_id")?.to_owned();
            args.as_object_mut()
                .ok_or("invalid_argument")?
                .remove("session_id");
            id
        }
        _ => return Err("unknown_operation".into()),
    };
    if id != view.session_id() {
        return Err("not_found".into());
    }
    let check = || {
        current()
            .filter(|meta| meta.id == id && visible(meta, parent.owner_user_id.as_deref()))
            .ok_or("not_found")
    };
    let status = check()?.status;
    let result = match method {
        "events" => {
            only_keys(&args, &["after", "before", "limit", "chars", "kinds"])?;
            let query = EventQuery::parse(&args)?;
            let (rows, start) = view
                .log_window(status, query.after, query.before, EVENT_WINDOW)
                .await
                .map_err(|error| {
    tracing::warn!(%error, session = view.session_id(), "transcript window unavailable");
    "session_unavailable"
})?;
            Ok(query.page(&rows, start))
        }
        "history" => {
            let (query, before) = history_query(&args)?;
            let (rows, _, start) = view
                .history_page(before, crate::core::HISTORY_PAGE)
                .await
                .map_err(|error| {
    tracing::warn!(%error, session = view.session_id(), "transcript history unavailable");
    "unavailable"
})?;
            Ok(query.page(&rows, start))
        }
        "search" => event_reads::actor_search(view, &args).await,
        "event" => event_reads::actor_event(view, &args).await,
        _ => return Err("unknown_operation".into()),
    };
    check()?;
    let mut reply = result?;
    if matches!(method, "history" | "search") {
        reply["source"] = json!(if view.has_pending() {
            "memory"
        } else {
            "durable"
        });
    }
    Ok(reply)
}

pub(super) async fn history(
    hub: &crate::core::Hub,
    store: Option<&crate::store::Store>,
    parent: &SessionMeta,
    other_session: bool,
    mut args: Value,
) -> Result<Value, String> {
    let id = if other_session {
        let id = arg_str(&args, "session_id")?.to_owned();
        args.as_object_mut()
            .ok_or("invalid_argument")?
            .remove("session_id");
        id
    } else {
        parent.id.clone()
    };
    let (query, before) = history_query(&args)?;
    let allowed = |meta: &SessionMeta| visible(meta, parent.owner_user_id.as_deref());
    let (events, reached_start, source) = if let Some(store) = store {
        hub.session_info(&id)
            .filter(|info| allowed(&info.meta))
            .ok_or("not_found")?;
        let (events, _, reached_start) = store
            .history_page(&id, before, crate::core::HISTORY_PAGE)
            .await
            .map_err(|_| "unavailable")?;
        // Recheck after storage I/O; closing or transferring the target must
        // not let a stale authorization release its archived conversation.
        hub.session_info(&id)
            .filter(|info| allowed(&info.meta))
            .ok_or("not_found")?;
        (events, reached_start, "durable")
    } else {
        let (events, reached_start) = hub
            .log_window(&id, None, Some(before), crate::core::HISTORY_PAGE, allowed)
            .ok_or("not_found")?;
        (events, reached_start, "memory")
    };
    let mut value = query.page(&events, reached_start);
    value["source"] = json!(source);
    Ok(value)
}

fn message_id_hint(namespace: &str) -> &'static str {
    if namespace == "sessions" {
        "message reads queued/draft messages by string message_id (from sessions.queue()/sessions.drafts()); for transcript events by numeric seq use sessions.event(session_id, seq, {path: \"/update/content/text\", offset: 0, chars: 4000})"
    } else {
        "message reads queued/draft messages by string message_id (from session.queue()/session.drafts()); for transcript events by numeric seq use session.event(seq, {path: \"/update/content/text\", offset: 0, chars: 4000})"
    }
}

pub(super) async fn read(
    hub: &crate::core::Hub,
    catalog: &crate::provider_catalog::ProviderCatalog,
    parent: &SessionMeta,
    op: &str,
    mut args: Value,
) -> Result<Value, String> {
    let (namespace, method) = op.split_once('.').ok_or("unknown_operation")?;
    let id = if namespace == "sessions" {
        let key = if matches!(method, "info" | "usage") {
            "id"
        } else {
            "session_id"
        };
        let id = arg_str(&args, key)?.to_owned();
        args.as_object_mut().ok_or("invalid_argument")?.remove(key);
        id
    } else {
        parent.id.clone()
    };
    let owner = parent.owner_user_id.as_deref();
    match method {
        "info" | "usage" => {
            only_keys(&args, &[])?;
            let info = hub
                .session_info(&id)
                .filter(|info| visible(&info.meta, owner))
                .ok_or("not_found")?;
            if method == "info" {
                let mut view = session_view(&info);
                let key = format!("{}{id}", crate::core::settings_keys::DELEGATION_TASK_PREFIX);
                if let Some(delegation) = hub.setting(&key) {
                    view["delegation"] = delegation;
                }
                return Ok(view);
            }
            let meta = &info.meta;
            Ok(json!({
                "session_id": id,
                "provider": meta.provider,
                "account": catalog.account_usage_provider(&meta.provider, &meta.provider_version, &meta.provider_generation_digest),
                "context": session_view(&info)["context"],
                "usage": meta.usage,
            }))
        }
        "queue" | "drafts" | "message" => {
            if method == "message" {
                only_keys(&args, &["id", "offset", "chars"])?;
            } else {
                only_keys(&args, &["after", "limit", "chars"])?;
            }
            if hub.is_actor_session(&id)
                && !hub.has_actor_rows(&id)
                && (hub.session_info(&id)).is_some_and(|info| visible(&info.meta, owner))
            {
                return Err("queue_unavailable: another part of Matrix keeps this queue".into());
            }
            let (queue, drafts) = hub
                .queue_and_drafts(&id, |meta| visible(meta, owner))
                .ok_or("not_found")?;
            if method == "message" {
                let id = arg_str(&args, "id").map_err(|_| {
                    format!(
                        "invalid_argument: id must be a string message_id; {}",
                        message_id_hint(namespace)
                    )
                })?;
                let message = queue
                    .iter()
                    .chain(&drafts)
                    .find(|message| message.id == id)
                    .ok_or_else(|| format!("not_found: {}", message_id_hint(namespace)))?;
                let mut value = message_view(message);
                text_window(&mut value, "text", &args)?;
                return Ok(value);
            }
            message_page(if method == "queue" { &queue } else { &drafts }, &args)
        }
        "events" => {
            only_keys(&args, &["after", "before", "limit", "chars", "kinds"])?;
            let query = EventQuery::parse(&args)?;
            hub.session_info(&id)
                .filter(|info| visible(&info.meta, owner))
                .ok_or("not_found")?;
            if !hub
                .ensure_resident(&id, "mcp_history")
                .await
                .map_err(|_| "session_unavailable")?
            {
                return Err("not_found".into());
            }
            let (window, reached_start) = hub
                .log_window(&id, query.after, query.before, EVENT_WINDOW, |meta| {
                    visible(meta, owner)
                })
                .ok_or("not_found")?;
            Ok(query.page(&window, reached_start))
        }
        _ => Err("unknown_operation".into()),
    }
}

#[cfg(test)]
mod view_cases;

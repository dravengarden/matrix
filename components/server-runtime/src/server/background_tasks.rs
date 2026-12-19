//! Background-task reconciliation for clients (docs/background-tasks.md §4).
//!
//! A device that missed a subagent's terminal snapshot (offline, a hidden tab,
//! a reconnect gap) holds a cached `running` row the bounded snapshot tail
//! never repairs: the Controller replaces that row in place at its old anchor.
//! The focused bootstrap therefore carries `subagent_state` — every child the
//! Controller knows as non-terminal plus every child observed after the
//! client's `since_seq` — and `POST …/subagents/lookup` resolves any other id
//! the client still renders as working. Call rows stay ledger-authoritative
//! (`/calls`, polled); their transcript anchors are written here.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use axum::{
    Extension, Json,
    extract::{Path, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{AppState, AuthenticatedProductRequest, session_is_visible};
use crate::core::{Event, Hub};
use crate::store::Store;
use crate::transcript_anchors::{
    CALL_ANCHOR_UPDATE, LOOKUP_MAX_IDS, METRICS, SUBAGENT_PREFIX, snapshot_order,
    subagent_terminal, valid_id,
};

pub mod wait_observation;

/// Calls repaired per Controller start; the rest wait for the next start.
const CALL_ANCHOR_REPAIR_LIMIT: usize = 2_000;

/// How a Call reached admission, for linking its anchor to the tool card that
/// asked for it. Only structured MCP identity links; shell output never does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallOrigin {
    /// `cowboy_execute` `calls.start` / `review.start` with this operation.
    Mcp { action: String, operation: String },
    /// The private gateway (`cowboy call`, `cowboy review` through a shell).
    Gateway,
    /// Recreated at Controller start for a call admitted before its anchor.
    Repaired,
}

impl CallOrigin {
    fn to_json(&self) -> Value {
        match self {
            Self::Mcp { action, operation } => {
                json!({"kind": "mcp", "action": action, "operation": operation})
            }
            Self::Gateway => json!({"kind": "gateway"}),
            Self::Repaired => json!({"kind": "repaired"}),
        }
    }
}

/// Append the one transcript anchor of an accepted Call to its parent. The
/// reducers key it by `call:<id>`, so a repeat replaces the same row.
pub fn push_call_anchor(
    hub: &Hub,
    parent: &str,
    call_id: &str,
    request_id: &str,
    origin: &CallOrigin,
    approval_request_id: Option<&str>,
) -> bool {
    if !valid_id(call_id) {
        return false;
    }
    let mut update = json!({
        "sessionUpdate": CALL_ANCHOR_UPDATE,
        "callId": call_id,
        "requestId": request_id,
        "origin": origin.to_json(),
    });
    if let Some(id) = approval_request_id {
        update["approvalRequestId"] = json!(id);
    }
    hub.push_sequenced(parent, Event::Update { update })
        .is_some()
}

/// The newest admission when this database first ran a Controller that writes
/// Call anchors. Calls admitted earlier never had one; repairing them would
/// append old history at the end of their transcripts, so only active ones are
/// anchored.
const ANCHORS_SINCE_SETTING: &str = crate::core::settings_keys::TRANSCRIPT_ANCHORS_CALLS_SINCE;

async fn anchors_since_admission(store: &Store) -> Option<i64> {
    let settings = store.load_settings().await.ok()?;
    if let Some(since) = settings
        .iter()
        .find(|(key, _)| key == ANCHORS_SINCE_SETTING)
        .and_then(|(_, value)| value.as_i64())
    {
        return Some(since);
    }
    let boundary = store.managed_call_admission_high_water().await.ok()?;
    store
        .put_setting(ANCHORS_SINCE_SETTING, &json!(boundary))
        .await
        .ok()?;
    Some(boundary)
}

/// I8: a Call admitted before its anchor was written (a crash between the
/// ledger commit and the push) gets its anchor at the next start.
pub async fn repair_call_anchors(hub: &Hub, store: &Store) {
    let Some(since) = anchors_since_admission(store).await else {
        tracing::warn!("reading the Call anchor epoch failed; anchors are not repaired");
        return;
    };
    let missing = match store
        .calls_missing_anchor(since, CALL_ANCHOR_REPAIR_LIMIT)
        .await
    {
        Ok(missing) => missing,
        Err(error) => {
            tracing::warn!(%error, "listing calls without transcript anchors failed");
            return;
        }
    };
    'parents: for (parent, call_id) in missing {
        if hub
            .session_info(&parent)
            .is_none_or(|info| info.meta.closing)
        {
            continue;
        }
        let Some(epoch) = hub.clear_epoch(&parent) else {
            continue;
        };
        let Ok(admission) = store.admit_widget_write(&parent).await else {
            continue;
        };
        loop {
            match hub.ensure_resident(&parent, "call_anchor_repair").await {
                Ok(true) => break,
                Ok(false) => continue 'parents,
                Err(error) => {
                    tracing::warn!(%error, session = %parent, "Call anchor hydration unavailable; retrying");
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                }
            }
        }
        let _order = store.order_widget_write(&admission).await;
        if hub.clear_epoch(&parent) != Some(epoch)
            || !matches!(store.session_widget_generation(&parent).await, Ok(generation) if generation == admission.generation())
            || !matches!(
                store.managed_call_dismissed(&parent, &call_id).await,
                Ok(false)
            )
        {
            continue;
        }
        let request_id = match store.managed_call(&parent, &call_id).await {
            Ok(Some(record)) => record.request_id,
            _ => continue,
        };
        if push_call_anchor(
            hub,
            &parent,
            &call_id,
            &request_id,
            &CallOrigin::Repaired,
            None,
        ) {
            METRICS.call_anchor_repairs.fetch_add(1, Ordering::Relaxed);
        }
    }
}

fn child_of(update: &Value) -> Option<&str> {
    update.get("sessionId").and_then(Value::as_str)
}

/// Merge the store's anchored rows with this process's observations: the
/// higher Controller receipt seq (then revision) wins; the durable anchor seq
/// is preferred because the Hub's may be a process-local position.
fn merge_observations(
    durable: Vec<crate::store::transcript_anchors::AnchoredRow>,
    live: Vec<(u64, Value)>,
) -> HashMap<String, (u64, Value)> {
    let mut merged: HashMap<String, (u64, Value)> = HashMap::new();
    for row in durable {
        let Some(child) = row.key.strip_prefix(SUBAGENT_PREFIX).map(str::to_owned) else {
            continue;
        };
        merged.insert(child, (row.anchor_seq, row.update));
    }
    for (anchor, update) in live {
        let Some(child) = child_of(&update).map(str::to_owned) else {
            continue;
        };
        match merged.get_mut(&child) {
            Some((_, current)) if snapshot_order(current) >= snapshot_order(&update) => {}
            Some((_, current)) => *current = update,
            None => {
                merged.insert(child, (anchor, update));
            }
        }
    }
    merged
}

fn item(anchor_seq: u64, update: Value) -> Value {
    json!({"anchor_seq": anchor_seq, "update": update})
}

/// The bootstrap's authoritative subagent state, or `None` for an unknown
/// session. Store failures yield an incomplete (never an empty-and-complete)
/// state.
pub async fn subagent_state(
    hub: &Hub,
    store: Option<&Store>,
    session_id: &str,
    since_seq: Option<u64>,
) -> Option<Value> {
    subagent_state_with(
        hub,
        store.map(Store::primary_content_reads),
        session_id,
        since_seq,
    )
    .await
}

pub async fn subagent_state_for_bootstrap(
    hub: &Hub,
    store: Option<&Store>,
    session_id: &str,
    since_seq: Option<u64>,
) -> Option<Value> {
    subagent_state_with(hub, store.map(Store::content_reads), session_id, since_seq).await
}

async fn subagent_state_with(
    hub: &Hub,
    reads: Option<crate::store::ContentReads<'_>>,
    session_id: &str,
    since_seq: Option<u64>,
) -> Option<Value> {
    let observations = hub.subagent_observations(session_id)?;
    let observed: HashSet<&str> = observations
        .items
        .iter()
        .filter_map(|(_, update)| child_of(update))
        .collect();
    let wanted = |update: &Value| {
        !subagent_terminal(update)
            || since_seq.is_some_and(|since| snapshot_order(update).0 > since)
    };
    let mut complete = true;
    let durable = match &reads {
        Some(store) => {
            if let Err(error) = store.backfill_subagent_anchors(session_id).await {
                tracing::warn!(%error, session = %session_id, "subagent anchor backfill failed");
                complete = false;
            }
            let keep = |row: &crate::store::transcript_anchors::AnchoredRow| {
                wanted(&row.update)
                    || child_of(&row.update).is_some_and(|child| observed.contains(child))
            };
            match store.subagent_anchor_rows(session_id, keep).await {
                Ok(rows) => rows,
                Err(error) => {
                    tracing::warn!(%error, session = %session_id, "reading anchored subagents failed");
                    complete = false;
                    Vec::new()
                }
            }
        }
        None => Vec::new(),
    };
    if reads.is_none() && !observations.memory_only {
        complete = false;
    }
    let watermark_seq = observations.watermark_seq;
    let incarnation = observations.incarnation.clone();
    let items: Vec<Value> = merge_observations(durable, observations.items.clone())
        .into_values()
        .filter(|(_, update)| wanted(update))
        .map(|(anchor, update)| item(anchor, update))
        .collect();
    Some(json!({
        "session_id": session_id,
        "epoch": hub.boot_epoch(),
        "watermark_seq": watermark_seq,
        "complete": complete,
        "incarnation": incarnation,
        "items": items,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lookup {
    ids: Vec<String>,
}

/// I6: resolve every id a client still renders as non-terminal. `not_found`
/// means the row no longer exists (cleared or retired) — never finished.
pub async fn lookup(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
    Path(session_id): Path<String>,
    Json(body): Json<Lookup>,
) -> Response {
    if !session_is_visible(&state.hub, &authenticated.principal, &session_id) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if body.ids.is_empty()
        || body.ids.len() > LOOKUP_MAX_IDS
        || body.ids.iter().any(|id| !valid_id(id))
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    match lookup_items(&state.hub, state.store.as_ref(), &session_id, &body.ids).await {
        Ok(Some(value)) => ([(header::CACHE_CONTROL, "no-store")], Json(value)).into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(()) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

/// The lookup answer for already validated ids; `Ok(None)` for an unknown
/// session, `Err` when the store cannot answer (never a false `not_found`).
#[allow(clippy::result_unit_err)]
pub async fn lookup_items(
    hub: &Hub,
    store: Option<&Store>,
    session_id: &str,
    ids: &[String],
) -> Result<Option<Value>, ()> {
    METRICS.lookup_requests.fetch_add(1, Ordering::Relaxed);
    METRICS
        .lookup_ids
        .fetch_add(u64::try_from(ids.len()).unwrap_or(0), Ordering::Relaxed);
    let Some(observations) = hub.subagent_observations(session_id) else {
        return Ok(None);
    };
    let durable = match store.map(Store::content_reads) {
        Some(store) => {
            if let Err(error) = store.backfill_subagent_anchors(session_id).await {
                tracing::warn!(%error, session = %session_id, "subagent anchor backfill failed");
                return Err(());
            }
            store
                .subagent_anchor_rows_for(session_id, ids)
                .await
                .map_err(|_| ())?
        }
        None => Vec::new(),
    };
    let merged = merge_observations(durable, observations.items);
    let items: Vec<Value> = ids
        .iter()
        .map(|id| match merged.get(id) {
            Some((anchor, update)) => {
                json!({"id": id, "status": "found", "anchor_seq": anchor, "update": update})
            }
            None => json!({"id": id, "status": "not_found"}),
        })
        .collect();
    Ok(Some(json!({
        "schema": 1,
        "epoch": hub.boot_epoch(),
        "incarnation": observations.incarnation,
        "items": items,
    })))
}

/// Rows one observed-transcript page holds at most.
const TRANSCRIPT_PAGE_ROWS: usize = 200;
/// Serialized bytes one observed-transcript page holds at most.
const TRANSCRIPT_PAGE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscriptQuery {
    after_seq: Option<i64>,
    before_seq: Option<i64>,
    limit: Option<usize>,
}

/// One subagent's observed transcript (docs/subagents.md#observed-transcripts):
/// the newest page, an older page (`before_seq`) or the rows after a cursor
/// (`after_seq`, while it still works). Empty means nothing was observed:
/// the client keeps the bounded snapshot.
pub async fn transcript(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
    Path((session_id, child_id)): Path<(String, String)>,
    axum::extract::Query(query): axum::extract::Query<TranscriptQuery>,
) -> Response {
    if !session_is_visible(&state.hub, &authenticated.principal, &session_id) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !valid_id(&child_id) || (query.after_seq.is_some() && query.before_seq.is_some()) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let limit = query
        .limit
        .unwrap_or(TRANSCRIPT_PAGE_ROWS)
        .clamp(1, TRANSCRIPT_PAGE_ROWS);
    let page = match state.store.as_ref() {
        Some(store) => {
            store
                .subagent_events_page(
                    &session_id,
                    &child_id,
                    query.after_seq,
                    query.before_seq,
                    limit,
                )
                .await
        }
        None => Ok(crate::store::subagent_events::ObservedPage::default()),
    };
    let Ok(page) = page else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let newest_first = query.after_seq.is_none();
    let (events, trimmed) = transcript_page(page.rows, newest_first);
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "schema": 1,
            "events": events,
            "more_before": page.more_before || (trimmed && newest_first),
            "more_after": page.more_after || (trimmed && !newest_first),
        })),
    )
        .into_response()
}

/// Rows within the page byte budget, ascending. A backward page keeps its
/// newest rows; a forward page keeps its oldest. Always keeps one row.
fn transcript_page(rows: Vec<(i64, i64, Value)>, newest_first: bool) -> (Vec<Value>, bool) {
    let mut events: Vec<Value> = Vec::with_capacity(rows.len());
    let mut bytes = 0usize;
    let total = rows.len();
    let ordered: Box<dyn Iterator<Item = (i64, i64, Value)>> = if newest_first {
        Box::new(rows.into_iter().rev())
    } else {
        Box::new(rows.into_iter())
    };
    for (seq, ts_ms, update) in ordered {
        let event = json!({"seq": seq, "ts_ms": ts_ms, "update": update});
        bytes = bytes.saturating_add(serde_json::to_vec(&event).map_or(0, |raw| raw.len()));
        if !events.is_empty() && bytes > TRANSCRIPT_PAGE_BYTES {
            break;
        }
        events.push(event);
    }
    let trimmed = events.len() < total;
    if newest_first {
        events.reverse();
    }
    (events, trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newer_observation_wins_and_keeps_the_durable_anchor() {
        let durable = vec![crate::store::transcript_anchors::AnchoredRow {
            key: "subagent:a".into(),
            anchor_seq: 5,
            update: json!({"sessionId":"a","state":"running","observedSeq":5,"revision":1}),
        }];
        let live = vec![(
            900,
            json!({"sessionId":"a","state":"idle","observedSeq":400,"revision":2}),
        )];
        let merged = merge_observations(durable, live);
        assert_eq!(merged["a"].0, 5);
        assert_eq!(merged["a"].1["state"], "idle");
        let older_live = vec![(
            900,
            json!({"sessionId":"a","state":"running","observedSeq":3,"revision":0}),
        )];
        let durable = vec![crate::store::transcript_anchors::AnchoredRow {
            key: "subagent:a".into(),
            anchor_seq: 5,
            update: json!({"sessionId":"a","state":"idle","observedSeq":400,"revision":2}),
        }];
        assert_eq!(
            merge_observations(durable, older_live)["a"].1["state"],
            "idle"
        );
    }
}

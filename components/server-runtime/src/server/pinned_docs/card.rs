//! An agent presentation is one admitted operation. Its durable pin commits
//! independently of the optional Controller-owned transcript card. No widget
//! document, widget ID or provider-supplied event can confer this authority.

use super::source::{SourceInput, check_label};
use super::*;
use crate::core::{ClearEpoch, Event};
use crate::store::{NullableFieldUpdate, agent_api_operations::Admission};
use std::time::Duration;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Present {
    source: SourceInput,
    title: Option<String>,
    summary: Option<String>,
    #[serde(default)]
    request_feedback: bool,
    update_doc_id: Option<String>,
}

impl Present {
    fn validate(&self) -> Result<()> {
        self.source.validate_shape(true)?;
        check_label(
            self.title.as_deref(),
            256,
            "title must be short single-line text",
        )?;
        if self
            .summary
            .as_ref()
            .is_some_and(|summary| summary.len() > 2048 || summary.contains('\0'))
        {
            return Err(Failure::invalid("summary must be at most 2048 UTF-8 bytes"));
        }
        if self
            .update_doc_id
            .as_deref()
            .is_some_and(|id| !valid_doc_id(id))
        {
            return Err(Failure::invalid("Invalid pinned doc ID"));
        }
        Ok(())
    }
}

fn operation_key(operation: &str) -> String {
    format!("docs:{operation}")
}

fn success(value: Value) -> Value {
    json!({"schema":1,"state":"ok","value":value})
}

fn refusal(error: Failure) -> Value {
    json!({"schema":1,"state":"error","error":{"code":error.code,"message":error.message}})
}

/// Gateway authorization and scope policy precede this call. Use the same
/// owner/session/operation for admission and receipt, with a domain prefix
/// as widgets use. A pending operation never authorizes a second effect.
pub async fn present(
    state: &AppState,
    meta: &SessionMeta,
    arguments: Value,
    operation: &str,
    clear_epoch: Option<ClearEpoch>,
) -> Result<Value> {
    let owner = agent_owner(state, meta, true).await?;
    let store = store(state)?;
    let hash = crate::managed_calls::canonical_digest(
        &json!({"action":"docs.present","arguments":arguments}),
    );
    let key = operation_key(operation);
    let request: Present = serde_json::from_value(arguments).map_err(|_| {
        Failure::invalid("Use the docs.present source and presentation fields from help:docs")
    })?;
    request.validate()?;
    match store
        .admit_agent_operation(&owner, &meta.id, &key, &hash)
        .await?
    {
        Admission::Existing(Some(result)) => return Ok(result),
        Admission::Existing(None) => return Ok(unknown()),
        Admission::Conflict => {
            return Ok(refusal(Failure::new(
                StatusCode::CONFLICT,
                "operation_conflict",
                "Use the original operation with identical input",
            )));
        }
        Admission::New => {}
    }
    let result = match perform(state, meta, &owner, request, clear_epoch).await {
        Ok(value) => success(value),
        Err(error) if error.code == "outcome_unknown" => return Ok(unknown()),
        Err(error) => refusal(error),
    };
    if let Err(error) = store
        .finish_agent_operation(&owner, &meta.id, &key, &result)
        .await
    {
        tracing::warn!(%error, session = %meta.id, "docs.present receipt commit not confirmed");
        return Ok(unknown());
    }
    Ok(result)
}

fn unknown() -> Value {
    json!({"schema":1,"state":"error","error":{"code":"outcome_unknown","message":"Query docs receipt with the original operation; do not repeat under a new ID"}})
}

pub async fn receipt(state: &AppState, meta: &SessionMeta, operation: &str) -> Result<Value> {
    let owner = agent_owner(state, meta, false).await?;
    let receipt = store(state)?
        .agent_operation_receipt(&owner, &meta.id, &operation_key(operation))
        .await?;
    Ok(success(match receipt {
        Some(Some(result)) => {
            // Keep the common finished/result receipt shape, and expose the
            // independent card status directly alongside it.
            json!({"status":"finished","card":result.pointer("/value/card"),"doc_id":result.pointer("/value/doc_id"),"result":result})
        }
        Some(None) => json!({"status":"pending","outcome":"unknown"}),
        None => json!({"status":"unknown"}),
    }))
}

async fn perform(
    state: &AppState,
    meta: &SessionMeta,
    owner: &str,
    request: Present,
    clear_epoch: Option<ClearEpoch>,
) -> Result<Value> {
    let _doc_lock = match &request.update_doc_id {
        Some(id) => Some(lock_doc(id).await),
        None => None,
    };
    let existing = match &request.update_doc_id {
        Some(id) => {
            let doc = find_doc(state, owner, id).await?;
            if doc.session_id.as_deref() != Some(meta.id.as_str()) {
                return Err(Failure::not_found());
            }
            Some(doc)
        }
        None => None,
    };
    let current = session_for_pin(state, owner, &meta.id)?;
    let resolved_source = request.source.resolve(state, &current, true).await?;
    let (source, live) = source::capture(state, &current, resolved_source).await?;
    if existing.as_ref().is_some_and(|doc| {
        doc.closed_commit_sha.is_some()
            && (source.kind != doc.source_kind || source.change_id != doc.change_id)
    }) {
        return Err(Failure::conflict(
            "A closed pin cannot be rebound to a different source",
        ));
    }
    if agent_owner(state, meta, true).await? != owner {
        return Err(Failure::denied());
    }
    let input = source::input(
        source,
        &live,
        PinnedDocPresentedBy::Agent,
        request.title,
        request.summary,
        request.request_feedback,
    );
    let spec_state = live
        .spec
        .as_ref()
        .and_then(|spec| spec.derived_state.as_deref());
    let store = store(state)?;
    let mut doc = store
        .create_or_update_pinned_doc_preview(
            owner,
            &meta.id,
            request.update_doc_id.as_deref(),
            &input,
            &live.text,
            live.truncated,
            now_ms(),
        )
        .await
        .map_err(|error| {
            if error.downcast_ref::<PinnedDocError>().is_some() {
                Failure::from(error)
            } else {
                // Storage error at a transaction boundary is not proof of non-commit.
                tracing::warn!(%error, session = %meta.id, "docs.present pin commit not confirmed");
                Failure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "outcome_unknown",
                    "Pin commit not confirmed",
                )
            }
        })?;
    // Clear and card emission use the same ordering lock, but never hold it
    // during worktree I/O or Vasco evaluation. The pin survives a Clear.
    let _new_doc_lock = if existing.is_none() {
        Some(lock_doc(&doc.id).await)
    } else {
        None
    };
    let _order = crate::store::session_widgets::order::order_session_clear(&meta.id).await;
    let card = publish(
        state,
        store,
        meta,
        &mut doc,
        clear_epoch,
        spec_state,
        request.request_feedback,
    )
    .await;
    Ok(json!({"status":"committed","doc_id":doc.id,"doc":doc,"card":card}))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Card {
    Committed,
    Refused,
    Cleared,
}

async fn publish(
    state: &AppState,
    store: &Store,
    meta: &SessionMeta,
    doc: &mut SessionPinnedDoc,
    epoch: Option<ClearEpoch>,
    spec_state: Option<&str>,
    request_feedback: bool,
) -> Card {
    let Ok(current) = find_doc(state, &doc.owner_user_id, &doc.id).await else {
        return Card::Refused;
    };
    // A new row is visible before we acquire its doc lock. If an explicit
    // update won the lock first, never emit the obsolete presentation.
    if current != *doc || current.session_id.as_deref() != Some(meta.id.as_str()) {
        return Card::Refused;
    }
    if epoch.is_none() || state.hub.clear_epoch(&meta.id) != epoch {
        forget_link(store, doc).await;
        return Card::Cleared;
    }
    // Refuse before fanout if the ordered persistence lane is already
    // unavailable. The second barrier below proves this particular notice.
    if !barrier(state, &meta.id).await || agent_owner(state, meta, true).await.is_err() {
        return Card::Refused;
    }
    let card_id = cowboy::model::short_id::mint_m("card");
    let update = notice(doc, &card_id, spec_state, request_feedback);
    let Some(seq) = state
        .hub
        .push_sequenced(&meta.id, Event::Update { update })
        .and_then(|seq| i64::try_from(seq).ok())
    else {
        return Card::Refused;
    };
    // A hot fanout alone is not proof that a card was committed. Wait for
    // the normal event writer while holding Clear order, then verify the
    // exact event before recording linkage.
    let durable = async {
        if !barrier(state, &meta.id).await { return None; }
        let (events, _, _) = store.history_page(&meta.id, seq as u64 + 1, 1).await.ok()?;
        events.first().filter(|event| event.seq == seq as u64 && matches!(
            &event.event, Event::Update { update } if update.pointer("/_cowboy/doc_card/card_id") == Some(&json!(card_id))
        ))?;
        Some(())
    }.await;
    if durable.is_none() {
        return Card::Refused;
    }
    let update = PinnedDocPlacementUpdate {
        card_id: NullableFieldUpdate::Set(Some(card_id)),
        card_event_seq: NullableFieldUpdate::Set(Some(seq)),
        ..Default::default()
    };
    match store
        .update_pinned_doc_placement(&doc.owner_user_id, &doc.id, &update, now_ms())
        .await
    {
        Ok(updated) => {
            *doc = updated;
            Card::Committed
        }
        Err(error) => {
            tracing::warn!(%error, doc = %doc.id, "pinned doc card linkage not confirmed");
            Card::Refused
        }
    }
}

async fn barrier(state: &AppState, session: &str) -> bool {
    let Some(barrier) = state.hub.store_barrier_for(&[session]) else {
        return false;
    };
    matches!(
        tokio::time::timeout(Duration::from_secs(5), barrier).await,
        Ok(Ok(Ok(true)))
    )
}

async fn forget_link(store: &Store, doc: &mut SessionPinnedDoc) {
    let update = PinnedDocPlacementUpdate {
        card_id: NullableFieldUpdate::Set(None),
        card_event_seq: NullableFieldUpdate::Set(None),
        ..Default::default()
    };
    if let Ok(updated) = store
        .update_pinned_doc_placement(&doc.owner_user_id, &doc.id, &update, now_ms())
        .await
    {
        *doc = updated;
    }
}

fn notice(
    doc: &SessionPinnedDoc,
    card_id: &str,
    spec_state: Option<&str>,
    feedback: bool,
) -> Value {
    json!({
        "sessionUpdate":"notice","severity":"info","title":doc.title,
        "description":doc.summary,
        "_cowboy":{"doc_card":{
            "kind":"_cowboy.doc_card","card_id":card_id,"doc_id":doc.id,"session_id":doc.session_id,
            "source_kind":doc.source_kind,"title":doc.title,"title_source":doc.title_source,
            "summary":doc.summary,"revision_label":doc.revision_label,"spec_digest":doc.spec_digest,
            "spec_state":spec_state,"workspace_path":doc.workspace_path,"change_id":doc.change_id,
            "message_id":doc.message_id,"resource_uri":doc.resource_uri,"resource_plugin_id":doc.resource_plugin_id,
            "resource_kind":doc.resource_kind,"resource_key":doc.resource_key,"request_feedback":feedback,"presented_by":doc.presented_by
        }}
    })
}

//! Widget decisions from the product UI (docs/widgets.md §8, revised): a tap
//! becomes an ordinary user prompt in the session's queue. The page first
//! previews the exact message the Controller composed; the confirmed send
//! carries that message's digest and is refused when the widget changed in
//! between. The prompt's client message id is derived from the decision, so
//! a retried tap is the same prompt and the queue drops the duplicate.
use super::*;
use crate::store::session_widgets::StoredWidget;
use crate::store::session_widgets::interactions::StoredInteraction;
use crate::store::session_widgets::order::OrderedWidgetWrite;
use crate::widgets::interactions::{self, Decided};
use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse as _, Response};
use sha2::{Digest as _, Sha256};

/// Interaction records `widgets.read` returns, newest first.
const READ_INTERACTIONS: i64 = 20;
/// How long a recorded decision may wait for its prompt to be re-queued
/// after a Controller restart.
const RECOVERY_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::server) struct InteractionRequest {
    revision: i64,
    node_id: String,
    #[serde(default)]
    values: Vec<String>,
    /// Present on the confirmed send: the digest of the previewed message.
    #[serde(default)]
    message_sha256: Option<String>,
}

pub(super) fn refusal(status: StatusCode, code: &str, extra: Value) -> Response {
    let mut body = json!({"code": code});
    if let (Some(map), Value::Object(extra)) = (body.as_object_mut(), extra) {
        map.extend(extra);
    }
    (status, Json(body)).into_response()
}

pub(super) fn unavailable() -> Response {
    refusal(StatusCode::SERVICE_UNAVAILABLE, "unavailable", json!({}))
}

pub(super) fn digest(message: &str) -> String {
    format!("{:x}", Sha256::digest(message.as_bytes()))
}

fn decided_ref(record: &StoredInteraction) -> Decided<'_> {
    Decided {
        node_id: &record.node_id,
        group_key: &record.group_key,
        signature: &record.signature,
        labels: &record.labels,
        created_at_ms: record.created_at_ms,
    }
}

fn decided_from(widget: &StoredWidget, records: &[StoredInteraction]) -> Map<String, Value> {
    let decided: Vec<Decided<'_>> = records.iter().map(decided_ref).collect();
    interactions::decided_inputs(&widget.document, &decided)
}

/// The widget's active decisions: never truncated, because they are the
/// authoritative decided state (at most one per input group stays active).
async fn active(
    store: &crate::store::Store,
    session_id: &str,
    widget_id: &str,
) -> anyhow::Result<Vec<StoredInteraction>> {
    store
        .widget_interactions(session_id, widget_id, true, i64::MAX)
        .await
}

/// The inputs of the widget's current document that a decision settled.
pub(super) async fn decided(
    store: &crate::store::Store,
    session_id: &str,
    widget: &StoredWidget,
) -> Map<String, Value> {
    match active(store, session_id, &widget.widget_id).await {
        Ok(records) => decided_from(widget, &records),
        Err(error) => {
            tracing::warn!(session = %session_id, %error, "widget interactions unavailable");
            Map::new()
        }
    }
}

/// After a widget update: retire the decisions whose input changed (so a
/// later revision restoring it asks again), then the inputs still decided.
pub(super) async fn refresh(
    store: &crate::store::Store,
    write: &OrderedWidgetWrite,
    widget: &StoredWidget,
) -> Map<String, Value> {
    let session_id = write.session_id();
    let Ok(records) = active(store, session_id, &widget.widget_id).await else {
        return Map::new();
    };
    // App messages are delivery records, not decisions: an update never
    // retires them, so restart recovery keeps them until their echo lands.
    let obsolete: Vec<String> = records
        .iter()
        .filter(|record| !record.group_key.starts_with("app:"))
        .filter(|record| !interactions::still_live(&widget.document, &decided_ref(record)))
        .map(|record| record.cmid.clone())
        .collect();
    if !obsolete.is_empty()
        && let Err(error) = store
            .retire_widget_interactions(write, &widget.widget_id, &obsolete)
            .await
    {
        tracing::warn!(session = %session_id, %error, "widget decisions not retired");
    }
    decided_from(widget, &records)
}

/// The newest decisions, for `widgets.read`.
pub(super) async fn recent(
    store: &crate::store::Store,
    session_id: &str,
    widget: &StoredWidget,
) -> Result<Value, String> {
    let records = store
        .widget_interactions(session_id, &widget.widget_id, false, READ_INTERACTIONS)
        .await
        .map_err(|_| "unavailable")?;
    Ok(Value::Array(
        records
            .iter()
            .map(|record| {
                json!({"revision":record.revision,"node_id":record.node_id,
                    "labels":record.labels,"message":record.message,"at_ms":record.created_at_ms})
            })
            .collect(),
    ))
}

/// Decisions recorded before a Controller restart whose prompt never
/// reached the transcript are queued again under their own `cmid`, the
/// guarantee the browser outbox gives a typed message. Each is admitted
/// under the transcript generation it was recorded in and queued only under
/// its session's widget write order once the store confirms, against that
/// generation, that it is still deliverable: a Clear since it was recorded
/// (or one racing this recovery) keeps it out of the new transcript.
pub(in crate::server) async fn recover_decisions(state: &Arc<AppState>) -> bool {
    let Some(store) = state.store.as_ref() else {
        return true;
    };
    let since = chrono::Utc::now().timestamp_millis() - RECOVERY_WINDOW_MS;
    recover_pending_decisions(&state.hub, store, since, Some(state)).await
}

/// Give the prompt of a decision to the actor of its session, under the message ID
/// of the decision. The actor knows every ID that it ever took, also of a prompt
/// that was removed since, became a draft, or may have reached the agent, and does
/// nothing for those.
pub(super) async fn give_to_actor(
    state: &Arc<AppState>,
    session_id: &str,
    message: String,
    cmid: String,
) -> bool {
    use crate::server::client_commands::actor::{Admission, Place, submit};
    let person = crate::prompt_origin::RequestCaller::Person;
    let prompt = (message, Vec::new());
    let admission = submit(state, &person, session_id, prompt, Some(cmid), Place::Back).await;
    matches!(admission, Admission::Accepted | Admission::Repeated)
}

async fn recover_pending_decisions(
    hub: &crate::core::Hub,
    store: &crate::store::Store,
    since: i64,
    actors: Option<&Arc<AppState>>,
) -> bool {
    let mut settled = true;
    let pending = match store.undelivered_widget_decisions(since).await {
        Ok(pending) => pending,
        Err(error) => {
            tracing::warn!(%error, "widget decision recovery unavailable");
            return false;
        }
    };
    for (admission, cmid, message) in pending {
        let session_id = admission.session_id().to_owned();
        if admissible_hub(hub, &session_id).is_err() {
            // A temporarily unavailable session (Trash/Context) can become
            // eligible again. The durable decision is not settled.
            settled = false;
            continue;
        }
        if let Err(error) = hub.ensure_resident(&session_id, "widget_recovery").await {
            tracing::warn!(%error, "widget decision recovery hydration failed");
            settled = false;
            continue;
        }
        let write = store.order_widget_write(&admission).await;
        let _pending = hub.pending_commit_lock(&session_id).await;
        if admissible_hub(hub, &session_id).is_err() {
            settled = false;
            continue;
        }
        match store.widget_prompt_deliverable(&write, &cmid).await {
            Ok(true) => {
                tracing::info!(session = %session_id, %cmid, "re-queued an undelivered widget decision");
                if admission.movement().is_some() {
                    settled &= match actors {
                        Some(state) => {
                            crate::server::client_commands::actor::recover_widget(
                                state, &admission, message, cmid,
                            )
                            .await
                        }
                        None => false,
                    };
                } else if hub.is_actor_session(&session_id) {
                    let given = match actors {
                        Some(state) => give_to_actor(state, &session_id, message, cmid).await,
                        None => false,
                    };
                    settled &= given;
                } else if !hub
                    .submit(
                        &session_id,
                        message,
                        Vec::new(),
                        Some(cmid),
                        &crate::prompt_origin::RequestCaller::Person,
                    )
                    .admitted()
                {
                    settled = false;
                }
            }
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(session = %session_id, %error, "widget decision recovery unavailable");
                settled = false;
            }
        }
    }
    settled
}

/// The session may take a person's prompt right now.
/// Widget decisions and confirmed app messages speak for a person; reject
/// automation, agent, and internal callers before touching widget state.
#[expect(
    clippy::result_large_err,
    reason = "HTTP rejection is an owned Axum response returned directly by its handler"
)]
pub(super) fn require_person_caller(
    caller: &crate::prompt_origin::RequestCaller,
) -> Result<(), Response> {
    if caller.is_person() {
        Ok(())
    } else {
        Err(refusal(StatusCode::FORBIDDEN, "owner_required", json!({})))
    }
}

pub(super) fn admissible(
    state: &AppState,
    session_id: &str,
) -> Result<(), (StatusCode, &'static str)> {
    admissible_hub(&state.hub, session_id)
}

fn admissible_hub(
    hub: &crate::core::Hub,
    session_id: &str,
) -> Result<(), (StatusCode, &'static str)> {
    let Some(info) = hub.session_info(session_id) else {
        return Err((StatusCode::NOT_FOUND, "unknown_session"));
    };
    if info.meta.system
        || info.meta.trashed_at_ms.is_some()
        || info
            .meta
            .execution_binding
            .as_ref()
            .is_some_and(|binding| binding.managed().is_some())
    {
        return Err((StatusCode::CONFLICT, "session_unavailable"));
    }
    if crate::session_context::pending(hub, session_id) {
        return Err((StatusCode::CONFLICT, "context_pending"));
    }
    Ok(())
}

/// `POST /api/sessions/{id}/widgets/{widget_id}/interactions`.
pub(in crate::server) async fn api_widget_interaction(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<super::super::AuthenticatedProductRequest>,
    Path((session_id, widget_id)): Path<(String, String)>,
    Json(request): Json<InteractionRequest>,
) -> Response {
    if let Err(response) = require_person_caller(&authenticated.caller) {
        return response;
    }
    if let Err((status, code)) = admissible(&state, &session_id) {
        return refusal(status, code, json!({}));
    }
    let Some(store) = state.store.as_ref() else {
        return unavailable();
    };
    // Admitted now: a Clear after this point refuses the record and the
    // queueing below.
    let Ok(admission) = store.admit_widget_write(&session_id).await else {
        return unavailable();
    };
    let write = store.order_widget_write(&admission).await;
    let widget = match store.session_widget(&session_id, &widget_id).await {
        Ok(Some(widget)) => widget,
        Ok(None) => return refusal(StatusCode::NOT_FOUND, "unknown_widget", json!({})),
        Err(_) => return unavailable(),
    };
    if widget.closed {
        return refusal(StatusCode::CONFLICT, "closed", json!({}));
    }
    if widget.revision != request.revision {
        return refusal(
            StatusCode::CONFLICT,
            "stale",
            json!({"current": widget.revision}),
        );
    }
    let decision = match interactions::decide(
        &widget.document,
        &widget.handle,
        widget.revision,
        &request.node_id,
        &request.values,
    ) {
        Ok(decision) => decision,
        Err(refused) => {
            return refusal(
                StatusCode::UNPROCESSABLE_ENTITY,
                refused.code,
                json!({"message": refused.message}),
            );
        }
    };
    let message_sha256 = digest(&decision.message);
    let preview = json!({"message": decision.message, "message_sha256": message_sha256,
        "labels": decision.labels});
    let Some(confirmed) = request.message_sha256 else {
        return (StatusCode::OK, Json(preview)).into_response();
    };
    if confirmed != message_sha256 {
        return refusal(StatusCode::CONFLICT, "changed", preview);
    }
    send(&state, store, &write, &widget, &decision).await
}

/// Record, queue and republish one confirmed decision, under `write`.
async fn send(
    state: &Arc<AppState>,
    store: &crate::store::Store,
    write: &OrderedWidgetWrite,
    widget: &StoredWidget,
    decision: &interactions::Decision,
) -> Response {
    let session_id = write.session_id();
    let _pending = state.hub.pending_commit_lock(session_id).await;
    if !matches!(
        state.hub.ensure_resident(session_id, "widget_submit").await,
        Ok(true)
    ) {
        return unavailable();
    }
    if let Err((status, code)) = admissible(state, session_id) {
        return refusal(status, code, json!({}));
    }

    let cmid =
        interactions::decision_cmid(session_id, &widget.widget_id, widget.revision, decision);
    let sent = || {
        (
            StatusCode::OK,
            Json(
                json!({"status":"sent","cmid":cmid,"message":decision.message,
                "labels":decision.labels}),
            ),
        )
            .into_response()
    };
    let queue = || async {
        if state.hub.is_actor_session(session_id) {
            let message = decision.message.clone();
            return give_to_actor(state, session_id, message, cmid.clone()).await;
        }
        state
            .hub
            .submit(
                session_id,
                decision.message.clone(),
                Vec::new(),
                Some(cmid.clone()),
                &crate::prompt_origin::RequestCaller::Person,
            )
            .admitted()
    };
    match store.widget_interaction(session_id, &cmid).await {
        Ok(Some(_)) => {
            // The same decision again: answer from its record. Queue it again
            // only while no stored echo proves delivery and the store
            // confirms, under this order, that it was recorded in the current
            // transcript; the queue drops a duplicate it still holds.
            match store.prompt_echoed(session_id, &cmid).await {
                Ok(true) => {}
                Ok(false) => match store.widget_prompt_deliverable(write, &cmid).await {
                    Ok(true) if queue().await => {}
                    Ok(true) => return unavailable(),
                    Ok(false) => {}
                    Err(_) => return unavailable(),
                },
                Err(_) => return unavailable(),
            }
            return sent();
        }
        Ok(None) => {}
        Err(_) => return unavailable(),
    }
    let Ok(records) = active(store, session_id, &widget.widget_id).await else {
        return unavailable();
    };
    if let Some(settled) = decided_from(widget, &records).get(&decision.node_id) {
        return refusal(StatusCode::CONFLICT, "decided", json!({"decided": settled}));
    }
    // Record first: the durable intent survives a crash before the queue or
    // the transcript holds the prompt, and recovery or a retried tap queues
    // it again under the same `cmid`. A widget cleared meanwhile records
    // nothing and sends nothing.
    let record = StoredInteraction {
        cmid: cmid.clone(),
        revision: widget.revision,
        node_id: decision.node_id.clone(),
        group_key: decision.group_key.clone(),
        signature: decision.signature.clone(),
        labels: decision.labels.clone(),
        message: decision.message.clone(),
        created_at_ms: chrono::Utc::now().timestamp_millis(),
    };
    let updated = match store
        .record_widget_interaction(write, &widget.widget_id, &record)
        .await
    {
        Ok(Some(updated)) => updated,
        Ok(None) => return refusal(StatusCode::CONFLICT, "cleared", json!({})),
        Err(error) => {
            tracing::warn!(session = %session_id, %error, "widget interaction record failed");
            return unavailable();
        }
    };
    if !queue().await {
        return unavailable();
    }
    let decided = decided(store, session_id, &updated).await;
    super::widgets::push(state, write, &updated, "interaction", decided);
    sent()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prompt_origin::RequestCaller;
    use crate::server::actor_commands;

    fn document() -> Value {
        json!({"schema":"cowboy.widget/1","title":"T","root":{"type":"divider"}})
    }

    struct RecoveryTickBridge(tokio::sync::mpsc::UnboundedSender<()>);
    impl crate::server::agent_api_bridge::AgentApiBridge for RecoveryTickBridge {
        fn status(
            &self,
            _: &Arc<AppState>,
            _: &crate::core::SessionMeta,
            _: &crate::managed_calls::protocol::Grant,
        ) -> Value {
            unreachable!()
        }
        fn invoke<'a>(
            &'a self,
            _: &'a Arc<AppState>,
            _: &'a crate::core::SessionMeta,
            _: &'a crate::managed_calls::service::Ledger,
            _: &'a str,
            _: Value,
            _: Option<&'a str>,
            _: crate::server::agent_api_bridge::Invocation,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Value> + Send + 'a>> {
            unreachable!()
        }
        fn read<'a>(
            &'a self,
            _: &'a Arc<AppState>,
            _: &'a crate::machine_control::ConnectionToken,
            _: &'a crate::managed_calls::protocol::Grant,
            _: &'a crate::core::SessionMeta,
            _: &'a crate::managed_calls::service::Ledger,
            _: crate::server::agent_api_bridge::AgentApiProgram,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Value> + Send + 'a>> {
            unreachable!()
        }
        fn recover_decisions<'a>(
            &'a self,
            state: &'a Arc<AppState>,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
            Box::pin(async move {
                let result = super::recover_decisions(state).await;
                let _ = self.0.send(());
                result
            })
        }
    }

    #[tokio::test]
    async fn confirmed_paused_widget_prompt_withdrawal_survives_reconciler_ticks() {
        use crate::core::{Hub, PersistenceHealth, StoreSink};
        let (tick_tx, mut ticks) = tokio::sync::mpsc::unbounded_channel();
        let (shutdown_tx, shutdown) = tokio::sync::watch::channel(false);
        let health = Arc::new(PersistenceHealth::default());
        let (sink, rx) = StoreSink::channel(128, health.clone());
        let hub = Hub::with_store(Some(sink));
        let fixture = crate::server::capability_exposure::test_support::Fixture::with_hub_url(
            Arc::new(RecoveryTickBridge(tick_tx)),
            hub.clone(),
            "widget-recovery-ticks",
            None,
            Some(shutdown.clone()),
        )
        .await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        let id = "widget-withdrawn";
        let owner = fixture.add(id, "codex", false).await.owner_user_id.unwrap();
        hub.set_status(id, crate::core::Status::Exited, None);
        hub.set_paused(id, true);
        let writer = tokio::spawn(crate::server::background_jobs::run_store_writer_with_acks(
            store.clone(),
            rx,
            health,
            shutdown.clone(),
            Some(hub.store_ack_sink()),
        ));
        let principal = crate::product_auth::ProductPrincipal {
            user_id: owner,
            username: "owner".into(),
            role: crate::admin::AdminRole::Owner,
        };
        let auth = crate::server::AuthenticatedProductRequest {
            principal: principal.clone(),
            caller: RequestCaller::Person,
            cookie_session: None,
            device_identity: None,
            permissions: None,
        };
        let admission = store.admit_widget_write(id).await.unwrap();
        let write = store.order_widget_write(&admission).await;
        let document = json!({"schema":"cowboy.widget/1","title":"T","root":{"type":"button","id":"approve","label":"Approve","action":{"kind":"prompt"}}});
        use crate::store::session_widgets::{PublishOutcome, WriteExtras};
        assert!(matches!(
            store
                .publish_session_widget(&write, "w", &document, 1, WriteExtras::default())
                .await
                .unwrap(),
            PublishOutcome::Committed(_)
        ));
        drop(write);
        let widget = store.session_widget(id, "w").await.unwrap().unwrap();
        let decision = interactions::decide(
            &widget.document,
            &widget.handle,
            widget.revision,
            "approve",
            &[],
        )
        .unwrap();
        let cmid = interactions::decision_cmid(id, "w", widget.revision, &decision);
        let response = api_widget_interaction(
            State(state.clone()),
            Extension(auth),
            Path((id.into(), "w".into())),
            Json(InteractionRequest {
                revision: widget.revision,
                node_id: "approve".into(),
                values: vec![],
                message_sha256: Some(digest(&decision.message)),
            }),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let queued = hub.queue_and_drafts(id, |_| true).unwrap().0;
        assert_eq!(queued.len(), 1);
        let cmd = serde_json::to_string(&crate::core::Inbound::RemoveQueued {
            session_id: id.into(),
            id: queued[0].id.clone(),
            cmid: None,
        })
        .unwrap();
        assert!(
            crate::server::client_ws::handle_command(
                state,
                &principal,
                &RequestCaller::Person,
                &cmd,
                &mut std::collections::HashMap::new(),
                None
            )
            .await
        );
        assert!(hub.queue_and_drafts(id, |_| true).unwrap().0.is_empty());
        assert!(store.widget_interaction(id, &cmid).await.unwrap().is_some());
        assert!(
            store
                .undelivered_widget_decisions(0)
                .await
                .unwrap()
                .is_empty()
        );
        let reconciler = tokio::spawn(crate::server::execution::reconciler::run(state.clone()));
        // Advance the real reconciler interval, and wait for each completed
        // recovery pass rather than relying on scheduling or sleep timing.
        tokio::time::pause();
        for _ in 0..3 {
            tokio::time::advance(std::time::Duration::from_secs(31)).await;
            ticks.recv().await.expect("reconciler tick");
            assert!(hub.queue_and_drafts(id, |_| true).unwrap().0.is_empty());
        }
        tokio::time::resume();
        shutdown_tx.send(true).unwrap();
        reconciler.await.unwrap();
        writer.await.unwrap();
    }

    #[tokio::test]
    async fn idle_cold_index_survives_reconciler_and_provider_passes() {
        use crate::core::{Envelope, Event, Hub, Status};
        let (tick_tx, mut ticks) = tokio::sync::mpsc::unbounded_channel();
        let (shutdown_tx, shutdown) = tokio::sync::watch::channel(false);
        let hub = Hub::new();
        let fixture = crate::server::capability_exposure::test_support::Fixture::with_hub_url(
            Arc::new(RecoveryTickBridge(tick_tx)),
            hub.clone(),
            "cold-recovery-ticks",
            None,
            Some(shutdown),
        )
        .await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        let mut events = Vec::new();
        let mut highwaters = std::collections::HashMap::new();
        for index in 0..64 {
            let id = format!("cold-{index}");
            let mut meta = crate::store::fixtures::session(&id);
            meta.status = if index % 3 == 0 {
                Status::Crashed
            } else {
                Status::Exited
            };
            store.insert_session(&meta).await.unwrap();
            events.push(Envelope {
                session_id: id.clone(), seq: 0, cmid: None,
                event: Event::Update { update: json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"historical"}}) },
            });
            highwaters.insert(id, 1);
        }
        store
            .upsert_event_batch(&events, &highwaters)
            .await
            .unwrap();
        crate::server::restore_hub_from_store(store, &hub)
            .await
            .unwrap();
        assert!(
            hub.residency_prometheus()
                .contains("cowboy_hub_residency{tier=\"cold\"} 64")
        );
        let reconciler = tokio::spawn(crate::server::execution::reconciler::run(state.clone()));
        let updates = tokio::spawn(crate::server::session_provider_updates::run(state.clone()));
        tokio::time::pause();
        for _ in 0..3 {
            tokio::time::advance(std::time::Duration::from_secs(31)).await;
            ticks.recv().await.expect("real recovery tick");
            crate::server::dormant_pins::repin(state).await;
            crate::server::background_jobs::recover_failed_provider_sessions(
                state,
                &[],
                &Default::default(),
            )
            .await;
            assert_eq!(hub.hydration_count(), 0);
            assert!(
                hub.residency_prometheus()
                    .contains("cowboy_hub_residency{tier=\"cold\"} 64")
            );
        }
        tokio::time::resume();
        shutdown_tx.send(true).unwrap();
        reconciler.await.unwrap();
        updates.await.unwrap();
        assert_eq!(hub.hydration_count(), 0);
    }

    #[tokio::test]
    async fn widget_recovery_retries_failed_cold_admission() {
        let root = tempfile::tempdir().unwrap();
        let store = crate::store::Store::connect("sqlite::memory:", root.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let id = "widget-cold";
        let seed = crate::core::Hub::new();
        seed.create_local_session(
            id.into(),
            "codex".into(),
            "/tmp".into(),
            "fixture".into(),
            crate::core::SessionOrigin::Api,
            false,
        );
        let mut meta = seed.session_info(id).unwrap().meta;
        meta.machine_id = "hawk".into();
        meta.status = crate::core::Status::Exited;
        store.insert_session(&meta).await.unwrap();
        let hub = crate::core::Hub::new();
        hub.restore_reconciling_runtime_with_cold_tails(
            vec![crate::core::RestoredSession {
                meta,
                log: vec![],
                event_count: 0,
                reached_start: true,
                next_seq: 0,
                queue: vec![],
                drafts: vec![],
                config_options: None,
                config_preferences: json!({}),
                mobile_review_state: json!({}),
                folder_id: None,
                last_event_at_ms: None,
            }],
            &std::collections::HashMap::from([(
                id.into(),
                crate::core::ColdRestoreProjection::default(),
            )]),
        );
        let admission = store.admit_widget_write(id).await.unwrap();
        let write = store.order_widget_write(&admission).await;
        let document = document();
        use crate::store::session_widgets::{PublishOutcome, WriteExtras};
        assert!(matches!(
            store
                .publish_session_widget(&write, "w", &document, 1, WriteExtras::default())
                .await
                .unwrap(),
            PublishOutcome::Committed(_)
        ));
        let record = StoredInteraction {
            cmid: "widget-decision".into(),
            revision: 1,
            node_id: "app".into(),
            group_key: "app".into(),
            signature: "sig".into(),
            labels: vec![],
            message: "hello".into(),
            created_at_ms: 2,
        };
        assert!(
            store
                .record_widget_interaction(&write, "w", &record)
                .await
                .unwrap()
                .is_some()
        );
        drop(write);
        assert!(!recover_pending_decisions(&hub, &store, 0, None).await);
        assert!(hub.snapshot(id).is_none());
        hub.set_residency_store(store.clone());
        let trash = hub
            .reserve_trash_items(
                &crate::session_folders::FolderActor::local(),
                &[],
                &[id.into()],
                1,
            )
            .unwrap();
        assert!(!recover_pending_decisions(&hub, &store, 0, None).await);
        assert!(hub.queue_and_drafts(id, |_| true).unwrap().0.is_empty());
        drop(trash);

        assert!(recover_pending_decisions(&hub, &store, 0, None).await);
        let (queue, _) = hub.queue_and_drafts(id, |_| true).unwrap();
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].cmid.as_deref(), Some("widget-decision"));
    }

    #[tokio::test]
    async fn live_widget_send_refusal_keeps_durable_decision_retryable() {
        let fixture = crate::server::capability_exposure::test_support::Fixture::new(Arc::new(
            super::super::bridge::Bridge,
        ))
        .await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        let id = "widget-live-trash";
        fixture.add(id, "codex", false).await;
        state.hub.set_status(id, crate::core::Status::Exited, None);
        let admission = store.admit_widget_write(id).await.unwrap();
        let write = store.order_widget_write(&admission).await;
        use crate::store::session_widgets::{PublishOutcome, WriteExtras};
        let document = document();
        assert!(matches!(
            store
                .publish_session_widget(&write, "w", &document, 1, WriteExtras::default())
                .await
                .unwrap(),
            PublishOutcome::Committed(_)
        ));
        let widget = store.session_widget(id, "w").await.unwrap().unwrap();
        let decision = interactions::Decision {
            node_id: "app".into(),
            group_key: "app".into(),
            signature: "sig".into(),
            labels: vec![],
            message: "hello".into(),
        };
        let cmid = interactions::decision_cmid(id, "w", widget.revision, &decision);
        let reservation = state
            .hub
            .reserve_trash_items(
                &crate::session_folders::FolderActor::local(),
                &[],
                &[id.into()],
                1,
            )
            .unwrap();
        let response = send(state, store, &write, &widget, &decision).await;
        assert_ne!(response.status(), StatusCode::OK);
        assert!(store.widget_interaction(id, &cmid).await.unwrap().is_some());
        assert!(
            state
                .hub
                .queue_and_drafts(id, |_| true)
                .unwrap()
                .0
                .is_empty()
        );
        drop(write);
        drop(reservation);
        assert!(recover_pending_decisions(&state.hub, store, 0, Some(state)).await);
        assert_eq!(
            state.hub.queue_and_drafts(id, |_| true).unwrap().0[0]
                .cmid
                .as_deref(),
            Some(cmid.as_str())
        );
    }

    use crate::matrix_session_rules::work;

    /// The way to the actors, with the answers that the test wants.
    #[derive(Default)]
    struct Actor {
        given: std::sync::Mutex<Vec<(String, String)>>,
        answers: std::sync::Mutex<std::collections::VecDeque<actor_commands::Answer>>,
    }

    impl actor_commands::ActorCommands for Actor {
        fn changes(self: Arc<Self>) -> Arc<dyn actor_commands::Changes> {
            unreachable!()
        }

        fn give(
            &self,
            command: actor_commands::ActorCommand,
        ) -> matrix_codeact_runtime::BoxFuture<'_, actor_commands::Answer> {
            assert_eq!(command.session, "widget-of-an-actor");
            assert!(!command.again);
            let text = command.text.unwrap().0;
            self.given.lock().unwrap().push((command.op, text));
            let answer = self.answers.lock().unwrap().pop_front().unwrap();
            Box::pin(async { answer })
        }

        fn transfer(
            &self,
            _: actor_commands::Transfer,
        ) -> matrix_codeact_runtime::BoxFuture<
            '_,
            anyhow::Result<Option<crate::matrix_session_rules::transfer::Record>>,
        > {
            unreachable!()
        }

        fn move_draft(
            self: Arc<Self>,
            _: actor_commands::Moved,
        ) -> matrix_codeact_runtime::BoxFuture<
            'static,
            Result<actor_commands::Answer, crate::matrix_session_rules::transfer::Reason>,
        > {
            unreachable!()
        }

        fn settle_moves(&self) -> matrix_codeact_runtime::BoxFuture<'_, anyhow::Result<()>> {
            unreachable!()
        }

        fn work<'a>(
            &'a self,
            _: &'a str,
            _: work::Command,
        ) -> matrix_codeact_runtime::BoxFuture<'a, anyhow::Result<Option<work::Answer>>> {
            unreachable!()
        }

        fn look<'a>(
            &'a self,
            _: &'a str,
            _: work::Look,
        ) -> matrix_codeact_runtime::BoxFuture<'a, anyhow::Result<work::Seen>> {
            unreachable!()
        }

        fn open_leases(&self, _: work::WorkKind) -> anyhow::Result<Vec<actor_commands::OpenLease>> {
            unreachable!()
        }

        fn open_transfers(&self) -> anyhow::Result<Vec<(String, String)>> {
            unreachable!()
        }

        fn held_prompts<'a>(
            &'a self,
            _: &'a str,
        ) -> matrix_codeact_runtime::BoxFuture<'a, anyhow::Result<Vec<actor_commands::HeldPrompts>>>
        {
            unreachable!()
        }

        fn release_prompts<'a>(
            &'a self,
            _: &'a str,
            _: Vec<i64>,
        ) -> matrix_codeact_runtime::BoxFuture<'a, anyhow::Result<()>> {
            unreachable!()
        }
    }

    /// A click in a session of an actor goes to the actor under its own message ID,
    /// first by the person and then by the recovery, and never to the Hub.
    #[tokio::test]
    async fn a_click_goes_to_the_actor_of_its_session() {
        use crate::store::session_widgets::{PublishOutcome, WriteExtras};
        use actor_commands::Answer;
        let bridge = Arc::new(super::super::bridge::Bridge);
        let fixture = crate::server::capability_exposure::test_support::Fixture::new(bridge).await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        let id = "widget-of-an-actor";
        fixture.add(id, "codex", false).await;
        state.hub.set_status(id, crate::core::Status::Running, None);
        let view = crate::core::ActorView::default();
        state.hub.show_actor(id, Some(view));
        let actor = Arc::new(Actor::default());
        assert!(state.session_maintenance.commands.install(actor.clone()));
        let answer = |answer| actor.answers.lock().unwrap().push_back(answer);
        let given = || std::mem::take(&mut *actor.given.lock().unwrap());

        let admission = store.admit_widget_write(id).await.unwrap();
        let write = store.order_widget_write(&admission).await;
        let document = document();
        let published = store
            .publish_session_widget(&write, "w", &document, 1, WriteExtras::default())
            .await;
        assert!(matches!(published.unwrap(), PublishOutcome::Committed(_)));
        let widget = store.session_widget(id, "w").await.unwrap().unwrap();
        let decision = interactions::Decision {
            node_id: "app".into(),
            group_key: "app".into(),
            signature: "sig".into(),
            labels: vec![],
            message: "hello".into(),
        };
        let cmid = interactions::decision_cmid(id, "w", widget.revision, &decision);
        let expected = [(format!("client/submit/{cmid}"), "hello".to_owned())];

        // The person hears that it is not queued, and clicks again.
        for refused in [Answer::NotStored, Answer::Unknown] {
            answer(refused);
            let response = send(state, store, &write, &widget, &decision).await;
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(given(), expected);
        }
        let done = Answer::Done {
            events: vec![],
            sent: false,
        };
        for done in [done, Answer::Repeated { waiting: None }] {
            answer(done);
            let response = send(state, store, &write, &widget, &decision).await;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(given(), expected);
        }
        drop(write);

        for (reply, settled) in [
            (Answer::Unknown, false),
            (Answer::NotStored, false),
            (Answer::Repeated { waiting: None }, true),
        ] {
            answer(reply);
            assert_eq!(
                recover_pending_decisions(&state.hub, store, 0, Some(state)).await,
                settled
            );
            assert_eq!(given(), expected);
        }
        // Nobody can reach the actor from here.
        assert!(!recover_pending_decisions(&state.hub, store, 0, None).await);
        assert_eq!(given(), []);
        state.hub.show_actor(id, None);
        let rows = state.hub.queue_and_drafts(id, |_| true);
        assert!(rows.is_none_or(|(queue, drafts)| queue.is_empty() && drafts.is_empty()));
    }

    /// The same for a message of an older client that is recorded already.
    #[tokio::test]
    async fn a_recorded_app_message_goes_to_the_actor_of_its_session() {
        use super::super::widget_app_messages::api_widget_app_message;
        use crate::store::session_widgets::{PublishOutcome, WriteExtras};
        use actor_commands::Answer;
        let bridge = Arc::new(super::super::bridge::Bridge);
        let fixture = crate::server::capability_exposure::test_support::Fixture::new(bridge).await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        let id = "widget-of-an-actor";
        let owner = fixture.add(id, "codex", false).await.owner_user_id;
        state.hub.set_status(id, crate::core::Status::Running, None);
        let view = crate::core::ActorView::default();
        state.hub.show_actor(id, Some(view));
        let actor = Arc::new(Actor::default());
        assert!(state.session_maintenance.commands.install(actor.clone()));

        let admission = store.admit_widget_write(id).await.unwrap();
        let write = store.order_widget_write(&admission).await;
        let published = store
            .publish_session_widget(&write, "w", &document(), 1, WriteExtras::default())
            .await;
        assert!(matches!(published.unwrap(), PublishOutcome::Committed(_)));
        let cmid = interactions::app_message_cmid(id, "w", "app", "code", "occurrence");
        let record = StoredInteraction {
            cmid: cmid.clone(),
            revision: 1,
            node_id: "app".into(),
            group_key: "app".into(),
            signature: "sig".into(),
            labels: vec![],
            message: "hello".into(),
            created_at_ms: 2,
        };
        let recorded = store.record_widget_interaction(&write, "w", &record).await;
        assert!(recorded.unwrap().is_some());
        drop(write);

        let auth = crate::server::AuthenticatedProductRequest {
            principal: crate::product_auth::ProductPrincipal {
                user_id: owner.unwrap(),
                username: "owner".into(),
                role: crate::admin::AdminRole::Owner,
            },
            caller: RequestCaller::Person,
            cookie_session: None,
            device_identity: None,
            permissions: None,
        };
        let done = Answer::Done {
            events: vec![],
            sent: false,
        };
        for (answer, status) in [
            (Answer::NotStored, StatusCode::SERVICE_UNAVAILABLE),
            (Answer::Unknown, StatusCode::SERVICE_UNAVAILABLE),
            (done, StatusCode::OK),
            (Answer::Repeated { waiting: None }, StatusCode::OK),
        ] {
            actor.answers.lock().unwrap().push_back(answer);
            let request = json!({
                "code_sha256": "code", "occurrence": "occurrence", "text": "hello",
                "message_sha256": digest("hello"),
            });
            let response = api_widget_app_message(
                State(state.clone()),
                Extension(auth.clone()),
                Path((id.into(), "w".into(), "app".into())),
                Json(serde_json::from_value(request).unwrap()),
            )
            .await;
            assert_eq!(response.status(), status);
            let given = std::mem::take(&mut *actor.given.lock().unwrap());
            assert_eq!(
                given,
                [(format!("client/submit/{cmid}"), "hello".to_owned())]
            );
        }
        state.hub.show_actor(id, None);
        let rows = state.hub.queue_and_drafts(id, |_| true);
        assert!(rows.is_none_or(|(queue, drafts)| queue.is_empty() && drafts.is_empty()));
    }

    #[tokio::test]
    async fn widget_endpoints_require_person_caller() {
        assert!(require_person_caller(&RequestCaller::Person).is_ok());
        for caller in [
            RequestCaller::Automation,
            RequestCaller::agent("parent-1"),
            RequestCaller::cowboy("schedule"),
        ] {
            let response = require_person_caller(&caller).unwrap_err();
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            let body = axum::body::to_bytes(response.into_body(), 1024)
                .await
                .unwrap();
            let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(parsed["code"], "owner_required");
        }
    }
}

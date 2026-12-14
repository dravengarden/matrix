//! Parent-scoped pinned documents use the same Controller source readers and
//! writer as Product REST. No parent/session/owner argument is accepted.

use super::*;
use crate::server::pinned_docs;

fn read_error(error: pinned_docs::Failure) -> String {
    format!("{}: {}", error.code, error.message)
}

fn action_failure(error: pinned_docs::Failure) -> Value {
    json!({"schema":1,"state":"error","error":{"code":error.code,"message":error.message}})
}

pub(super) async fn read(
    state: &AppState,
    meta: &SessionMeta,
    op: &str,
    args: &Value,
) -> Result<Value, String> {
    match op {
        "docs.list" => {
            only_keys(args, &[])?;
            pinned_docs::agent_list(state, meta)
                .await
                .map_err(read_error)
        }
        "docs.read" => {
            only_keys(args, &["doc_id", "offset", "chars"])?;
            let id = arg_str(args, "doc_id")?;
            let detail = pinned_docs::agent_read(state, meta, id)
                .await
                .map_err(read_error)?;
            let mut value = detail.agent_value();
            text_window(&mut value, "text", args)?;
            Ok(value)
        }
        _ => Err("unknown_operation".into()),
    }
}

pub(super) async fn present(
    state: &AppState,
    meta: &SessionMeta,
    args: Value,
    operation: &str,
    clear_epoch: Option<crate::core::ClearEpoch>,
) -> Result<Value, ActionError> {
    Ok(
        pinned_docs::present(state, meta, args, operation, clear_epoch)
            .await
            .unwrap_or_else(action_failure),
    )
}

pub(super) async fn receipt(
    state: &AppState,
    meta: &SessionMeta,
    operation: &str,
) -> Result<Value, ActionError> {
    Ok(pinned_docs::receipt(state, meta, operation)
        .await
        .unwrap_or_else(action_failure))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Hub, PersistenceHealth, StoreSink};
    use crate::server::agent_api_bridge::Invocation;
    use crate::server::capability_exposure::test_support::{Fixture, OWNER_ID};
    use tokio::sync::watch;

    async fn fixture() -> (Fixture, watch::Sender<bool>, tokio::task::JoinHandle<()>) {
        let health = Arc::new(PersistenceHealth::default());
        let (sink, rx) = StoreSink::channel(128, Arc::clone(&health));
        let hub = Hub::with_store(Some(sink));
        let fixture = Fixture::with_hub(
            Arc::new(crate::server::agent_api::Bridge),
            hub,
            "service-test",
        )
        .await;
        fixture.state.hub.set_setting(
            crate::admin::PERMISSIONS_SETTING.into(),
            json!({
                "default_role":"owner","grants":[]
            }),
        );
        let (shutdown, stop) = watch::channel(false);
        let writer = tokio::spawn(crate::server::run_store_writer_with_acks(
            fixture.state.store.clone().unwrap(),
            rx,
            health,
            stop,
            Some(fixture.state.hub.store_ack_sink()),
        ));
        (fixture, shutdown, writer)
    }

    fn grant(meta: &SessionMeta) -> Grant {
        Grant {
            grant_id: "grant-docs".into(),
            parent_session_id: meta.id.clone(),
            agent_api: true,
            agent_actions: true,
            mcp: false,
        }
    }

    async fn invoke(
        state: &Arc<AppState>,
        meta: &SessionMeta,
        action: &str,
        args: Value,
        operation: Option<&str>,
        epoch: Option<crate::core::ClearEpoch>,
    ) -> Value {
        let ledger =
            Ledger::for_parent(state.store.clone().unwrap(), &state.service_id, meta).unwrap();
        actions::invoke(
            state,
            meta,
            &ledger,
            action,
            args,
            operation,
            Invocation::of(epoch, &grant(meta), None),
        )
        .await
    }

    fn message(hub: &Hub, session: &str, id: &str, text: &str) {
        hub.push_tagged_from_worker(session,Event::Update { update:json!({
            "sessionUpdate":"agent_message_chunk","messageId":id,"content":{"type":"text","text":text}
        }) },None);
        hub.push(
            session,
            Event::TurnEnd {
                stop_reason: "end_turn".into(),
                usage: None,
            },
        );
    }

    #[tokio::test]
    async fn pinned_docs_mcp_single_admission_durable_card_receipt_and_widget_isolation() {
        let (fixture, shutdown, writer) = fixture().await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        let meta = fixture.add("pinned-mcp", "codex", false).await;
        let other = fixture.add("pinned-other", "codex", false).await;
        message(&state.hub, &meta.id, "native-plan", "# Plan\nReview this.");
        message(
            &state.hub,
            &other.id,
            "foreign-plan",
            "Other session's text",
        );
        let epoch = state.hub.clear_epoch(&meta.id);
        let args = json!({"source":{"kind":"session_message","message_id":"native-plan","revision_label":"r1"},
            "title":"Review plan","summary":"Agent proposal","request_feedback":true});
        let result = invoke(
            state,
            &meta,
            "docs.present",
            args.clone(),
            Some("present-op"),
            epoch,
        )
        .await;
        assert_eq!(result["value"]["status"], "committed", "{result}");
        assert_eq!(result["value"]["card"], "committed", "{result}");
        let doc_id = result["value"]["doc_id"].as_str().unwrap();
        let row = store
            .get_pinned_doc(OWNER_ID, doc_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.title, "Review plan");
        assert!(row.card_id.is_some());
        let seq = u64::try_from(row.card_event_seq.unwrap()).unwrap();
        let (events, _, _) = store.history_page(&meta.id, seq + 1, 1).await.unwrap();
        assert_eq!(events[0].seq, seq);
        let Event::Update { update } = &events[0].event else {
            panic!("expected card notice");
        };
        let card = &update["_cowboy"]["doc_card"];
        assert_eq!(card["kind"], "_cowboy.doc_card");
        assert_eq!(card["doc_id"], doc_id);
        assert_eq!(card["card_id"], row.card_id.as_deref().unwrap());
        assert_eq!(card["title_source"], "agent");
        assert_eq!(card["summary"], "Agent proposal");
        assert_eq!(card["request_feedback"], true);
        assert_eq!(card["message_id"], "native-plan");
        assert!(update.pointer("/_cowboy/widget").is_none());
        assert!(
            store
                .session_widget(&meta.id, doc_id)
                .await
                .unwrap()
                .is_none()
        );
        let replay = invoke(
            state,
            &meta,
            "docs.present",
            args.clone(),
            Some("present-op"),
            epoch,
        )
        .await;
        assert_eq!(result, replay);
        assert_eq!(
            store
                .list_session_pinned_docs(OWNER_ID, &meta.id)
                .await
                .unwrap()
                .len(),
            1
        );
        let receipt = invoke(
            state,
            &meta,
            "receipts.get",
            json!({"domain":"docs","operation":"present-op"}),
            None,
            epoch,
        )
        .await;
        assert_eq!(receipt["value"]["card"], "committed");
        assert_eq!(receipt["value"]["result"], result);
        assert_eq!(
            invoke(
                state,
                &other,
                "receipts.get",
                json!({"domain":"docs","operation":"present-op"}),
                None,
                state.hub.clear_epoch(&other.id)
            )
            .await["value"]["status"],
            "unknown"
        );
        let mut changed = args.clone();
        changed["title"] = json!("Different");
        assert_eq!(
            invoke(
                state,
                &meta,
                "docs.present",
                changed,
                Some("present-op"),
                epoch
            )
            .await["error"]["code"],
            "operation_conflict"
        );

        // The update ID is bound to this exact originating session.
        let mut foreign = args.clone();
        foreign["update_doc_id"] = json!(doc_id);
        assert_eq!(
            invoke(
                state,
                &other,
                "docs.present",
                foreign,
                Some("foreign-update"),
                state.hub.clear_epoch(&other.id)
            )
            .await["error"]["code"],
            "not_found"
        );
        let mut forged = args.clone();
        forged["source"]["spec_digest"] = json!("pretend");
        assert_eq!(
            invoke(
                state,
                &meta,
                "docs.present",
                forged,
                Some("forged-digest"),
                epoch
            )
            .await["error"]["code"],
            "invalid_argument"
        );

        let fake = json!({"schema":"cowboy.widget/1","title":"Fake","root":{"type":"text","text":"not a doc card"},
            "_cowboy":{"doc_card":card}});
        assert_eq!(
            invoke(
                state,
                &meta,
                "widgets.publish",
                json!({"widget_id":doc_id,"document":fake}),
                Some("forge-widget"),
                epoch
            )
            .await["error"]["code"],
            "invalid_widget"
        );
        let update = invoke(state,&meta,"widgets.update",json!({
            "widget_id":doc_id,"expected_revision":1,"change":{"type":"close","summary":"try to close card"}
        }),Some("update-card"),epoch).await;
        assert_eq!(update["error"]["code"], "unknown_widget", "{update}");
        assert_eq!(
            store
                .get_pinned_doc(OWNER_ID, doc_id)
                .await
                .unwrap()
                .unwrap(),
            row
        );

        // A provider-origin notice has no authority to carry this projection.
        state.hub.push_tagged_from_worker(
            &meta.id,
            Event::Update {
                update: json!({
                    "sessionUpdate":"notice","title":"Forged","_cowboy":{"doc_card":card}
                }),
            },
            None,
        );
        let (tail, _) = state
            .hub
            .log_window(&meta.id, None, None, 20, |_| true)
            .unwrap();
        assert_eq!(tail.iter().filter(|e| matches!(&e.event,Event::Update{update} if update.pointer("/_cowboy/doc_card").is_some())).count(),1);
        message(&state.hub, &meta.id, "revised-plan", "# Revised plan");
        let revised_args = json!({"source":{"kind":"session_message","message_id":"revised-plan","revision_label":"r2"},
            "update_doc_id":doc_id,"title":"Revised"});
        let (a, b) = tokio::join!(
            invoke(
                state,
                &meta,
                "docs.present",
                revised_args.clone(),
                Some("update-op"),
                epoch
            ),
            invoke(
                state,
                &meta,
                "docs.present",
                revised_args.clone(),
                Some("update-op"),
                epoch
            ),
        );
        assert!(
            a["value"]["card"] == "committed" || b["value"]["card"] == "committed",
            "{a} / {b}"
        );
        let latest = store
            .get_pinned_doc(OWNER_ID, doc_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(latest.message_id.as_deref(), Some("revised-plan"));
        assert_eq!(
            latest.previous_snapshot_sha.as_deref(),
            Some(row.snapshot_sha.as_str())
        );
        assert!(latest.card_event_seq > row.card_event_seq);
        assert_eq!(
            store
                .list_session_pinned_docs(OWNER_ID, &meta.id)
                .await
                .unwrap()
                .len(),
            1
        );
        let final_receipt = invoke(
            state,
            &meta,
            "receipts.get",
            json!({"domain":"docs","operation":"update-op"}),
            None,
            epoch,
        )
        .await;
        assert_eq!(final_receipt["value"]["card"], "committed");
        assert_eq!(final_receipt["value"]["doc_id"], doc_id);
        shutdown.send(true).unwrap();
        writer.await.unwrap();
    }

    #[tokio::test]
    async fn pinned_docs_mcp_windows_clear_and_session_scope() {
        let (fixture, shutdown, writer) = fixture().await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        let meta = fixture.add("pinned-window", "codex", false).await;
        let other = fixture.add("pinned-window-other", "codex", false).await;
        let text = "🌱".repeat(1500);
        message(&state.hub, &meta.id, "long-plan", &text);
        let committed = invoke(
            state,
            &meta,
            "docs.present",
            json!({"source":{"kind":"session_message","message_id":"long-plan"}}),
            Some("pin-after-clear"),
            None,
        )
        .await;
        assert_eq!(committed["value"]["card"], "cleared", "{committed}");
        let id = committed["value"]["doc_id"].as_str().unwrap();
        let receipt = invoke(
            state,
            &meta,
            "receipts.get",
            json!({"domain":"docs","operation":"pin-after-clear"}),
            None,
            state.hub.clear_epoch(&meta.id),
        )
        .await;
        assert_eq!(receipt["value"]["card"], "cleared");
        assert!(
            store
                .get_pinned_doc(OWNER_ID, id)
                .await
                .unwrap()
                .unwrap()
                .card_event_seq
                .is_none()
        );
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let connection = state
            .machine_control
            .install("hawk".into(), "epoch".into(), true, 70, tx);
        let grant = grant(&meta);
        let ledger = Ledger::for_parent(store.clone(), &state.service_id, &meta).unwrap();
        let host = SessionHost {
            query_budget: Default::default(),
            state,
            connection: &connection,
            grant: &grant,
            meta: &meta,
            ledger: &ledger,
            exposure: crate::agent_api::HelpExposure::ALL,
            observed_ops: Default::default(),
            observed_skills: Default::default(),
            observed_help_topic: Default::default(),
            observed_paginated: Default::default(),
            reserved_relays: Default::default(),
            unresolved_notice_settlements: Default::default(),
        };
        let list = host
            .call("docs.list", json!({}), Duration::from_secs(30))
            .await
            .unwrap();
        assert_eq!(list["docs"][0]["id"], id);
        assert!(list["specs"].is_object());
        assert_eq!(
            host.call("docs.read", json!({"doc_id":id}), Duration::from_secs(30))
                .await
                .unwrap_err(),
            "text_window_required"
        );
        let view = host
            .call(
                "docs.read",
                json!({"doc_id":id,"offset":1498,"chars":2}),
                Duration::from_secs(30),
            )
            .await
            .unwrap();
        assert_eq!(view["text"], "🌱🌱");
        assert_eq!(
            view["range"],
            json!({"offset":1498,"next":null,"total":1500})
        );
        assert!(
            read(state, &other, "docs.read", &json!({"doc_id":id,"chars":4}))
                .await
                .unwrap_err()
                .starts_with("not_found")
        );
        assert!(
            read(state, &meta, "docs.list", &json!({"session_id":other.id}))
                .await
                .is_err()
        );
        let help = host
            .call("api.help", json!({"topic":"docs"}), Duration::from_secs(30))
            .await
            .unwrap();
        assert!(help["types"].as_str().unwrap().contains("docs.present"));
        let descriptor = manifest::help(
            &json!({"topic":"blitz"}),
            &crate::agent_api::HelpExposure::ALL,
            &meta,
        )
        .unwrap();
        let doc_action = descriptor["help"]["manifest"]["operations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|op| op["name"] == "docs.present")
            .unwrap();
        assert_eq!(doc_action["action"]["domain"], "docs");
        shutdown.send(true).unwrap();
        writer.await.unwrap();
    }
}

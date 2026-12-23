//! Promotion is the only operation that turns a side exchange into saved content.
use super::*;
use crate::runtime_wire::BtwExchange;
use std::fmt::Write as _;

#[derive(Deserialize)]
pub struct Promote {
    title: Option<String>,
    exchanges: Vec<BtwExchange>,
}

fn format_draft(exchanges: &[BtwExchange]) -> Result<String, String> {
    if exchanges.is_empty() || exchanges.len() > 64 {
        return Err("Provide between 1 and 64 side exchanges".into());
    }
    let mut draft = String::from("Side conversation\n");
    for exchange in exchanges {
        if exchange.question.trim().is_empty() || exchange.answer.trim().is_empty() {
            return Err("Each exchange needs a question and answer".into());
        }
        let _ = writeln!(
            draft,
            "\nQuestion: {}\n\nAnswer: {}",
            exchange.question, exchange.answer
        );
    }
    Ok(draft)
}

fn seed(
    hub: &crate::core::Hub,
    id: &str,
    title: Option<String>,
    draft: String,
    caller: &crate::prompt_origin::RequestCaller,
) -> Result<String, String> {
    let cmid = cowboy::model::short_id::mint_l("btw");
    crate::server::client_ws::save_session_draft(
        hub,
        id,
        draft,
        vec![],
        Some(cmid.clone()),
        caller,
    );
    let draft_id = hub
        .queue_and_drafts(id, |_| true)
        .and_then(|(_, drafts)| {
            drafts
                .into_iter()
                .find(|item| item.cmid.as_ref() == Some(&cmid))
        })
        .ok_or_else(|| format!("Fork {id} created but the draft could not be saved"))?
        .id;
    if let Some(title) = title.filter(|s| !s.trim().is_empty()) {
        hub.rename_session(id, title);
    }
    Ok(draft_id)
}

async fn promote(
    state: Arc<AppState>,
    auth: AuthenticatedProductRequest,
    id: String,
    request: Promote,
) -> Result<serde_json::Value, String> {
    let draft = format_draft(&request.exchanges)?;
    let caller = auth.caller.clone();
    let source = owned(&state, &auth.principal, &id)?;
    let fork = ForkRequest {
        operation: cowboy::model::short_id::mint_l("btw"),
        latest_completed: source.meta.status == crate::core::Status::Busy,
        message_id: None,
        reuse: None,
        config: Default::default(),
        agent_id: None,
        agent_revision: None,
        overrides: serde_json::Value::Null,
    };
    let (session_id, _) = fork_session(state.clone(), auth, id, fork)
        .await
        .map_err(|e| e.message)?;
    let draft_id = seed(&state.hub, &session_id, request.title, draft, &caller)?;
    lineage::flush_store_barrier(&state, &[&session_id])
        .await
        .map_err(|e| {
            format!("Fork {session_id} created but draft persistence could not be confirmed ({e})")
        })?;
    Ok(serde_json::json!({"session_id":session_id,"draft_id":draft_id}))
}

pub async fn promote_btw(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
    Json(request): Json<Promote>,
) -> Response {
    match tokio::spawn(promote(state, auth, id, request)).await {
        Ok(Ok(value)) => (StatusCode::CREATED, Json(value)).into_response(),
        Ok(Err(error)) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({"error":error})),
        )
            .into_response(),
        Err(_) => {
            failure("Promotion outcome unknown. Inspect the session list before retrying".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn btw_promotion_seeds_only_one_unsent_draft() {
        let hub = crate::core::Hub::new();
        hub.create_local_session(
            "dest".into(),
            "codex".into(),
            "/".into(),
            "fork".into(),
            SessionOrigin::Web,
            false,
        );
        assert!(format_draft(&[]).is_err());
        let draft = format_draft(&[BtwExchange {
            question: "why".into(),
            answer: "because".into(),
        }])
        .unwrap();
        let id = seed(
            &hub,
            "dest",
            Some("Side".into()),
            draft,
            &crate::prompt_origin::RequestCaller::Person,
        )
        .unwrap();
        let (queue, drafts) = hub.queue_and_drafts("dest", |_| true).unwrap();
        assert!(queue.is_empty());
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].id, id);
        assert!(drafts[0].text.contains("because"));
        assert_eq!(hub.session_info("dest").unwrap().meta.title, "Side");
    }

    #[tokio::test]
    async fn btw_promote_rejects_unsupported_native_fork() {
        let fixture = crate::server::peer_notices::tests::fixture().await;
        fixture.add("btw-source", "grok", false).await;
        let auth = AuthenticatedProductRequest {
            principal: crate::product_auth::ProductPrincipal {
                user_id: crate::server::capability_exposure::test_support::OWNER_ID.into(),
                username: "owner".into(),
                role: crate::admin::AdminRole::Owner,
            },
            caller: crate::prompt_origin::RequestCaller::Person,
            cookie_session: None,
            device_identity: None,
            permissions: fixture.state.hub.observe_product_permissions("owner"),
        };
        let response = promote_btw(
            State(fixture.state.clone()),
            Extension(auth),
            Path("btw-source".into()),
            Json(Promote {
                title: None,
                exchanges: vec![BtwExchange {
                    question: "why".into(),
                    answer: "because".into(),
                }],
            }),
        )
        .await;
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        assert!(
            String::from_utf8_lossy(&body).contains("cannot be forked"),
            "{body:?}"
        );
    }
}

use super::*;

/// The ordinary info response is unchanged. The dock can request only a
/// bounded progress line without a history/bootstrap read.
#[derive(Debug, Default, Deserialize)]
pub struct SessionInfoQuery {
    #[serde(default)]
    pub activity_only: bool,
}

pub async fn api_session_info(
    State(state): State<Arc<AppState>>,
    Path(session_id): Path<String>,
    Query(query): Query<SessionInfoQuery>,
) -> Response {
    if query.activity_only {
        return match state.hub.session_activity_preview(&session_id) {
            Some(activity) => (
                [(header::CACHE_CONTROL, "private, no-store")],
                Json(serde_json::json!({ "activity_preview": activity })),
            )
                .into_response(),
            None => (StatusCode::NOT_FOUND, "unknown session").into_response(),
        };
    }
    match state.hub.session_info(&session_id) {
        Some(mut info) => {
            info.meta = info.meta.for_client();
            if let (Some(db), Some(owner)) = (&state.store, info.meta.owner_user_id.as_deref())
                && let Ok(number) = i32::try_from(info.meta.active_agent_no)
                && let Ok(Some(scope)) = db.session_agent_scope(&session_id, number).await
                && let (Some(id), Some(revision)) = (scope.agent_id, scope.agent_revision)
            {
                let changed = db
                    .agent(owner, &id)
                    .await
                    .ok()
                    .flatten()
                    .is_none_or(|a| a.current_revision != revision);
                let mut v = serde_json::json!(info);
                v["agent_id"] = id.into();
                v["agent_revision"] = revision.into();
                v["agent_changed"] = changed.into();
                return Json(v).into_response();
            }
            Json(info).into_response()
        }
        None => (StatusCode::NOT_FOUND, "unknown session").into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_info_preview_is_opt_in() {
        let ordinary: SessionInfoQuery = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(!ordinary.activity_only);
        let preview: SessionInfoQuery =
            serde_json::from_value(serde_json::json!({"activity_only": true})).unwrap();
        assert!(preview.activity_only);
    }
}

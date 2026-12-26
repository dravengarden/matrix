//! `sessions.create`: the Agent API's additions to the product's creation
//! handler. The session is created exactly as the GUI would create it; its
//! title and its place in the Sessions list are applied afterwards, the way a
//! fork or copy is filed beside its source.
use super::*;
use crate::server::managed_calls::creator_grants;
use crate::session_folders::FolderActor;

/// What a `sessions.create` call asked for beyond the product handler's body.
pub(super) struct Spawn {
    title: Option<String>,
    /// The caller named no folder, so the session is filed beside its creator.
    beside_creator: bool,
}

impl Spawn {
    /// [`Self::prepare`] for a `sessions.create`; nothing for another call.
    pub(super) fn prepare_for(name: &str, input: &mut Value) -> Result<Option<Self>, &'static str> {
        if name != "sessions.create" {
            return Ok(None);
        }
        let spawn = Self::prepare(input)?;
        input["body"]["title"] = json!(spawn.title);
        Ok(Some(spawn))
    }

    /// Refuse a malformed body before the call is admitted, so the caller gets a
    /// definite rejection instead of a receipt of unknown effect. The body must
    /// also be one the product handler accepts.
    pub(super) fn check(input: &Value) -> Result<(), ActionError> {
        let mut probe = input.clone();
        Self::prepare(&mut probe)?;
        serde_json::from_value::<web::NewSessionRequest>(probe["body"].clone())
            .map(drop)
            .map_err(ActionError::from)
    }

    /// Agent creation follows the managed-worktree path of the GUI, so it can
    /// neither mark a session as a system session nor name its owner or origin.
    pub(super) fn prepare(input: &mut Value) -> Result<Self, &'static str> {
        let body = input
            .get_mut("body")
            .and_then(Value::as_object_mut)
            .ok_or("invalid_argument")?;
        if body.contains_key("parent_session_id")
            || body.contains_key("parent_relation")
            || body.contains_key("sidebar_parent_id")
            || body.contains_key("system")
            || body.contains_key("owner_user_id")
            || body.contains_key("origin")
        {
            return Err("invalid_argument");
        }
        // The title follows `sessions.rename`: text, trimmed, never empty.
        let title = match body.remove("title") {
            None | Some(Value::Null) => None,
            Some(Value::String(title)) => {
                Some(crate::core::Hub::clean_title(&title).map_err(|_| "invalid_argument")?)
            }
            Some(_) => return Err("invalid_argument"),
        };
        // Any named folder, including "" for the top level, is the caller's
        // choice. Only a request that names none follows its creator.
        let beside_creator = body.get("folder_id").is_none_or(Value::is_null);
        body.insert("origin".into(), json!("web"));
        Ok(Self {
            title,
            beside_creator,
        })
    }

    /// [`Self::place`], with the creator link written to the store before
    /// the creation's receipt is, so no grant ever waits for it.
    pub(super) async fn finish(
        self,
        state: &AppState,
        creator: &str,
        actor: &FolderActor,
        result: &mut Value,
        delegation: Option<Value>,
    ) {
        if let Some(session) = self.place(&state.hub, creator, actor, result) {
            let key = format!(
                "{}{session}",
                crate::core::settings_keys::DELEGATION_TASK_PREFIX
            );
            if let Some(delegation) = delegation.as_ref() {
                result["task_id"] = delegation["task_id"].clone();
            }
            // The product creation handler has already persisted the task
            // with the exact pinned generation's launch spec. Never replace
            // it with the admission-time candidate, especially on legacy
            // Provider packages that do not declare executor_v1.
            let legacy = delegation.as_ref().filter(|setting| {
                state.hub.setting(&key).is_none() && setting.get("delegation_launch").is_none()
            });
            if let Some(setting) = legacy {
                state.hub.set_setting(key.clone(), setting.clone());
            }
            state.hub.refresh_session_sidebar_meta(&session);
            if let Some(delegation) = legacy
                && let Some(store) = state.store.as_ref()
                && let Err(error) = store.put_setting(&key, delegation).await
            {
                tracing::warn!(%session, %error, "delegation setting left to the write-behind queue");
            }
            creator_grants::persist_creator(state.store.as_ref(), creator, &session).await;
        }
    }

    /// Apply the title and the placement to the session the handler created,
    /// and record its creator; returns the created session.
    ///
    /// `result` is the write receipt of the creation. Neither step may turn a
    /// created session into an error, which would invite a retry that creates
    /// a duplicate: a creator in Trash or gone, or any refusal, leaves the
    /// session where the handler put it.
    pub(super) fn place(
        self,
        hub: &crate::core::Hub,
        creator: &str,
        actor: &FolderActor,
        result: &Value,
    ) -> Option<String> {
        let created = result["http_status"]
            .as_u64()
            .is_some_and(|status| (200..300).contains(&status))
            .then(|| result["result"]["session_id"].as_str())
            .flatten();
        let session = created?;
        // The internal creation handler normally applied this before it
        // released the first row. Keep the fallback for older handlers.
        if hub
            .session_info(session)
            .is_some_and(|info| info.meta.parent_session_id.is_none())
        {
            web::place_agent_session(
                hub,
                creator,
                actor,
                session,
                self.title,
                self.beside_creator,
            );
        }
        Some(session.to_owned())
    }
}

/// A `queue.submit` from the session that created its target may start a
/// call-budget turn there (docs/managed-agent-calls.md#call-budgets): read
/// before the message is sent, granted once it was taken.
pub(super) async fn turn_grant(
    state: &AppState,
    sender: &str,
    name: &str,
    input: &Value,
) -> Option<creator_grants::Pending> {
    if name != "queue.submit" || !deliverable(input) {
        return None;
    }
    let child = input["session_id"].as_str()?;
    creator_grants::prepare(&state.hub, state.store.as_ref(), sender, child).await
}

/// Whether a `queue.submit` has something dispatch would prompt: text that
/// is not blank, or content blocks of which at least one decodes and is not
/// blank text, read with
/// dispatch's own precedence (content first). Anything else is dropped
/// before it is prompted and grants nothing.
fn deliverable(input: &Value) -> bool {
    let text = input["text"].as_str().unwrap_or_default();
    let content = input["content"].as_array().map_or(&[][..], Vec::as_slice);
    if content.is_empty() && text.trim().is_empty() {
        return false;
    }
    // Blank text blocks are not a message either.
    crate::server::client_commands::build_prompt_blocks(text, content).is_some_and(|blocks| {
        blocks.iter().any(|block| {
            serde_json::to_value(block).is_ok_and(|block| {
                block["type"] != "text"
                    || block["text"]
                        .as_str()
                        .is_some_and(|text| !text.trim().is_empty())
            })
        })
    })
}

/// Grant a [`turn_grant`] once its message's receipt says it was taken.
pub(super) async fn commit_turn_grant(
    state: &AppState,
    grant: Option<creator_grants::Pending>,
    receipt: &Value,
) {
    if let Some(grant) = grant {
        grant
            .commit(&state.hub, state.store.as_ref(), receipt)
            .await;
    }
}

#[cfg(test)]
#[path = "spawn_tests.rs"]
mod tests;

#[cfg(test)]
mod sidebar_parent_tests {
    use super::*;
    use crate::core::SessionParentRelation;

    #[test]
    fn nested_forged_parent_is_refused() {
        for key in ["parent_session_id", "sidebar_parent_id", "parent_relation"] {
            let mut input = json!({"body":{(key):"forged"}});
            assert!(Spawn::prepare(&mut input).is_err());
        }
    }

    #[tokio::test]
    async fn nested_creation_uses_verified_caller() {
        use crate::server::capability_exposure::test_support::{Fixture, OWNER_ID};

        let fixture = Fixture::new(Arc::new(crate::server::agent_api::Bridge)).await;
        let state = &fixture.state;
        let caller = fixture.add("caller", "codex", false).await;
        let mut input = json!({"body":{}});
        let user = identity(state, &caller, true).await.unwrap().principal;
        agent_target::select(state, &caller, &user, "sessions.create", &mut input)
            .await
            .unwrap();
        assert_eq!(input["body"]["machine_id"], caller.machine_id);
        assert_eq!(
            input["body"]["cwd"],
            caller.workspace_id.as_deref().unwrap()
        );
        let spawn = Spawn::prepare_for("sessions.create", &mut input)
            .unwrap()
            .unwrap();
        let actor = FolderActor {
            user_id: Some(OWNER_ID.into()),
            sees_all: false,
        };
        let outside = fixture.add("ordinary", "codex", false).await;
        assert!(outside.parent_session_id.is_none());
        fixture.add("created", "codex", false).await;
        let mut receipt = json!({"http_status":201, "result":{"session_id":"created"}});
        spawn
            .finish(state, &caller.id, &actor, &mut receipt, None)
            .await;
        let meta = state.hub.session_info("created").unwrap().meta;
        assert_eq!(meta.parent_session_id.as_deref(), Some(caller.id.as_str()));
        assert_eq!(meta.parent_relation, Some(SessionParentRelation::Spawned));
        assert!(
            state
                .hub
                .session_info("ordinary")
                .unwrap()
                .meta
                .parent_session_id
                .is_none()
        );
    }

    #[tokio::test]
    async fn session_parent_is_projected_by_spawn_finish() {
        use crate::server::capability_exposure::test_support::{Fixture, OWNER_ID};

        let fixture = Fixture::new(Arc::new(crate::server::agent_api::Bridge)).await;
        let state = &fixture.state;
        let actor = FolderActor {
            user_id: Some(OWNER_ID.into()),
            sees_all: false,
        };
        fixture.add("planner", "codex", false).await;
        state
            .hub
            .sync_apply_as(
                &actor,
                "folders",
                "create-work".into(),
                "create",
                &json!({"id":"work","name":"Work"}),
            )
            .unwrap();
        state
            .hub
            .sync_apply_as(
                &actor,
                "folders",
                "place-planner".into(),
                "place",
                &json!({"session_ids":["planner"],"folder":"work"}),
            )
            .unwrap();
        for (id, delegation, relation) in [
            (
                "delegated",
                Some(json!({"planner":"planner", "task_id":"t1"})),
                SessionParentRelation::Delegation,
            ),
            ("spawned", None, SessionParentRelation::Spawned),
        ] {
            let mut frames = state.hub.subscribe();
            let publication = state.hub.defer_session_publication(id).unwrap();
            fixture.add(id, "codex", false).await;
            let mut input = json!({"body":{"title":"Review sidebar"}});
            let spawn = Spawn::prepare_for("sessions.create", &mut input)
                .unwrap()
                .unwrap();
            if let Some(setting) = &delegation {
                state.hub.set_setting(
                    format!("{}{id}", crate::core::settings_keys::DELEGATION_TASK_PREFIX),
                    setting.clone(),
                );
            }
            web::place_agent_session(
                &state.hub,
                "planner",
                &actor,
                id,
                input["body"]["title"].as_str().map(str::to_owned),
                true,
            );
            drop(publication);
            let mut result = json!({"http_status":201, "result":{"session_id":id}});
            spawn
                .finish(state, "planner", &actor, &mut result, delegation)
                .await;
            let meta = state.hub.session_info(id).unwrap().meta;
            assert_eq!(meta.parent_session_id.as_deref(), Some("planner"));
            assert_eq!(meta.parent_relation, Some(relation));
            assert_eq!(
                meta.delegation_task_id.as_deref(),
                (id == "delegated").then_some("t1")
            );
            let mut patches = Vec::new();
            let mut updates = 0;
            while let Ok(frame) = frames.try_recv() {
                match frame.outbound() {
                    crate::core::Outbound::SyncPatch { state, value, .. } => {
                        if state == "folders" {
                            assert_eq!(value["placement"][id], "work");
                        }
                        patches.push(state.clone());
                    }
                    crate::core::Outbound::SessionUpdated { session } if session.id == id => {
                        assert_eq!(patches, ["folders", "order", "workspace-order"]);
                        assert_eq!(session.title, "Review sidebar");
                        assert_eq!(session.parent_session_id.as_deref(), Some("planner"));
                        assert_eq!(session.parent_relation, Some(relation));
                        assert_eq!(session.delegation_task_id, meta.delegation_task_id);
                        updates += 1;
                    }
                    _ => {}
                }
            }
            assert_eq!(updates, 1);
        }
    }

    #[tokio::test]
    async fn delegation_finish_preserves_the_prelaunch_pinned_setting() {
        use crate::server::capability_exposure::test_support::{Fixture, OWNER_ID};

        let fixture = Fixture::new(Arc::new(crate::server::agent_api::Bridge)).await;
        let state = &fixture.state;
        let actor = FolderActor {
            user_id: Some(OWNER_ID.into()),
            sees_all: false,
        };
        fixture.add("planner", "codex", false).await;
        fixture.add("executor", "codex", false).await;
        let key = format!(
            "{}executor",
            crate::core::settings_keys::DELEGATION_TASK_PREFIX
        );
        let store = state.store.as_ref().unwrap();
        // The package selected during creation was legacy, so only the
        // request-time candidate contains executor_v1.
        let pinned = json!({"planner":"planner","task_id":"t1"});
        let mut candidate = pinned.clone();
        candidate["delegation_launch"] = json!({"profile":"executor_v1"});
        store.put_setting(&key, &pinned).await.unwrap();
        state.hub.set_setting(key.clone(), pinned.clone());
        let spawn = Spawn::prepare(&mut json!({"body":{"folder_id":""}})).unwrap();
        let mut result = json!({"http_status":201, "result":{"session_id":"executor"}});
        spawn
            .finish(state, "planner", &actor, &mut result, Some(candidate))
            .await;
        assert_eq!(result["task_id"], "t1");
        assert_eq!(state.hub.setting(&key), Some(pinned.clone()));
        assert!(
            store
                .load_settings()
                .await
                .unwrap()
                .contains(&(key, pinned))
        );
    }
}

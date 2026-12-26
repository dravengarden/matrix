use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Apply {
    name: String,
    input: Value,
}

fn parse_write(args: &Value) -> Result<Apply, ActionError> {
    let input: Apply = serde_json::from_value(args.clone()).map_err(ActionError::from)?;
    if matches!(
        input.name.as_str(),
        "agents.create" | "agents.update" | "agents.patch" | "agents.duplicate" | "agents.archive"
    ) {
        return Err("owner_only_preference".into());
    }
    if !catalog::find(&input.name).ok_or("unknown_operation")?.write {
        return Err("read_only".into());
    }
    Ok(input)
}

pub(in crate::server::agent_api) async fn apply(
    state: &Arc<AppState>,
    parent: &SessionMeta,
    args: Value,
    operation: &str,
    (peer_wait_ms, peer_wait_supported): (u64, bool),
) -> Result<Value, ActionError> {
    let started = tokio::time::Instant::now();
    if !control_supported(state, parent) {
        return Err("unsupported_capability".into());
    }
    let mut input = parse_write(&args)?;
    let auth = identity(state, parent, true).await?;
    if matches!(
        input.name.as_str(),
        "sessions.delegate" | "sessions.create" | "sessions.duplicate" | "sessions.fork"
    ) && let Some(receipt) =
        replay_default_delegation(state, parent, &auth, &args, operation).await?
    {
        return Ok(receipt);
    }
    let (mut delegation, deprecated, mut selection) =
        prepare_target(state, parent, &auth, &mut input).await?;
    scoped_targets(&state.hub, parent, &input.name, &input.input)?;
    write_gate(
        state,
        parent,
        &input.name,
        &input.input,
        delegation.is_some(),
    )?;
    ensure_target_tails(state, parent, &input.name, &input.input).await?;
    let store = state.store.as_ref().ok_or("unavailable")?.clone();
    let slot = Arc::clone(&EFFECTS)
        .try_acquire_owned()
        .map_err(|_| "capacity")?;
    let owner = auth.principal.user_id.clone();
    let domain_operation = domain_operation(state, &owner, parent, operation);
    let hash = operation_digest(args);
    match store
        .admit_agent_operation(&owner, &parent.id, operation, &hash)
        .await
        .map_err(|_| "unavailable")?
    {
        Admission::Existing(result) => {
            current_identity(state, parent, &auth).await?;
            let receipt =
                web::peer_notices::replayed(Some(&store), &parent.id, result, &domain_operation)
                    .await?;
            return Ok(receipt_view(receipt));
        }
        Admission::Conflict => return Err("operation_conflict".into()),
        Admission::New => {}
    }
    let limit = wait_limit(parent, peer_wait_supported);
    let mut wait =
        web::peer_notices::Wait::new(&input.name, &input.input, (peer_wait_ms, limit), operation);
    let reply_deadline = if wait.active() {
        started + Duration::from_millis(peer_wait_ms + 5_000)
    } else {
        tokio::time::Instant::now() + Duration::from_millis(500)
    };
    if wait.active() {
        wait.anchor(started, reply_deadline);
        wait.observe_parent(&state.hub, &parent.id);
    }
    let _caller = wait.observe_caller();
    let state = Arc::clone(state);
    let parent = parent.clone();
    let operation = operation.to_owned();
    let pending =
        json!({"status":"pending","outcome":"unknown","domain_operation":domain_operation});
    // A caller disconnect must not cancel an admitted effect or its receipt.
    let task = tokio::spawn(async move {
        let _slot = slot;
        let refusal = if let Some(delegation) = &mut delegation {
            match delegate::admit_target(
                &state,
                &auth,
                &parent,
                &mut input.input,
                delegation,
                deprecated,
            )
            .await
            {
                Ok((reservation, target)) => {
                    selection = selection.or(target);
                    wait.set_delegation_reservation(reservation);
                    None
                }
                Err(refusal) => Some(refusal),
            }
        } else {
            None
        };
        let grant = spawn::turn_grant(&state, &parent.id, &input.name, &input.input).await;
        let shadow = delegation
            .as_ref()
            .map(|setting| delegate::shadow_intent(setting, &input.input));
        let mut result = if let Some(refusal) = refusal {
            refusal
        } else {
            let work = dispatch(
                &state,
                &parent,
                &input.name,
                input.input,
                (Some(&domain_operation), &mut wait, delegation),
                &auth,
            );
            match web::agents::routes::with_selection(selection.as_ref(), work).await {
                Ok(value) => value,
                Err(code) => errors::dispatch_refusal(&input.name, code),
            }
        };
        annotate(&mut result, selection, deprecated);
        delegate::record_shadow(&state, &parent, &result, shadow);
        // Successful creation transfers the reservation to its watch inside
        // dispatch; every other result frees the untransferred slot here.
        wait.set_delegation_reservation(None);
        spawn::commit_turn_grant(&state, grant, &result).await;
        result["domain_operation"] = json!(domain_operation);
        let asynchronous = wait.active().then(|| result.clone());
        wait.finish(&mut result).await;
        prefer_async_receipt(&wait, reply_deadline, &mut result, asynchronous);
        store
            .finish_agent_operation(&owner, &parent.id, &operation, &result)
            .await
            .map_err(|_| "outcome_unknown")?;
        current_identity(&state, &parent, &auth).await?;
        Ok(receipt_view(result))
    });
    submission_reply_at(task, pending, reply_deadline)
        .await
        .map_err(Into::into)
}

async fn prepare_target(
    state: &Arc<AppState>,
    parent: &SessionMeta,
    auth: &web::AuthenticatedProductRequest,
    input: &mut Apply,
) -> Result<(Option<Value>, bool, Option<web::agents::Binding>), ActionError> {
    if input.name == "sessions.delegate"
        && input.input.get("preset").is_some()
        && input.input.get("agent").is_none()
        && input.input.get("agent_id").is_none()
    {
        let account = input
            .input
            .as_object_mut()
            .and_then(|m| m.remove("provider_account_id"));
        let delegation = prepare_delegation(state, parent, auth, input, false)?;
        if let Some(account) = account {
            input.input["body"]["provider_account_id"] = account;
        }
        return Ok((Some(delegation), true, None));
    }
    let selected = agent_target::select(
        state,
        parent,
        &auth.principal,
        &input.name,
        &mut input.input,
    )
    .await?;
    let mut delegation = if input.name == "sessions.delegate" {
        let omitted = input.input.get("preset").is_none();
        if omitted {
            input.input["preset"] =
                json!(delegate::default_preset(state, auth, parent, &input.input).await?);
        }
        Some(prepare_delegation(state, parent, auth, input, omitted)?)
    } else {
        None
    };
    if let Some((b, _, overrides)) = &selected {
        if delegation
            .as_ref()
            .is_some_and(|d| d.get("runtime_machine_id").is_none())
            && b.pin.is_some()
        {
            // Delegation initially uses the project Machine as a placeholder.
            input.input["body"]["runtime_machine_id"] = Value::Null;
        }
        agent_target::project(&mut input.input["body"], b, overrides, true)?;
        if let Some(delegation) = &mut delegation
            && let Some(pin) = &b.pin
        {
            delegation["runtime_machine_id"] = json!(pin);
        }
    }
    Ok((
        delegation,
        selected.as_ref().is_some_and(|(_, legacy, _)| *legacy),
        selected.map(|(b, _, _)| b),
    ))
}

fn domain_operation(
    state: &AppState,
    owner: &str,
    parent: &SessionMeta,
    operation: &str,
) -> String {
    format!(
        "agent-{}",
        crate::admin::hex_sha256(
            &serde_json::to_vec(&(&state.service_id, owner, &parent.id, operation))
                .expect("strings serialize")
        )
    )
}

fn prepare_delegation(
    state: &AppState,
    parent: &SessionMeta,
    auth: &web::AuthenticatedProductRequest,
    input: &mut Apply,
    omitted: bool,
) -> Result<Value, ActionError> {
    let actor = web::folder_actor(state, &auth.principal);
    let (create, mut delegation) =
        delegate::Delegate::prepare(&state.hub, &actor, parent, std::mem::take(&mut input.input))?;
    if omitted {
        delegation["selection"] = json!("skill_config_default");
    }
    input.name = "sessions.create".into();
    input.input = create;
    Ok(delegation)
}

// Omitted-preset replays must not consult today's candidate availability.
async fn replay_default_delegation(
    state: &Arc<AppState>,
    parent: &SessionMeta,
    auth: &web::AuthenticatedProductRequest,
    args: &Value,
    operation: &str,
) -> Result<Option<Value>, ActionError> {
    let store = state.store.as_ref().ok_or("unavailable")?;
    let owner = &auth.principal.user_id;
    match store
        .lookup_agent_operation(
            owner,
            &parent.id,
            operation,
            &operation_digest(args.clone()),
        )
        .await
        .map_err(|_| "unavailable")?
    {
        Some(Admission::Existing(result)) => {
            current_identity(state, parent, auth).await?;
            let domain_operation = domain_operation(state, owner, parent, operation);
            let receipt =
                web::peer_notices::replayed(Some(store), &parent.id, result, &domain_operation)
                    .await?;
            Ok(Some(receipt_view(receipt)))
        }
        Some(Admission::Conflict) => Err("operation_conflict".into()),
        _ => Ok(None),
    }
}

async fn ensure_target_tails(
    state: &AppState,
    parent: &SessionMeta,
    name: &str,
    input: &Value,
) -> Result<(), ActionError> {
    state
        .hub
        .ensure_resident(&parent.id, "agent_control")
        .await
        .map_err(|_| "unavailable")?;
    for id in ["session_id", "to_session"]
        .into_iter()
        .filter_map(|key| input[key].as_str())
    {
        state
            .hub
            .ensure_resident(id, "agent_control")
            .await
            .map_err(|_| "unavailable")?;
    }
    if name == "sync.apply"
        && let Some(id) = input["state"]
            .as_str()
            .and_then(web::session_id_from_sync_state)
    {
        state
            .hub
            .ensure_resident(id, "agent_control")
            .await
            .map_err(|_| "unavailable")?;
    }
    if name == "sessions.create" {
        spawn::Spawn::check(input)?;
    }
    Ok(())
}

pub(super) fn operation_digest(mut args: Value) -> String {
    // This reply preference changes no dispatched effect. The digest must
    // also match a legacy Controller that received the same operation with
    // the optional wait removed by the MCP shim.
    if crate::managed_calls::protocol::peer_wait_requested("control.apply", &args).is_some()
        && let Some(input) = args["input"].as_object_mut()
    {
        input.remove("wait_ms_before_async");
    }
    crate::managed_calls::canonical_digest(&args)
}

#[cfg(test)]
pub(super) async fn submission_reply(
    task: tokio::task::JoinHandle<Result<Value, &'static str>>,
    pending: Value,
    wait: Duration,
) -> Result<Value, &'static str> {
    submission_reply_at(task, pending, tokio::time::Instant::now() + wait).await
}

async fn submission_reply_at(
    task: tokio::task::JoinHandle<Result<Value, &'static str>>,
    pending: Value,
    deadline: tokio::time::Instant,
) -> Result<Value, &'static str> {
    // Return before the gateway's transport deadline. Dropping a JoinHandle
    // detaches it; the admitted writer and durable result keep their owner.
    match tokio::time::timeout_at(deadline, task).await {
        Ok(result) => result.map_err(|_| "outcome_unknown")?,
        Err(_) => Ok(pending),
    }
}

pub(super) fn annotate(
    result: &mut Value,
    selection: Option<web::agents::Binding>,
    deprecated: bool,
) {
    if let Some(b) = selection {
        if let Some(route) = b.route {
            result["matrix_route"] = route;
        }
        if let Some(alias) = b.alias {
            result["alias_warning"] = json!({"alias":alias,"canonical_id":b.id});
        }
    }
    if deprecated {
        result["deprecation"] =
            json!("Pass agent instead of provider, provider_account_id or preset");
    }
}

fn wait_limit(parent: &SessionMeta, supported: bool) -> u64 {
    if supported {
        crate::managed_calls::protocol::peer_wait_provider_limit(&parent.provider)
    } else {
        0
    }
}

fn prefer_async_receipt(
    wait: &web::peer_notices::Wait,
    reply_deadline: tokio::time::Instant,
    result: &mut Value,
    asynchronous: Option<Value>,
) {
    let can_persist_inline =
        wait.caller_open() && tokio::time::Instant::now() + Duration::from_secs(2) < reply_deadline;
    if !can_persist_inline
        && result["notify"] == "delivered_inline"
        && let Some(earlier) = asynchronous
    {
        *result = earlier;
    }
}

#[cfg(test)]
pub(super) fn test_auth(parent: &SessionMeta) -> web::AuthenticatedProductRequest {
    web::AuthenticatedProductRequest {
        principal: crate::product_auth::ProductPrincipal {
            user_id: web::capability_exposure::test_support::OWNER_ID.into(),
            username: "owner".into(),
            role: crate::admin::AdminRole::Owner,
        },
        caller: crate::prompt_origin::RequestCaller::agent(&parent.id),
        cookie_session: None,
        device_identity: None,
        permissions: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use web::capability_exposure::test_support::{Fixture, OWNER_ID};

    async fn settled_operation(
        store: &crate::store::Store,
        parent: &SessionMeta,
        operation: &str,
    ) -> Value {
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if let Some(Some(value)) = store
                    .agent_operation_receipt(OWNER_ID, &parent.id, operation)
                    .await
                    .unwrap()
                {
                    break value;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn sol_gate_replayed_operations_return_the_durable_refusal_and_free_failed_slots() {
        let fixture = Fixture::new(Arc::new(crate::server::agent_api::Bridge)).await;
        let state = &fixture.state;
        let parent = fixture.add("planner", "claude-code", false).await;
        state.hub.set_setting(
            crate::admin::PERMISSIONS_SETTING.into(),
            json!({"default_role":"operator","grants":[{"account":"owner","role":"owner"}]}),
        );
        state
            .hub
            .set_config_preference(&parent.id, "model".into(), json!("opus"))
            .unwrap();
        let marker_key = cowboy::sol_delegation_delivery::setting_key(&parent.id);
        let marker = json!({"schema":1,"revision":1,"enabled":true});
        state
            .store
            .as_ref()
            .unwrap()
            .put_setting(&marker_key, &marker)
            .await
            .unwrap();
        state.hub.load_settings(vec![(marker_key, marker)]);
        let worker = serde_json::from_value(json!({
            "session_id":parent.id, "worker_epoch":"worker-one", "generation":"worker-build",
            "state":"running", "config_options":[{"id":"model","currentValue":"opus"}],
            "launch":{
                "session_id":parent.id,"provider":parent.provider,
                "provider_version":parent.provider_version,
                "provider_generation_digest":parent.provider_generation_digest,
                "provider_behavior":parent.provider_behavior,"cwd":parent.cwd,
                "generation":"worker-build"
            }
        }))
        .unwrap();
        let runtime =
            crate::remote_runtime::RemoteRuntime::for_test(state.hub.clone(), vec![worker]);
        runtime.connect_for_test();
        state
            .runtime_router
            .install(parent.machine_id.clone(), runtime);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let _connection = state.machine_control.install(
            parent.machine_id.clone(),
            "connection".into(),
            true,
            crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
            tx,
        );
        assert!(control_supported(state, &parent));
        let store = state.store.as_ref().unwrap();
        let request = json!({"name":"sessions.delegate","input":{
            "preset":"codex/astra-6-3-medium", "task_id":"task", "title":"Build", "brief":"Work.",
            "owner_requested":true
        }});
        // No resolved named account exists. The admitted operation is
        // definitely rejected, not a transport error or unknown effect.
        let reply = apply(state, &parent, request.clone(), "quota", (0, false))
            .await
            .unwrap();
        let durable = settled_operation(store, &parent, "quota").await;
        assert_eq!(durable["status"], "rejected");
        assert_eq!(durable["error"], "codex_quota_unavailable");
        assert!(
            durable["reason"]
                .as_str()
                .is_some_and(|reason| !reason.is_empty())
        );
        assert!(durable.get("http_status").is_none());
        assert!(reply == durable || reply["status"] == "pending");
        assert_eq!(web::sol_delegation::gate::view(state, &parent)["active"], 0);

        // Non-Sol delegation on an existing legacy planner keeps ordinary
        // runtime placement, not the Codex policy account error.
        let mut other = request.clone();
        other["input"]["preset"] = json!("claude-code/sonnet");
        apply(state, &parent, other, "non-sol", (0, false))
            .await
            .unwrap();
        assert_eq!(
            settled_operation(store, &parent, "non-sol").await["error"],
            "unknown_workspace"
        );

        // Clearing the legacy state changes new operations, but cannot make
        // an already rejected operation execute on replay.
        state.hub.retire_sol_delegation_context(&parent.id);
        assert_eq!(
            apply(state, &parent, request.clone(), "quota", (0, false))
                .await
                .unwrap(),
            durable
        );
        assert_eq!(web::sol_delegation::gate::view(state, &parent)["active"], 0);
        apply(state, &parent, request, "ordinary", (0, false))
            .await
            .unwrap();
        assert_eq!(
            settled_operation(store, &parent, "ordinary").await["error"],
            "unknown_workspace"
        );
    }

    #[tokio::test]
    async fn execute_and_receipt_report_safe_actionable_validation_errors() {
        let fixture = Fixture::new(Arc::new(crate::server::agent_api::Bridge)).await;
        let state = &fixture.state;
        let parent = fixture.add("planner-errors", "codex", false).await;
        state.hub.set_setting(
            crate::admin::PERMISSIONS_SETTING.into(),
            json!({"default_role":"operator","grants":[{"account":"owner","role":"owner"}]}),
        );
        let worker = serde_json::from_value(json!({
            "session_id":parent.id, "worker_epoch":"worker-one", "generation":"worker-build",
            "state":"running",
            "launch":{
                "session_id":parent.id,"provider":parent.provider,
                "provider_version":parent.provider_version,
                "provider_generation_digest":parent.provider_generation_digest,
                "provider_behavior":parent.provider_behavior,"cwd":parent.cwd,
                "generation":"worker-build"
            }
        }))
        .unwrap();
        let runtime =
            crate::remote_runtime::RemoteRuntime::for_test(state.hub.clone(), vec![worker]);
        runtime.connect_for_test();
        state
            .runtime_router
            .install(parent.machine_id.clone(), runtime);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let _connection = state.machine_control.install(
            parent.machine_id.clone(),
            "connection".into(),
            true,
            crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
            tx,
        );
        assert!(control_supported(state, &parent));

        let ledger = Ledger::for_parent(
            state.store.as_ref().unwrap().clone(),
            &state.service_id,
            &parent,
        )
        .unwrap();
        let invocation = web::agent_api_bridge::Invocation {
            clear_epoch: state.hub.clear_epoch(&parent.id),
            grant_id: "test-grant".into(),
            worker_epoch: None,
            peer_wait_ms: 0,
            peer_wait_supported: false,
        };
        const PRIVATE: &str = "private-input-not-for-error";
        let valid = json!({"name":"sessions.delegate","input":{
            "preset":"codex/astra-6-3-medium", "task_id":"task", "title":"Build", "brief":PRIVATE
        }});
        let mut cases = Vec::new();
        for (key, value, code, hint) in [
            (
                "preset",
                json!(PRIVATE),
                "invalid_preset",
                "provider/preset",
            ),
            (
                "task_id",
                json!(format!("{PRIVATE}/bad")),
                "invalid_task_id",
                "1 to 64",
            ),
            ("base", json!({"commit":PRIVATE}), "invalid_base", "SHA"),
            (
                "wait_ms_before_async",
                json!(PRIVATE),
                "invalid_argument",
                "argument types",
            ),
            (
                "surplus",
                json!(PRIVATE),
                "invalid_argument",
                "surplus is not accepted",
            ),
        ] {
            let mut request = valid.clone();
            request["input"][key] = value;
            cases.push((
                "control.apply",
                request,
                Some("delegate-validation"),
                code,
                hint,
            ));
        }
        cases.extend([
            (
                "calls.cancel",
                json!({"call_id":PRIVATE}),
                Some("wrong-operation"),
                "operation_must_be_call_id",
                "operation to equal arguments.call_id",
            ),
            (
                "calls.cancel",
                json!({"call_id":PRIVATE, "surplus":PRIVATE}),
                Some("cancel-validation"),
                "invalid_argument",
                "surplus is not accepted; options are call_id",
            ),
            (
                "calls.cancel",
                json!({"call_id":{"secret":PRIVATE}}),
                Some("cancel-validation"),
                "invalid_argument",
                "call_id must be an id string",
            ),
            (
                "receipts.get",
                json!({"domain":PRIVATE,"operation":"read-validation"}),
                None,
                "invalid_argument",
                "receipt domain",
            ),
            (
                "receipts.get",
                json!({"domain":"control","operation":PRIVATE,"extra":PRIVATE}),
                None,
                "invalid_argument",
                "extra is not accepted",
            ),
        ]);
        for (action, args, operation, code, hint) in cases {
            let reply = actions::invoke(
                state,
                &parent,
                &ledger,
                action,
                args,
                operation,
                invocation.clone(),
            )
            .await;
            assert_eq!(reply["schema"], 1, "{reply}");
            assert_eq!(reply["state"], "error", "{reply}");
            assert_eq!(reply["error"]["code"], code, "{reply}");
            let message = reply["error"]["message"].as_str().unwrap();
            assert!(message.contains(hint), "{message}");
            assert!(message.contains("matrix_read"), "{message}");
            assert!(!reply.to_string().contains(PRIVATE), "{reply}");
        }
        // Malformed delegation is refused before the operation is admitted.
        assert!(
            state
                .store
                .as_ref()
                .unwrap()
                .agent_operation_receipt(OWNER_ID, &parent.id, "delegate-validation")
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn sessions_create_keeps_folder_machine() {
        use crate::session_folders::defaults::DefaultKey;

        let fixture = Fixture::new(Arc::new(crate::server::agent_api::Bridge)).await;
        let state = &fixture.state;
        let caller = fixture.add("caller", "codex", false).await;
        let auth = test_auth(&caller);
        state
            .hub
            .sync_apply_as(
                &web::folder_actor(state, &auth.principal),
                "folders",
                "create-work".into(),
                "create",
                &json!({"id":"work","name":"Work","defaults":{"machine":"other","project":"project"}}),
            )
            .unwrap();
        let mut create = Apply {
            name: "sessions.create".into(),
            input: json!({"body":{"folder_id":"work"}}),
        };
        prepare_target(state, &caller, &auth, &mut create)
            .await
            .unwrap();
        let body = &create.input["body"];
        let defaults =
            web::folder_defaults::resolve(state, &auth.principal, body["folder_id"].as_str())
                .unwrap();
        let machine = web::folder_defaults::value(&defaults, DefaultKey::Machine);
        assert_eq!(
            body["machine_id"].as_str().or(machine.as_deref()),
            Some("other")
        );
        assert!(body["runtime_machine_id"].is_null());
        assert!(body["cwd"].is_null());
        assert_eq!(
            web::folder_defaults::value(&defaults, DefaultKey::Project).as_deref(),
            Some("project")
        );
        assert!(!placement_stays_on(body, &caller.machine_id, &caller));
    }

    #[tokio::test]
    async fn prepare_target_records_agent_pin_and_rejects_conflicting_runtime() {
        let fixture = Fixture::with_pins(
            Arc::new(crate::server::agent_api::Bridge),
            crate::core::Hub::new(),
            "pin-test",
            None,
            None,
            &["codex=ovh".into()],
        )
        .await;
        let state = &fixture.state;
        let parent = fixture.add("planner-pin", "codex", false).await;
        let account = web::agents::tests_support::deny_account(state).await;
        let store = state.store.as_ref().unwrap();
        let revision = store.provider_accounts(OWNER_ID).await.unwrap().revision;
        store
            .mutate_provider_accounts(
                OWNER_ID,
                "allow-pin-account",
                &crate::store::provider_accounts::Mutation {
                    expected_revision: revision,
                    change: crate::store::provider_accounts::Change::SetAgentInitiatedUse {
                        id: account.clone(),
                        value: crate::store::provider_accounts::agent_use::AgentInitiatedUse::Allow,
                    },
                },
            )
            .await
            .unwrap();
        let agent_id = store
            .create_agent(
                OWNER_ID,
                "Pinned Codex",
                &crate::store::reader_floor::AgentRevision {
                    required_policy_schema: None,
                    runtime: "codex".into(),
                    backend_id: "codex.openai".into(),
                    account_id: account.as_str().to_owned(),
                    model: json!("gpt-6.3-astra"),
                    effort: json!("medium"),
                    override_policy: [("preset".to_owned(), json!("codex/astra-6-3-medium"))]
                        .into_iter()
                        .collect(),
                    placement: Default::default(),
                    explicit_empty_tools: false,
                    tools: vec![],
                    mcp_bindings: vec![],
                    skills: vec![],
                    budgets: Default::default(),
                    concurrency: 1,
                    roles: vec![],
                    unattended_eligible: true,
                },
                None,
            )
            .await
            .unwrap();
        let auth = test_auth(&parent);

        // Omitted runtime_machine_id clears the placeholder and records the pin.
        let mut omitted = Apply {
            name: "sessions.delegate".into(),
            input: json!({
                "agent": agent_id,
                "task_id": "t-pin-omitted",
                "title": "Pinned",
                "brief": "Work."
            }),
        };
        let (delegation, _, selection) = prepare_target(state, &parent, &auth, &mut omitted)
            .await
            .unwrap();
        assert_eq!(
            selection.as_ref().and_then(|b| b.pin.as_deref()),
            Some("ovh")
        );
        assert_eq!(delegation.unwrap()["runtime_machine_id"], json!("ovh"));
        assert_eq!(omitted.input["body"]["runtime_machine_id"], json!("ovh"));

        // Matching explicit runtime_machine_id succeeds and preserves the pin.
        let mut matching = Apply {
            name: "sessions.delegate".into(),
            input: json!({
                "agent": agent_id,
                "runtime_machine_id": "ovh",
                "task_id": "t-pin-match",
                "title": "Pinned",
                "brief": "Work."
            }),
        };
        let (delegation, _, _) = prepare_target(state, &parent, &auth, &mut matching)
            .await
            .unwrap();
        assert_eq!(delegation.unwrap()["runtime_machine_id"], json!("ovh"));
        assert_eq!(matching.input["body"]["runtime_machine_id"], json!("ovh"));

        // Conflicting explicit runtime_machine_id fails closed with runtime_policy.
        let mut conflicting = Apply {
            name: "sessions.delegate".into(),
            input: json!({
                "agent": agent_id,
                "runtime_machine_id": "hawk",
                "task_id": "t-pin-conflict",
                "title": "Pinned",
                "brief": "Work."
            }),
        };
        let err = prepare_target(state, &parent, &auth, &mut conflicting)
            .await
            .unwrap_err();
        assert_eq!(err.code, "runtime_policy");
    }
}

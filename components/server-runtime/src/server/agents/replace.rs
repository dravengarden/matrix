use super::*;
use crate::store::agents::replacement::{Replacement, Selection};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    expected_revision: i64,
    draft: Fields,
    operation_id: String,
    preview: Option<String>,
    step_up: Option<preferences::step_up::StepUp>,
    #[serde(default)]
    selected: Selection,
}

pub(super) async fn replace(
    State(s): Server,
    Extension(auth): Auth,
    Path(id): Path<String>,
    Extension(challenges): Extension<Arc<preferences::Challenges>>,
    peer: Option<Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    Json(req): Json<Request>,
) -> Response {
    if !auth.is_person() {
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Some(r) = auth.account_write_refusal() {
        return r;
    }
    let owner = &auth.principal.user_id;
    let source = &id;
    let digest = crate::managed_calls::canonical_digest(&json!([
        source,
        req.operation_id,
        req.expected_revision,
        req.draft,
        req.preview,
        req.selected
    ]));

    let authorization = if req.preview.is_some() {
        if let Some(db) = &s.store
            && let Ok(Some(v)) = db
                .replacement_receipt(owner, &req.operation_id, &digest)
                .await
        {
            return Json(v).into_response();
        }
        let Some(step) = &req.step_up else {
            return StatusCode::PRECONDITION_REQUIRED.into_response();
        };
        match approval(
            &s,
            &auth,
            &challenges,
            peer,
            &digest,
            step,
            preferences::step_up::V4Operation::AgentReplace { agent: source },
        )
        .await
        {
            Ok(r) => Some(r),
            Err(response) => return *response,
        }
    } else {
        None
    };
    response(
        tokio::spawn(async move {
            let work = run(&s, &auth.principal.user_id, &id, req, digest);
            if let Some(r) = authorization {
                crate::store::portolan::authorization::authorized(r, work).await
            } else {
                work.await
            }
        })
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("unavailable"))),
    )
}
pub(super) async fn approval(
    s: &Arc<AppState>,
    auth: &AuthenticatedProductRequest,
    challenges: &preferences::Challenges,
    peer: Option<Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    digest: &str,
    step: &preferences::step_up::StepUp,
    v4_operation: preferences::step_up::V4Operation<'_>,
) -> Result<crate::store::portolan::authorization::Request, Box<Response>> {
    use preferences::step_up::{Proof, advice, authorize_for};
    let owner = &auth.principal.user_id;
    let scoped = crate::managed_calls::canonical_digest(&json!([
        owner,
        auth.cookie_session.as_ref().map(|s| &s.session_id),
        digest
    ]));
    match authorize_for(
        s,
        auth,
        challenges,
        peer.map(|Extension(axum::extract::ConnectInfo(addr))| addr),
        scoped,
        step,
        crate::store::portolan::authorization::Purpose::Agent,
        Some(v4_operation),
    )
    .await
    {
        Ok(Proof::Challenge(v)) => Err(Box::new(Json(v).into_response())),
        Ok(Proof::Verified(mut r)) => {
            r.digest = digest.to_owned();
            Ok(*r)
        }
        Err(code) => Err(Box::new(
            (
                StatusCode::FORBIDDEN,
                Json(json!({"error":{"code":code,"message":advice(code)}})),
            )
                .into_response(),
        )),
    }
}
fn definition(state: &AppState, old: &Agent, f: &Fields) -> Result<AgentRevision> {
    let previous = &old.definition;
    ensure!(
        previous.runtime != f.runtime || previous.account_id != f.account_id,
        "agent_identity_fixed"
    );
    // This editor has no authority to discard or transplant non-form policies.
    ensure!(
        previous.tools.is_empty()
            && previous.skills.is_empty()
            && previous.mcp_bindings.is_empty()
            && previous.roles.is_empty()
            && previous.placement.is_empty()
            && previous.budgets.is_empty()
            && previous
                .override_policy
                .keys()
                .all(|k| matches!(k.as_str(), "preset" | "allow_session_override")),
        "incompatible_configuration"
    );
    let mut d = catalog::definition(state, f, None)?;
    d.concurrency = previous.concurrency;
    d.unattended_eligible = previous.unattended_eligible;
    Ok(d)
}
/// Reuse only untouched generated destinations. The preview discloses
/// the existing defaults and name, all covered by the confirmation digest.
async fn destination(
    db: &Store,
    owner: &str,
    d: &AgentRevision,
) -> Result<Option<(String, Agent)>> {
    let generated = db.generated_agent_ids(owner).await?;
    for (id, a) in db.agents(owner).await? {
        if !a.archived && a.current_revision == 1 && a.slug.is_some() && generated.contains(&id) {
            let mut proposed = d.clone();
            if proposed.model.is_null() && proposed.effort.is_null() {
                proposed.model = a.definition.model.clone();
                proposed.effort = a.definition.effort.clone();
                if let Some(p) = a.definition.override_policy.get("preset") {
                    proposed.override_policy.insert("preset".into(), p.clone());
                }
            }
            let mut effective = a.definition.clone();
            defaults::interactive_policy(&mut effective);
            if proposed == effective {
                // Adoption CAS compares the untouched immutable payload.
                return Ok(Some((id, a)));
            }
        }
    }
    Ok(None)
}

async fn run(
    state: &AppState,
    owner: &str,
    source: &str,
    req: Request,
    digest: String,
) -> Result<Value> {
    let db = store(state)?;
    let operation = &req.operation_id;
    ensure!(
        !operation.is_empty() && operation.len() <= 128,
        "invalid_operation"
    );
    let _order = state
        .hub
        .ordered_folder_change()
        .await
        .map_err(anyhow::Error::msg)?;
    if let Some(receipt) = db.replacement_receipt(owner, operation, &digest).await? {
        return Ok(receipt);
    }
    let old = db.agent(owner, source).await?.context("agent_not_found")?;
    ensure!(
        !old.archived && old.current_revision == req.expected_revision,
        "agent_conflict"
    );
    let f = &req.draft;
    let draft = definition(state, &old, f)?;
    let existing = destination(db, owner, &draft).await?;
    let (slug, adopt, d, name) = if let Some((id, a)) = existing {
        let info = json!({"id":id,"revision":a.current_revision,"name":a.name,"model":a.definition.model,"effort":a.definition.effort});
        (
            a.slug.context("agent_conflict")?,
            Some(info),
            a.definition,
            a.name,
        )
    } else {
        (
            db.proposed_slug(owner, None, &draft).await?,
            None,
            draft,
            f.name.clone(),
        )
    };
    let provider = catalog::admit(&state.accounts, owner, &d)
        .await
        .map_err(anyhow::Error::msg)?;

    let ledger = state.automations.ledger_or_none()?;
    let mut inputs = db.replacement_inputs(owner, source, &d.account_id).await?;
    if let Some(ledger) = ledger {
        let targets = ledger.automation_agent_targets(owner, source).await?;
        inputs.automations = targets.into_iter().collect();
    }
    ensure!(inputs.revision == req.expected_revision, "agent_conflict");
    let admission = blueprint_admission(state, owner, &d).await?;
    let preview = crate::managed_calls::canonical_digest(&json!([
        owner, source, operation, f, slug, inputs, admission, adopt, d
    ]));
    let Some(expected) = req.preview else {
        return Ok(
            json!({"adopt":adopt,"preview":preview,"slug":slug,"compatible":true,"inputs":inputs}),
        );
    };
    ensure!(preview == expected, "agent_conflict");
    for route in &req.selected.routes {
        db.agent_route(owner, route)
            .await?
            .context("agent_conflict")?;
    }
    let id = adopt
        .as_ref()
        .and_then(|v| v["id"].as_str())
        .map(str::to_owned)
        .unwrap_or_else(|| cowboy::model::short_id::mint_m("agt"));
    let binding = Binding {
        pair: None,
        route: None,
        alias: None,
        id: id.clone(),
        revision: 1,
        account: d.account_id.parse().map_err(anyhow::Error::msg)?,
        pin: state
            .supervisor
            .single_allowed_runtime_machine(&provider)
            .map(str::to_owned),
        provider,
        preset: None,
    };
    let plans = automations::api::agent_binding::replacement_plans(
        state,
        owner,
        source,
        &binding,
        Some(&req.selected.automations),
    )
    .await?;
    let mut folders = db.load_session_folders().await?;
    for folder in &mut folders {
        if req.selected.folders.contains(&folder.id)
            && folder.owner_user_id.as_deref() == Some(owner)
        {
            use crate::session_folders::defaults::DefaultKey;
            for key in [DefaultKey::DefaultAgentId, DefaultKey::AgentEpoch] {
                folder.defaults.insert(key, Some(id.clone()));
            }
        }
    }
    let save = async |private: Vec<_>, staged: Vec<_>| {
        db.replace_agent(Replacement {
            owner,
            source,
            id: &id,
            name: &name,
            adopt: adopt.is_some(),
            slug: &slug,
            operation,
            digest: &digest,
            inputs: &inputs,
            selected: &req.selected,
            definition: &d,
            private: &private,
            staged: &staged,
            held: None,
        })
        .await
    };
    let receipt = match ledger {
        Some(ledger) => {
            let from = Rebind {
                source,
                selected: Some(&req.selected.automations),
                expected: Some(&inputs.automations),
            };
            ledger
                .restage(owner, from, (&id, 1, &d), &plans, save)
                .await?
        }
        None => {
            ensure!(req.selected.automations.is_empty(), "agent_conflict");
            save(vec![], vec![]).await?
        }
    };
    if !req.selected.folders.is_empty() {
        state.hub.publish_agent_folders(folders);
    }
    Ok(receipt)
}

#[cfg(test)]
pub(in crate::server) mod tests {
    use super::*;
    use crate::server::automations::ledger::tests::decide;
    use crate::server::capability_exposure::test_support::OWNER_ID;
    use crate::server::home_admission_http::Automations;
    use crate::store::automations::ChallengeAction;
    use crate::store::provider_accounts::{Change, Mutation, MutationResult};
    use crate::store::reader_floor::{Route, RouteOverlay};

    fn assert_projection_batch(
        rows: &[crate::store::portolan::Revision],
        expected: &[&str],
    ) -> Result<()> {
        let docs = rows
            .iter()
            .map(|r| serde_json::from_str::<Value>(&r.projection))
            .collect::<serde_json::Result<Vec<_>>>()?;
        assert_eq!(
            docs.iter()
                .map(|d| d["kind"].as_str().unwrap())
                .collect::<Vec<_>>(),
            expected
        );
        let pin = &docs[0]["fields"]["bindings"][0];
        assert_eq!(pin["selection"]["id"], docs[1]["id"]);
        assert_eq!(pin["selection"]["revision"], docs[1]["fields"]["revision"]);
        assert_eq!(pin["definition"], docs[1]["fields"]["definition"]);
        Ok(())
    }

    async fn second_account(
        state: &AppState,
        db: &Store,
    ) -> Result<crate::provider_account::ProviderAccountId> {
        let MutationResult::Applied(second) = db
            .mutate_provider_accounts(
                OWNER_ID,
                "replace-account",
                &Mutation {
                    expected_revision: db.provider_accounts(OWNER_ID).await?.revision,
                    change: Change::Create {
                        provider_id: "codex".into(),
                        label: "Second".into(),
                    },
                },
            )
            .await?
        else {
            anyhow::bail!("account")
        };
        let method = catalog::method(&catalog::manifest(state, "codex")?)?;
        db.backfill_account_metadata(OWNER_ID, &second.account_id, "codex", &method, "openai")
            .await?;
        db.backfill_account_groups(OWNER_ID, |_| {
            Some(crate::store::provider_accounts::identities::Method {
                kind: method.kind,
                schema: method.credential_schema.clone(),
            })
        })
        .await?;
        db.execute_for_test(&format!(
            "UPDATE identities SET handle='pika' WHERE source_account_id='{}'",
            second.account_id.as_str()
        ))
        .await?;
        Ok(second.account_id)
    }
    #[tokio::test]
    async fn duplicate_creates_and_blueprint_patch_races_have_one_winner() -> Result<()> {
        use crate::store::{agents::AgentChange, portolan::BlueprintCommit};
        let fixture = peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let (source, _) = tests_support::seed(state, "codex").await?;
        let db = store(state)?;
        let second = second_account(state, db).await?;
        let mut d = db.agent(OWNER_ID, &source).await?.unwrap().definition;
        d.account_id = second.as_str().to_owned();
        let (a, b) = tokio::join!(
            db.create_stable_agent(OWNER_ID, "First", &d),
            db.create_stable_agent(OWNER_ID, "Second", &d)
        );
        assert_ne!(a.is_ok(), b.is_ok());
        let id = a.or(b)?;
        db.start_capture(
            |_| Ok(()),
            crate::server::agent_tools::previous_group,
            Some(OWNER_ID),
            false,
        )
        .await?;
        let base = i64::try_from(db.portolan_history().await?.len())?;
        let fields = json!({"name":"Blueprint"});
        let edit = AgentChange {
            id: &id,
            expected: 1,
            operation: "blueprint-edit",
            session: None,
            fields: &fields,
            defaults: &d,
            commit: BlueprintCommit {
                base,
                digest: "edit",
                confirmation: None,
            },
            held: None,
        };
        let preset = catalog::manifest(state, "codex")?
            .configuration
            .presets
            .into_iter()
            .find(|p| p.is_default)
            .unwrap();
        let (model, effort) = catalog::pair(&preset);
        let patch = super::super::Change::Patch(
            id.clone(),
            json!({"expected_revision":1,"model":model,"effort":effort}),
        );
        let (web, blueprint) = tokio::join!(
            mutate(state, OWNER_ID, patch),
            db.revise_agent_blueprint(OWNER_ID, edit)
        );
        assert_ne!(web.is_ok(), blueprint.is_ok());
        let head = db.agent(OWNER_ID, &id).await?.unwrap();
        assert_eq!(head.current_revision, 2);
        assert_eq!(head.slug.as_deref(), Some("codex-pika"));
        assert_eq!(head.definition.account_id, second.as_str());
        assert_eq!(db.agent_revision(OWNER_ID, &id, 1).await?, Some(d.clone()));
        assert_projection_batch(
            &db.portolan_history().await?[usize::try_from(base)?..],
            &["agents", "resources"],
        )?;
        assert_eq!(
            head.definition.model,
            if web.is_ok() { model } else { d.model }
        );
        assert!(db.agent("other", &id).await?.is_none());
        Ok(())
    }

    async fn stage_fixture(state: &AppState, source: &str, slug: &str) -> Result<(String, String)> {
        use crate::server::automations::api::{StageRequest, stage_inner};
        let config = json!({
            "schema":"cowboy.automation/v1","slug":slug,"title":"Report",
            "trigger":{"kind":"manual"},"target":{"machine":"ovh","workspace":{"mode":"project_checkout","project":"project"}},
            "agent":{"provider":"auto","execution_profile":"trusted_unattended","read_confinement":"host_wide_acknowledged"},
            "prompt":{"file":"PROMPT.md"}
        });
        let request: StageRequest = serde_json::from_value(
            json!({"operation_id":format!("stage-{slug}"),"agent_id":source,
            "files":{"automation.jsonc":config.to_string(),"PROMPT.md":"Summarize changes"}}),
        )?;
        let staged = stage_inner(state, OWNER_ID, slug, request, None, None)
            .await
            .unwrap();
        Ok((staged.revision.automation_id, staged.revision.id))
    }

    #[tokio::test]
    async fn replacement_restages_only_selected_automations_and_preserves_captures() -> Result<()> {
        let fixture = peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let (source, _) = super::super::tests::seed(state, "codex").await?;
        let db = store(state)?;
        let second = second_account(state, db).await?;
        db.execute_for_test(r#"UPDATE machines SET public_key='fixture-key', inventory='{"workspaces":[{"id":"project","display_name":"Project","canonical_path":"/srv/project"}]}' WHERE id='ovh'"#).await?;
        let home = Automations::install(state).await;
        let ledger = state.automations.ledger().unwrap();
        let (moved, prior) = stage_fixture(state, &source, "report").await?;
        decide(ledger, &moved, ChallengeAction::Approve).await?;
        let kept = stage_fixture(state, &source, "unselected").await?;
        let original = ledger.automation_binding(OWNER_ID, &prior).await?.unwrap();
        let mut request = json!({"draft":{"name":"Replacement","runtime":"codex","backend":"codex.openai","account_id":second,"model":null,"effort":null},"expected_revision":1,"operation_id":"replace-automation","selected":{"folders":[],"routes":[],"automations":[moved]}});
        request["preview"] = run(
            state,
            OWNER_ID,
            &source,
            serde_json::from_value(request.clone())?,
            "plan".into(),
        )
        .await?["preview"]
            .clone();
        let receipt = run(
            state,
            OWNER_ID,
            &source,
            serde_json::from_value(request)?,
            "confirmed".into(),
        )
        .await?;
        let new = receipt["id"].as_str().unwrap();
        let staged = receipt["staged_automation_revisions"].as_array().unwrap();
        assert_eq!(staged.len(), 1);
        let revision = staged[0].as_str().unwrap();
        assert_ne!(revision, prior);
        assert_eq!(
            ledger.automation_agent_targets(OWNER_ID, &source).await?,
            vec![kept.clone()]
        );
        decide(ledger, &kept.0, ChallengeAction::Archive).await?;
        db.replace_session_folders(Some(OWNER_ID), &[]).await?;
        let agent = db.agent(OWNER_ID, &source).await?.unwrap();
        assert_eq!(
            db.revise_agent(OWNER_ID, &source, 1, &agent.name, &agent.definition, true)
                .await
                .unwrap_err()
                .to_string(),
            "agent_in_use"
        );
        assert_eq!(
            ledger.automation_agent_targets(OWNER_ID, new).await?,
            vec![(moved, revision.to_owned())]
        );
        assert_eq!(
            ledger
                .automation_binding(OWNER_ID, &prior)
                .await?
                .unwrap()
                .payload,
            original.payload
        );
        let capture = ledger
            .automation_binding(OWNER_ID, revision)
            .await?
            .unwrap();
        assert_eq!(capture.agent_id, new);
        assert_eq!(
            ledger.automation_agent_source(OWNER_ID, revision).await?,
            Some((new.to_owned(), 1))
        );
        let projection = db
            .agent_revision(OWNER_ID, new, capture.agent_revision)
            .await?
            .unwrap();
        assert!(projection.model.is_null() && projection.effort.is_null());
        assert_eq!(
            ledger
                .executable_automation_revision(revision)
                .await?
                .unwrap()
                .provider_account_id
                .as_deref(),
            Some(second.as_str())
        );
        home.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn generated_destination_and_folder_only_move_ignore_unavailable_automation() -> Result<()>
    {
        let fixture = peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let (_, account) = tests_support::seed(state, "codex").await?;
        let db = store(state)?;
        let second = second_account(state, db).await?;
        db.execute_for_test(&format!(
            "UPDATE identities SET handle='first' WHERE source_account_id='{account}'"
        ))
        .await?;
        defaults::generate(&state.accounts, OWNER_ID).await?;
        let heads = db.agents(OWNER_ID).await?;
        let (source, old) = heads
            .iter()
            .find(|(_, a)| a.slug.as_deref() == Some("codex-first"))
            .unwrap();
        let (dest, existing) = heads
            .iter()
            .find(|(_, a)| a.slug.as_deref() == Some("codex-pika"))
            .unwrap();
        db.execute_for_test(r#"UPDATE machines SET public_key='fixture-key', inventory='{"workspaces":[{"id":"project","display_name":"Project","canonical_path":"/srv/project"}]}' WHERE id='ovh'"#).await?;
        let home = Automations::install(state).await;
        let ledger = state.automations.ledger().unwrap();
        let kept = stage_fixture(state, source, "offline").await?;
        db.execute_for_test("UPDATE machines SET inventory='{}' WHERE id='ovh'")
            .await?;
        let mut folders = db.load_session_folders().await?;
        let folder = folders.iter_mut().find(|f| f.id == "codex-one").unwrap();
        folder.defaults.insert(
            crate::session_folders::defaults::DefaultKey::DefaultAgentId,
            Some(source.clone()),
        );
        db.replace_session_folders(Some(OWNER_ID), &folders).await?;
        let mut request = json!({"expected_revision":old.current_revision,"draft":{"name":"Replacement","account_id":second,"runtime":"codex","backend":"codex.openai","model":existing.definition.model,"effort":existing.definition.effort,"allow_session_override":true},"operation_id":"adopt","selected":{"folders":["codex-one"],"automations":[],"routes":[]}});
        let plan = run(
            state,
            OWNER_ID,
            source,
            serde_json::from_value(request.clone())?,
            "plan".into(),
        )
        .await?;
        assert_eq!(plan["adopt"]["id"], *dest);
        assert_eq!(plan["inputs"]["automations"][&kept.0], kept.1);
        request["preview"] = plan["preview"].clone();
        let receipt = run(
            state,
            OWNER_ID,
            source,
            serde_json::from_value(request)?,
            "apply".into(),
        )
        .await?;
        assert_eq!(receipt["id"], *dest);
        assert_eq!(receipt["adopted"], true);
        assert_eq!(db.agents(OWNER_ID).await?.len(), heads.len());
        assert_eq!(
            ledger.automation_agent_targets(OWNER_ID, source).await?,
            vec![kept]
        );
        home.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn archive_serializes_against_route_creation() -> Result<()> {
        let fixture = peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let (source, _) = tests_support::seed(state, "codex").await?;
        let db = store(state)?;
        let d = db.agent(OWNER_ID, &source).await?.unwrap().definition;
        let id = db.create_agent(OWNER_ID, "race", &d, None).await?;
        let route = Route {
            role: "analyst".into(),
            class: "routine".into(),
            agent_ids: vec![id.clone()],
            revision: 0,
            pins: None,
            overlay: None,
        };
        let (archive, route) = tokio::join!(
            db.revise_agent(OWNER_ID, &id, 1, "race", &d, true),
            db.save_agent_route(OWNER_ID, "triage", &route)
        );
        assert_ne!(archive.is_ok(), route.is_ok());
        assert_eq!(
            db.agent(OWNER_ID, &id).await?.unwrap().archived,
            route.is_err()
        );
        Ok(())
    }

    async fn capture_fixture(db: &Store) -> Result<crate::store::portolan::authorization::Request> {
        use crate::store::portolan::authorization::{Purpose, Request};
        let session = crate::store::ProductUserSession {
            token_hash: "fixture-token".into(),
            session_id: "fixture-agent-session".into(),
            user_id: OWNER_ID.into(),
            client_kind: "browser".into(),
            principal_class: "human".into(),
            created_at_ms: 1,
            expires_at_ms: i64::MAX,
            last_seen_at_ms: 1,
            user_agent: None,
            passkey_verified_at_ms: Some(1),
            primary_authenticated_at_ms: 1,
            primary_auth_method: Some("passkey".into()),
            revoked_at_ms: None,
            revoke_reason: None,
            auth_provider_id: Some("cardea".into()),
            auth_issuer: None,
            auth_subject: None,
            auth_sid: None,
            id_token_ciphertext: None,
        };
        db.insert_user_session(&session).await?;
        db.start_capture(
            |_| Ok(()),
            crate::server::agent_tools::previous_group,
            Some(OWNER_ID),
            false,
        )
        .await?;
        Ok(Request {
            purpose: Purpose::Agent,
            session,
            current: Box::new(|| true),
            digest: "digest".into(),
            proof_expires_ms: Some(i64::MAX),
            proof: Some("fixture-proof".into()),
            registry_revision: None,
        })
    }

    /// Adopt `set` with the approval that a person gives for exactly this.
    pub(in crate::server) async fn adopt_approved(
        db: &Store,
        account: &str,
        id: &str,
        revision: i64,
        set: &[crate::store::policy_profiles::registry::Selection],
    ) -> Result<i64> {
        use crate::store::{
            policy_profiles::registry::adoption_digest, portolan::authorization::authorized,
        };
        let mut proof = capture_fixture(db).await?;
        let registry = db.provider_accounts(OWNER_ID).await?;
        let member = registry
            .accounts
            .iter()
            .find(|a| a.id.as_str() == account)
            .unwrap();
        let digest = adoption_digest(OWNER_ID, id, revision, set);
        proof.digest = digest.clone();
        PatchApproval {
            digest,
            registry: registry.revision,
            admission: member.admission_revision.unwrap_or(registry.revision),
        }
        .bind(&mut proof);
        authorized(proof, db.adopt_resources(OWNER_ID, id, revision, set)).await
    }

    #[tokio::test]
    async fn policy_profiles_authorized_standalone_additions_pin_both_heads() -> Result<()> {
        standalone_additions(true).await
    }

    #[tokio::test]
    async fn policy_profiles_required_skill_on_implicit_tools_is_readable() -> Result<()> {
        standalone_additions(false).await
    }

    async fn standalone_additions(server: bool) -> Result<()> {
        use crate::store::policy_profiles::registry::{Resource, Selection as Pin};
        let fixture = peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let (id, account) = tests_support::seed(state, "codex").await?;
        let db = store(state)?;
        let mut set: Vec<_> = db
            .agent_resources(OWNER_ID, &id, 1)
            .await?
            .into_iter()
            .map(|b| b.selection)
            .collect();
        let resources = [
            json!({"skill":{"catalog_id":"review","summary":"Review","triggers":[],"runtimes":["codex"],"requires":["skills.list"]}}),
            json!({"mcp":{"name":"reports","placement":"workspace","transport":"stdio","tools":["read"],"sources":[]}}),
        ];
        for definition in resources.into_iter().take(if server { 2 } else { 1 }) {
            let resource: Resource = serde_json::from_value(definition)?;
            let (id, revision) = db
                .append_resource_revision(OWNER_ID, &resource, None, false)
                .await?;
            set.push(Pin {
                id,
                revision,
                constraints: None,
            });
        }
        let account = account.as_str();
        assert_eq!(adopt_approved(db, account, &id, 1, &set).await?, 2);
        let next = db.agent_revision(OWNER_ID, &id, 2).await?.unwrap();
        assert_eq!(next.skills, ["review"]);
        assert_eq!(
            next.mcp_bindings,
            if server { vec!["reports"] } else { vec![] }
        );
        assert_eq!(db.agent_resources(OWNER_ID, &id, 2).await?.len(), set.len());
        assert!(db.adopt_resources(OWNER_ID, &id, 1, &set).await.is_err());
        if !server {
            tests_support::identity(state).await?;
            let auth = AuthenticatedProductRequest {
                principal: crate::product_auth::ProductPrincipal {
                    user_id: OWNER_ID.into(),
                    username: "owner".into(),
                    role: crate::admin::AdminRole::Owner,
                },
                caller: crate::prompt_origin::RequestCaller::Person,
                cookie_session: None,
                device_identity: None,
                permissions: None,
            };
            let mut req: NewSessionRequest =
                serde_json::from_value(json!({"provider":"codex","machine_id":"local"}))?;
            req.binding = Some(
                resolve(state, OWNER_ID, &id, &Value::Null, false)
                    .await
                    .map_err(anyhow::Error::msg)?,
            );
            assert!(state.machine_control.connection_protocol("local").is_none());
            assert!(state.runtime_router.runtime("local").is_none());
            let response = Box::pin(crate::server::session_api::create_local_session(
                state,
                &auth,
                req,
                "skill-reader".into(),
                Some("/tmp".into()),
                account.parse().unwrap(),
                None,
            ))
            .await;
            let status = response.status();
            let body = axum::body::to_bytes(response.into_body(), 4096).await?;
            assert_eq!(
                status,
                StatusCode::CREATED,
                "{}",
                String::from_utf8_lossy(&body)
            );
            let meta = state.hub.session_info("skill-reader").unwrap().meta;
            let pins = resources::skills(state, OWNER_ID, &meta)
                .await
                .map_err(anyhow::Error::msg)?
                .unwrap();
            assert_eq!(pins["review"]["id"], set[1].id);
        }
        Ok(())
    }

    #[tokio::test]
    async fn patch_approval_is_invalidated_by_account_policy_change() -> Result<()> {
        use crate::store::portolan::authorization::authorized;
        let fixture = peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let (id, account) = tests_support::seed(state, "codex").await?;
        let db = store(state)?;
        let default = tests_support::signed_default(state, &account, true)?;
        let mut fields =
            json!({"expected_revision":1,"model":default.model,"effort":default.effort});
        let plan = patch_fields(state, OWNER_ID, &id, &mut fields).await?;
        let approved = patch_approval(state, OWNER_ID, &id, &plan).await?;
        let mut proof = capture_fixture(db).await?;
        proof.digest = approved.digest.clone();
        approved.bind(&mut proof);
        let revision = proof.registry_revision.unwrap();
        let change = Change::SetAgentInitiatedUse {
            id: account.parse().unwrap(),
            value: crate::store::provider_accounts::agent_use::AgentInitiatedUse::Deny,
        };
        assert!(matches!(
            db.mutate_provider_accounts(
                OWNER_ID,
                "deny",
                &Mutation {
                    expected_revision: revision,
                    change
                }
            )
            .await?,
            MutationResult::Applied(_)
        ));
        let new = patch_approval(state, OWNER_ID, &id, &plan).await?;
        assert_ne!(approved.digest, new.digest);
        let fresh = |policy: &PatchApproval| {
            let mut req = crate::store::portolan::authorization::Request {
                session: proof.session.clone(),
                purpose: proof.purpose,
                digest: policy.digest.clone(),
                proof_expires_ms: proof.proof_expires_ms,
                proof: Some("fresh-proof".into()),
                registry_revision: None,
                current: Box::new(|| true),
            };
            policy.bind(&mut req);
            req
        };
        let valid = fresh(&new);
        let mut stale_admission = fresh(&new);
        stale_admission.purpose = crate::store::portolan::authorization::Purpose::AgentPatch {
            admission_revision: new.admission + 1,
        };
        let error = authorized(proof, commit_patch(state, OWNER_ID, &id, &plan))
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "agent_conflict");
        let error = authorized(stale_admission, commit_patch(state, OWNER_ID, &id, &plan))
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "agent_conflict");
        assert_eq!(db.agent(OWNER_ID, &id).await?.unwrap().current_revision, 1);
        authorized(valid, commit_patch(state, OWNER_ID, &id, &plan)).await?;
        assert_eq!(db.agent(OWNER_ID, &id).await?.unwrap().current_revision, 2);
        Ok(())
    }

    #[tokio::test]
    async fn replacement_adopts_pre_override_generated_destination_without_rewriting_it()
    -> Result<()> {
        let fixture = peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let (source, _) = tests_support::seed(state, "codex").await?;
        let db = store(state)?;
        let second = second_account(state, db).await?;
        let d = tests_support::signed_default(state, second.as_str(), false)?;
        let key = json!(["codex", second, catalog::preset(&d)]).to_string();
        let id = db.create_agent(OWNER_ID, "Older", &d, Some(&key)).await?;
        defaults::generate(&state.accounts, OWNER_ID).await?;
        let source = db
            .agent(OWNER_ID, &source)
            .await?
            .unwrap()
            .alias_of
            .unwrap_or(source);
        let mut folders = db.load_session_folders().await?;
        let folder = folders.iter_mut().find(|f| f.id == "codex-one").unwrap();
        folder.defaults.insert(
            crate::session_folders::defaults::DefaultKey::DefaultAgentId,
            Some(source.clone()),
        );
        db.replace_session_folders(Some(OWNER_ID), &folders).await?;
        let mut request = json!({"expected_revision":1,"draft":{"name":"Replacement","account_id":second,"runtime":"codex","backend":"codex.openai","model":d.model,"effort":d.effort,"allow_session_override":true},"operation_id":"adopt-older","selected":{"folders":["codex-one"],"automations":[],"routes":[]}});
        let plan = run(
            state,
            OWNER_ID,
            &source,
            serde_json::from_value(request.clone())?,
            "plan".into(),
        )
        .await?;
        assert_eq!(plan["adopt"]["id"], id);
        request["preview"] = plan["preview"].clone();
        let receipt = run(
            state,
            OWNER_ID,
            &source,
            serde_json::from_value(request)?,
            "apply".into(),
        )
        .await?;
        assert_eq!(receipt["id"], id);
        let adopted = db.agent(OWNER_ID, &id).await?.unwrap();
        assert_eq!(adopted.definition, d);
        assert_eq!(adopted.current_revision, 1);
        Ok(())
    }

    #[tokio::test]
    async fn replacement_is_atomic_replayable_and_fences_stale_folder_snapshots() -> Result<()> {
        let fixture = peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let (source, _) = super::super::tests::seed(state, "codex").await?;
        let db = store(state)?;
        let second = second_account(state, db).await?;
        let route = Route {
            role: "analyst".into(),
            class: "routine".into(),
            agent_ids: vec![source.clone()],
            revision: 0,
            pins: Some(BTreeMap::from([(source.clone(), 1)])),
            overlay: Some(RouteOverlay {
                version: 1,
                allowed_models: vec!["m".into()],
            }),
        };
        db.save_agent_route(OWNER_ID, "triage", &route).await?;
        assert!(
            db.save_agent_route(OWNER_ID, "triage", &route)
                .await
                .is_err()
        );
        assert!(db.card_route_members(OWNER_ID, "triage").await?.is_none());
        let old = db.load_session_folders().await?;
        let mut request = json!({"draft":{"name":"Other","runtime":"codex","backend":"codex.openai","account_id":second,"model":null,"effort":null},"expected_revision":1,"operation_id":"replace","selected":{"folders":["codex-one"],"routes":["triage"],"automations":[]}});
        let preview = run(
            state,
            OWNER_ID,
            &source,
            serde_json::from_value(request.clone())?,
            "digest".into(),
        )
        .await?;
        assert_eq!(preview["slug"], "codex-pika");
        request["preview"] = preview["preview"].clone();
        db.replace_session_folders(Some(OWNER_ID), &old).await?;
        assert!(
            run(
                state,
                OWNER_ID,
                &source,
                serde_json::from_value(request.clone())?,
                "digest".into()
            )
            .await
            .is_err()
        );
        assert_eq!(db.agents(OWNER_ID).await?.len(), 1);
        request.as_object_mut().unwrap().remove("preview");
        request["preview"] = run(
            state,
            OWNER_ID,
            &source,
            serde_json::from_value(request.clone())?,
            "digest".into(),
        )
        .await?["preview"]
            .clone();
        let approval = capture_fixture(db).await?;
        let before = db.portolan_history().await?.len();
        let receipt = crate::store::portolan::authorization::authorized(
            approval,
            run(
                state,
                OWNER_ID,
                &source,
                serde_json::from_value(request.clone())?,
                "digest".into(),
            ),
        )
        .await?;
        let history = db.portolan_history().await?;
        assert_projection_batch(&history[before..], &["agents", "resources", "routes"])?;
        assert!(history[before..].iter().all(|r| r.privileged));
        assert_eq!(
            receipt,
            run(
                state,
                OWNER_ID,
                &source,
                serde_json::from_value(request)?,
                "digest".into()
            )
            .await?
        );
        assert_eq!(db.portolan_history().await?.len(), history.len());
        assert!(
            db.replacement_receipt("other", "replace", "digest")
                .await?
                .is_none()
        );
        assert!(
            db.replace_session_folders(Some(OWNER_ID), &old)
                .await
                .is_err()
        );
        let route = db.agent_route(OWNER_ID, "triage").await?.unwrap();
        assert_eq!(route.revision, 2);
        assert_eq!(route.agent_ids[0], receipt["id"]);
        assert_eq!(route.pins.unwrap()[&route.agent_ids[0]], 1);
        assert!(route.overlay.is_some());
        let sync = state.hub.sync_value("folders");
        for f in sync["folders"].as_array().unwrap() {
            assert_eq!(
                f["defaults"]["default_agent_id"],
                if f["id"] == "codex-one" {
                    receipt["id"].clone()
                } else {
                    json!(source)
                }
            );
        }
        Ok(())
    }
}

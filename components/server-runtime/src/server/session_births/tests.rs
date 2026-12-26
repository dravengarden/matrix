//! Only test Homes. No workers or effect handlers run.
use super::{kind::Kind, *};
use crate::{
    core::{SessionOrigin, Status},
    ledger_format::SESSION_BIRTHS,
    model::settings_keys as keys,
    server::session_actor::import::tests::Desk,
    store::{
        Store,
        session_marks::births::keyed::{Claim, Writer},
    },
};
use serde_json::json;

const ID: &str = "child";

fn local() -> Kind {
    Kind::Local {
        operation: "op".into(),
    }
}

fn registration(kind: &Kind) -> SessionRegistration {
    SessionRegistration {
        id: ID.into(),
        provider: "codex".into(),
        provider_version: String::new(),
        provider_generation_digest: String::new(),
        provider_account_id: Default::default(),
        provider_auth_generation: None,
        provider_behavior: None,
        machine_id: "local".into(),
        workspace_id: None,
        workspace_name: None,
        workspace_source_path: None,
        execution_binding: None,
        cwd: "/tmp".into(),
        title: "title".into(),
        origin: SessionOrigin::Api,
        system: matches!(kind, Kind::System { .. }),
        owner_user_id: matches!(kind, Kind::Experiment { .. }).then(|| "o".into()),
        owner_username: None,
    }
}

fn plan() -> Plan {
    Plan {
        title: "title".into(),
        preferences: json!({}),
        paused: true,
        prompt: Some(
            serde_json::from_value(json!({
                "id":"first", "cmid":"initial:child", "text":"only once",
                "origin":{"kind":"owner"}, "initiator":{"kind":"owner"}
            }))
            .unwrap(),
        ),
        drafts: vec![],
    }
}

struct Home {
    desk: Desk,
    writer: Writer,
    gate: TranscriptGate,
}

impl Home {
    async fn new() -> Self {
        let desk = Desk::new(Default::default()).await;
        let floor = desk.directory().join("floor");
        std::fs::write(
            &floor,
            json!({"schema":1,"readerSchema":SESSION_BIRTHS}).to_string(),
        )
        .unwrap();
        let writer = Writer::for_test(desk.host.ledger().clone(), floor.clone());
        Self {
            desk,
            writer,
            gate: TranscriptGate::new(floor),
        }
    }

    async fn claim(&self, store: &Store, kind: &Kind, plan: &Plan) -> Result<Claim> {
        self.with_registration(store, kind, &registration(kind), plan)
            .await
    }

    async fn with_registration(
        &self,
        store: &Store,
        kind: &Kind,
        registration: &SessionRegistration,
        plan: &Plan,
    ) -> Result<Claim> {
        let request = kind.request(
            registration,
            plan.prompt.as_ref().map(|item| item.text.as_str()),
        )?;
        self.writer
            .claim(store, ID, "codex", &kind.key()?, request, || {
                Ok((kind.facts(registration, plan)?, plan.clone()))
            })
            .await
    }

    async fn register(&self, kind: &Kind, plan: &Plan) {
        assert!(matches!(
            self.claim(&self.desk.store, kind, plan).await.unwrap(),
            Claim::Register(_)
        ));
        self.desk.hub.await_birth(ID, REASON);
        let mut meta = Hub::prepare_session(registration(kind));
        meta.status = Status::Running;
        self.desk.store.insert_session(&meta).await.unwrap();
        assert!(self.desk.hub.project_persisted_session(meta));
        assert!(matches!(
            self.claim(&self.desk.store, kind, plan).await.unwrap(),
            Claim::Open
        ));
        assert!(
            self.desk
                .store
                .execute_for_test("UPDATE sessions SET title='wrong' WHERE id='child'")
                .await
                .is_err()
        );
    }

    async fn begin(&self, plan: &Plan) -> Result<()> {
        self.desk.moves().give_birth(ID, plan, &self.gate).await?;
        self.desk.hub.mark_session(ID, SessionMark::Moved);
        self.desk.hub.admit_left_out([ID]);
        Ok(())
    }

    async fn recover(&self) {
        let store = &self.desk.store;
        store
            .settle_session_marks(Some(self.desk.directory().join("home")), None)
            .await
            .unwrap();
        if let Some(plan) = store.births().await.unwrap().remove(ID) {
            self.begin(&plan.unwrap().interrupted()).await.unwrap();
        }
    }

    async fn end(mut self) {
        assert_eq!(self.desk.sent(), 0);
        self.desk.end().await;
    }
}

#[tokio::test]
async fn no_writer_and_no_other_provider_can_reserve_even_an_empty_plan() {
    let home = Home::new().await;
    let store = &home.desk.store;
    let ledger = home.desk.host.ledger();
    let off = Writer::new(
        ledger.clone(),
        &Gate::new(home.desk.directory().join("floor")),
    );
    assert!(
        off.claim(store, ID, "codex", "key", json!({}), || unreachable!())
            .await
            .is_err()
    );
    let mut named = registration(&local());
    named.provider_account_id = "00000000-0000-0000-0000-000000000001"
        .to_owned()
        .try_into()
        .unwrap();
    assert!(local().facts(&named, &plan()).is_err());
    for provider in [
        "claude-code",
        "antigravity",
        "codex-deepseek",
        "local",
        "",
        "Codex",
        "other",
    ] {
        let mut request = registration(&local());
        request.provider = provider.into();
        assert!(local().facts(&request, &plan()).is_err());
        assert!(
            home.writer
                .claim(store, ID, provider, "key", json!({}), || unreachable!())
                .await
                .is_err()
        );
    }
    assert!(store.births().await.unwrap().is_empty());
    assert_eq!(
        ledger.read(crate::ledger_format::required_reader).unwrap(),
        None
    );
    home.end().await;
}

#[tokio::test]
async fn a_creation_key_survives_before_registration_and_cannot_change_either_id_or_prompt() {
    let home = Home::new().await;
    let store = &home.desk.store;
    let (kind, plan) = (local(), plan());
    let lost = faults::failing_at("after the birth key", home.claim(store, &kind, &plan)).await;
    assert!(lost.is_err());
    assert!(store.births().await.unwrap().is_empty());
    let mut changed = plan.clone();
    changed.prompt.as_mut().unwrap().text = "other".into();
    assert!(home.claim(store, &kind, &changed).await.is_err());
    let key = kind.key().unwrap();
    let request = kind
        .request(&registration(&kind), Some("only once"))
        .unwrap();
    for (id, op) in [("other", key.as_str()), (ID, "other")] {
        assert!(
            home.writer
                .claim(store, id, "codex", op, request.clone(), || unreachable!())
                .await
                .is_err()
        );
    }
    let lost = faults::failing_at(
        "before pinning the birth plan",
        home.claim(store, &kind, &plan),
    )
    .await;
    assert!(lost.is_err());
    assert!(store.births().await.unwrap().contains_key(ID));
    home.recover().await;
    assert!(store.births().await.unwrap().is_empty());
    let (a, b) = tokio::join!(
        home.claim(store, &kind, &plan),
        home.claim(store, &kind, &plan)
    );
    assert_eq!(
        [a, b]
            .into_iter()
            .filter(|v| matches!(v, Ok(Claim::Register(_))))
            .count(),
        1
    );
    home.recover().await;
    assert!(store.births().await.unwrap().is_empty());
    home.register(&kind, &plan).await;
    home.recover().await;
    let state = home.desk.state_of(ID);
    assert!(state.queue.is_empty());
    assert_eq!(state.drafts.len(), 1);
    home.end().await;
}

#[tokio::test]
async fn crash_before_or_after_the_actor_decision_never_adds_a_second_prompt() {
    for point in [
        "before the birth commit",
        "after the birth commit",
        "after the birth mark",
    ] {
        let home = Home::new().await;
        let (kind, plan) = (local(), plan());
        home.register(&kind, &plan).await;
        let lost = faults::failing_at(point, home.begin(&plan)).await;
        assert!(lost.is_err());
        home.recover().await;
        let store = &home.desk.store;
        assert!(matches!(
            home.claim(store, &kind, &plan).await.unwrap(),
            Claim::Existing
        ));
        let committed: bool = home
            .desk
            .host
            .ledger()
            .read(|db| {
                Ok(db.query_row(
                    "SELECT committed FROM core_birth_keys WHERE session_id=?",
                    [ID],
                    |row| row.get(0),
                )?)
            })
            .unwrap();
        assert!(committed);
        let state = home.desk.state_of(ID);
        assert_eq!(state.queue.len() + state.drafts.len(), 1);
        assert_eq!(state.queue.is_empty(), point == "before the birth commit");
        assert!(store.births().await.unwrap().is_empty());
        home.end().await;
    }
}

#[tokio::test]
async fn older_main_store_and_a_return_cannot_reissue_a_system_birth() {
    for point in [
        "after the session export",
        "after the return mark",
        "after the return commit",
    ] {
        let home = Home::new().await;
        let (kind, plan) = (
            Kind::System {
                operation: "task".into(),
            },
            plan(),
        );
        let desk = &home.desk;
        let copy = tempfile::tempdir().unwrap();
        let sql = format!(
            "VACUUM INTO '{}'",
            copy.path().join("main.sqlite").display()
        );
        desk.store.execute_for_test(&sql).await.unwrap();
        let old = crate::server::principal::tests::store(copy.path()).await;
        home.register(&kind, &plan).await;
        home.begin(&plan).await.unwrap();
        assert!(home.claim(&old, &kind, &plan).await.is_err());
        let moves = desk.moves();
        let result = faults::failing_at(point, moves.to_hub(ID)).await;
        if point != "after the return commit" {
            assert!(result.is_err());
            assert_eq!(desk.state_of(ID).queue.len(), 1);
            moves.to_hub(ID).await.unwrap();
        } else {
            result.unwrap();
        }
        assert_eq!(desk.main_of(ID).await.queue().unwrap().len(), 1);
        assert!(matches!(
            home.claim(&desk.store, &kind, &plan).await.unwrap(),
            Claim::Existing
        ));
        assert!(home.claim(&old, &kind, &plan).await.is_err());
        home.end().await;
    }
}

#[tokio::test]
async fn only_the_matching_child_work_can_accompany_a_birth_and_it_owns_the_prompt() {
    for kind in [
        Kind::Call { call: "c".into() },
        Kind::Workflow {
            workflow: "w".into(),
            agent: "a".into(),
        },
    ] {
        let home = Home::new().await;
        let desk = &home.desk;
        let mut plan = plan();
        assert!(home.claim(&desk.store, &kind, &plan).await.is_err());
        plan.prompt = None;
        let call = matches!(kind, Kind::Call { .. });
        if call {
            desk.store.execute_for_test(
                "INSERT INTO managed_agent_calls(call_id,parent_session_id,request_id,request_document,
                 child_session_id,state,revision,document,document_sha256)
                 VALUES('c','sess-1','request','{}','child','running',1,'{}','sha')"
            ).await.unwrap();
        } else {
            desk.store.execute_for_test(
                "INSERT INTO workflows(workflow_id,run_incarnation,parent_session_id,owner_user_id,
                 runtime_machine_id,target_machine_id,operation_id,args_hash,description,cwd,state,
                 cleanup_state,deadline_ms,created_at_ms,updated_at_ms)
                 VALUES('w','i','sess-1','o','local','local','op','h','d','/tmp','running',
                 'unconfirmed',2,1,1)"
            ).await.unwrap();
            desk.store
                .execute_for_test(
                    "INSERT INTO workflow_agents(agent_id,workflow_id,parent_session_id,session_id,
                owner_user_id,runtime_machine_id,target_machine_id,create_rpc_id,type_name,
                workspace_mode,workspace_path,model,state,cleanup_state,created_at_ms,updated_at_ms)
                VALUES('a','w','sess-1','child','o','local','local','r','t','share','/tmp','m',
                'running','unconfirmed',1,1)",
                )
                .await
                .unwrap();
            desk.setting_of(
                ID,
                keys::SESSION_WORKFLOW_AGENT_IDENTITY_PREFIX,
                &json!({"workflow_id":"w","agent_id":"a"}),
            )
            .await;
        }
        home.register(&kind, &plan).await;
        home.recover().await;
        let state = desk.state_of(ID);
        assert_eq!(state.identity.managed, call);
        assert!(state.queue.is_empty() && state.drafts.is_empty());
        assert!(matches!(
            home.claim(&desk.store, &kind, &plan).await.unwrap(),
            Claim::Existing
        ));
        home.end().await;
    }
}

#[tokio::test]
async fn an_experiment_requires_its_registered_assignment_and_never_redraws() {
    let home = Home::new().await;
    let store = &home.desk.store;
    use crate::store::experiments::{
        DebugPinRequest, EndpointReadiness, ExperimentActorKind, ExperimentPolicyFloors,
        SessionEnrollmentInput,
    };
    store
        .execute_for_test(
            "INSERT INTO users(id,username,password_algo,password_hash)
        VALUES('o','tester','test','test')",
        )
        .await
        .unwrap();
    let spec = crate::server::experiments_api::tests::sample_tool_spec("birth-test");
    let exp = store
        .create_experiment(
            "o",
            &spec,
            ExperimentPolicyFloors::default(),
            ExperimentActorKind::Cli,
            None,
            "{}",
            None,
            "fixture",
        )
        .await
        .unwrap();
    let kind = Kind::Experiment {
        operation: "debug".into(),
        experiment: exp.id.clone(),
        arm: "control".into(),
    };
    let plan = plan();
    assert!(matches!(
        home.claim(store, &kind, &plan).await.unwrap(),
        Claim::Register(_)
    ));
    home.desk.hub.await_birth(ID, REASON);
    let mut meta = Hub::prepare_session(registration(&kind));
    meta.status = Status::Running;
    let mut input = SessionEnrollmentInput {
        enabled: true,
        debug_pin: Some(DebugPinRequest {
            experiment_id: exp.id,
            arm_id: "control".into(),
        }),
        ..Default::default()
    };
    // A failed enrollment must roll back the session too.
    assert!(
        store
            .insert_session_with_enrollment(&meta, Some(&input))
            .await
            .is_err()
    );
    assert!(store.stored_session(ID).await.unwrap().is_none());
    input.endpoint_readiness.insert(
        crate::server::experiments_api::tests::CONTROL_ENDPOINT.into(),
        EndpointReadiness::ready(),
    );
    let before = store
        .insert_session_with_enrollment(&meta, Some(&input))
        .await
        .unwrap();
    assert_eq!(before.len(), 1);
    assert!(home.desk.hub.project_persisted_session(meta));
    let error = faults::failing_at("read birth assignments", home.begin(&plan))
        .await
        .unwrap_err();
    assert!(!error.is::<Stays>(), "{error:#}");
    home.begin(&plan).await.unwrap();
    assert!(matches!(
        home.claim(store, &kind, &plan).await.unwrap(),
        Claim::Existing
    ));
    home.desk.moves().to_hub(ID).await.unwrap();
    assert_eq!(
        before,
        store.list_session_experiment_assignments(ID).await.unwrap()
    );
    home.end().await;
}

#[tokio::test]
async fn a_different_key_cannot_finish_the_mark_after_an_actor_commit() {
    let home = Home::new().await;
    let plan = plan();
    home.register(&local(), &plan).await;
    let lost = faults::failing_at("after the birth commit", home.begin(&plan)).await;
    assert!(lost.is_err());
    let store = &home.desk.store;
    store.execute_for_test(
        "UPDATE session_births SET plan=json_set(plan,'$.operation','other') WHERE session_id='child'"
    ).await.unwrap();
    assert!(home.begin(&plan).await.is_err());
    assert!(store.births().await.unwrap().contains_key(ID));
    assert_eq!(home.desk.state_of(ID).queue.len(), 1);
    home.end().await;
}

#[tokio::test]
async fn retry_resolves_new_defaults_after_a_lost_reservation_or_discarded_plan() {
    for discarded in [false, true] {
        let home = Home::new().await;
        let store = &home.desk.store;
        let (kind, original) = (local(), plan());
        let first = home.claim(store, &kind, &original);
        if discarded {
            assert!(matches!(first.await.unwrap(), Claim::Register(_)));
            home.recover().await;
        } else {
            assert!(
                faults::failing_at("after the birth key", first)
                    .await
                    .is_err()
            );
        }
        assert!(store.births().await.unwrap().is_empty());
        let mut updated = registration(&kind);
        updated.provider_generation_digest = "later".into();
        let mut next = original.clone();
        next.preferences = json!({"model":"later"});
        let Claim::Register(pinned) = home
            .with_registration(store, &kind, &updated, &next)
            .await
            .unwrap()
        else {
            panic!("the retry must own registration");
        };
        assert_eq!(pinned.preferences, next.preferences);
        let (facts, _) = store
            .birth_facts(home.desk.host.ledger(), ID, &pinned)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(facts["generation"], "later");
        home.desk.hub.await_birth(ID, REASON);
        let mut meta = Hub::prepare_session(updated);
        meta.status = Status::Running;
        store.insert_session(&meta).await.unwrap();
        assert!(home.desk.hub.project_persisted_session(meta));
        home.begin(&pinned).await.unwrap();
        assert!(matches!(
            home.claim(store, &kind, &original).await.unwrap(),
            Claim::Existing
        ));
        assert_eq!(home.desk.state_of(ID).queue.len(), 1);
        home.end().await;
    }
}

#[tokio::test]
async fn a_retry_keeps_the_first_plan_across_plugin_and_default_changes() {
    let home = Home::new().await;
    let (kind, original) = (local(), plan());
    let store = &home.desk.store;
    home.register(&kind, &original).await;
    let mut updated = registration(&kind);
    updated.provider_generation_digest = "later".into();
    let mut defaults = original.clone();
    defaults.preferences = json!({"model":"later"});
    let retry = || home.with_registration(store, &kind, &updated, &defaults);
    assert!(matches!(retry().await.unwrap(), Claim::Open));
    home.begin(&original).await.unwrap();
    assert!(matches!(retry().await.unwrap(), Claim::Existing));
    defaults.prompt.as_mut().unwrap().text = "other".into();
    assert!(
        home.with_registration(store, &kind, &updated, &defaults)
            .await
            .is_err()
    );
    assert_eq!(home.desk.state_of(ID).queue.len(), 1);
    home.end().await;
}

#[tokio::test]
async fn failed_work_read_is_retryable_but_unrelated_work_stays_held() {
    let home = Home::new().await;
    let kind = Kind::Call {
        call: "expected".into(),
    };
    let mut plan = plan();
    plan.prompt = None;
    home.register(&kind, &plan).await;
    let error = faults::failing_at("read birth work", home.begin(&plan))
        .await
        .unwrap_err();
    assert!(!error.is::<Stays>(), "{error:#}");
    let mismatch = home.begin(&plan).await.unwrap_err();
    assert!(mismatch.is::<Stays>(), "{mismatch:#}");
    home.end().await;
}

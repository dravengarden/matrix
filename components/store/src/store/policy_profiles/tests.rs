mod local_named;
use super::{snapshot::*, *};
fn policy(bits: u32) -> EffectivePolicy {
    let set: Names = (0..5)
        .filter(|i| bits & (1 << i) != 0)
        .map(|i| i.to_string())
        .collect();
    EffectivePolicy {
        actions: Some(set.clone()),
        tools: Some(set.clone()),
        methods: Some(set.clone()),
        targets: Some(set.clone()),
        call_eligibility: Some(set.clone()),
        placements: Some(set.clone()),
        sources: Some(set),
        spend_micros: Some(u64::from(bits)),
        concurrency: Some(bits),
        delegation: Some(bits),
        sandboxes: Some(if bits > 16 {
            [Sandbox::ReadOnly, Sandbox::WorkspaceWrite].into()
        } else {
            [Sandbox::ReadOnly].into()
        }),
        ..Default::default()
    }
}
fn floors() -> Vec<Floor> {
    REQUIRED
        .iter()
        .copied()
        .chain([
            Input::Route,
            Input::Parent,
            Input::Trigger,
            Input::Profile,
            Input::Call,
            Input::Caller,
            Input::Session,
            Input::Frozen,
        ])
        .map(|kind| Floor {
            kind,
            id: "a".into(),
            revision: 1,
            policy: EffectivePolicy::default(),
        })
        .collect()
}
#[test]
fn every_input_narrows() {
    let mut inputs = floors();
    for index in 0..inputs.len() {
        for bits in 0..32 {
            for mask in 0..32 {
                inputs[index].policy = policy(bits);
                let before = EffectivePolicy::resolve(&inputs).unwrap();
                let mut subset = policy(bits & mask);
                subset.approvals.insert("review".into());
                subset.denials.insert("4".into());
                inputs[index].policy = subset;
                let after = EffectivePolicy::resolve(&inputs).unwrap();
                let mut expected = after.clone();
                expected.restrict(&before);
                assert_eq!(expected, after);
                assert!(after.approvals.contains("review"));
                assert!(!after.actions.unwrap().contains("4"));
            }
        }
        inputs[index].policy = EffectivePolicy::default();
    }
}
#[test]
fn empty_conflict_and_rollback() {
    let mut inputs = floors();
    assert_eq!(
        EffectivePolicy::resolve(&inputs[1..]),
        Err(Refusal::MissingFloor)
    );
    inputs[0].policy = policy(0);
    let empty = EffectivePolicy::resolve(&inputs).unwrap();
    assert_eq!(empty.sources, Some(Names::new()));
    assert!(empty.rollback_parity(&empty).is_ok());
    assert!(empty.rollback_parity(&EffectivePolicy::default()).is_err());
    inputs[1].policy.sandboxes = Some([Sandbox::Unrestricted].into());
    assert_eq!(
        EffectivePolicy::resolve(&inputs),
        Err(Refusal::SandboxConflict)
    );
    inputs[1].policy = EffectivePolicy::default();
    inputs
        .iter_mut()
        .find(|f| f.kind == Input::Caller)
        .unwrap()
        .policy = policy(1);
    assert_eq!(EffectivePolicy::resolve(&inputs), Err(Refusal::Escalation));
}
#[test]
fn canonical_snapshot_checks_scope_and_maximum() {
    let mut inputs = floors();
    inputs[0].policy = policy(7);
    let mut scope = Scope {
        owner: "root".into(),
        session: "s".into(),
        incarnation: 100,
        agent_no: 1,
        agent: "agent".into(),
        revision: 1,
        placement: "0".into(),
    };
    let snapshot = Snapshot::admit(scope.clone(), BTreeSet::new(), inputs.clone()).unwrap();
    inputs.reverse();
    inputs.push(inputs[0].clone());
    let again = Snapshot::admit(scope.clone(), BTreeSet::new(), inputs).unwrap();
    let (digest, json) = snapshot.encode().unwrap();
    assert_eq!(again.encode().unwrap(), (digest.clone(), json.clone()));
    assert_eq!(Snapshot::verify(&scope, &digest, &json).unwrap(), snapshot);
    assert!(Snapshot::verify(&scope, &digest, &format!("{json} ")).is_err());
    scope.incarnation += 1;
    assert!(Snapshot::verify(&scope, &digest, &json).is_err());
    assert_eq!(snapshot.enforce(floors()).unwrap(), snapshot.maximum);
}

async fn projection_inputs(
    db: &crate::store::Store,
) -> anyhow::Result<(
    crate::model::SessionMeta,
    crate::store::reader_floor::AgentRevision,
    String,
    Vec<Floor>,
)> {
    use crate::store::{fixtures::session, reader_floor::AgentRevision};
    db.execute_for_test("INSERT INTO users(id,username,password_algo,password_hash) VALUES ('root','policy-fixture','fixture','fixture')").await?;
    let mut meta = session("policy-session");
    meta.owner_user_id = Some("root".into());
    let d: AgentRevision = serde_json::from_value(serde_json::json!({
    "runtime":"codex","backend_id":"codex.openai","account_id":meta.provider_account_id.as_str(),"model":"m","effort":"low",
    "override_policy":{},"placement":{},"tools":[],"mcp_bindings":[],"skills":[],"budgets":{},"concurrency":1,"roles":[],"unattended_eligible":false
    }))?;
    let agent = db.create_agent("root", "Test", &d, None).await?;
    db.index_agent_resources().await?;
    let cards = db.profile_cards("root").await?;
    assert_eq!(cards.len(), 1);
    assert!(db.profile_cards("other").await?.is_empty());
    let card = &cards[0];
    let registry::Resource::Profile(policy) = &card.resource else {
        unreachable!()
    };
    assert!(policy.permits_tool("skills.list"));
    let mut inputs = floors();
    inputs.retain(|floor| floor.kind != Input::Profile);
    inputs.push(Floor {
        kind: Input::Profile,
        id: card.id.clone(),
        revision: 1,
        policy: policy.clone(),
    });
    Ok((meta, d, agent, inputs))
}

#[tokio::test]
async fn sqlite_reserve_session_policy_serializes_concurrent_writers() -> anyhow::Result<()> {
    use crate::store::{Store, fixtures::SqliteWriteLatch};
    use tokio::time::{Duration, timeout};
    let dir = tempfile::tempdir()?;
    let url = format!(
        "sqlite://{}?mode=rwc",
        dir.path().join("policy.sqlite").display()
    );
    let db = Store::connect(&url, dir.path().join("artifacts")).await?;
    db.migrate().await?;
    let (_, _, agent, inputs) = projection_inputs(&db).await?;
    let latch = SqliteWriteLatch::new("policy_profiles::policy_bundle");
    let first = latch.scope(db.reserve_session_policy("first", "root", &agent, 1, &inputs));
    let second = async {
        timeout(Duration::from_secs(5), latch.reached())
            .await
            .expect("reservation must begin immediate");
        let writer = db.reserve_session_policy("second", "root", &agent, 1, &inputs);
        tokio::pin!(writer);
        assert!(
            timeout(Duration::from_millis(50), &mut writer)
                .await
                .is_err()
        );
        latch.release();
        writer.await
    };
    tokio::try_join!(first, second)?;
    for id in ["first", "second"] {
        db.registration_intent(id, "root").await?;
    }
    Ok(())
}

async fn projection_contract(url: &str) -> anyhow::Result<()> {
    use crate::store::Store;
    let dir = tempfile::tempdir()?;
    let db = Store::connect(url, dir.path().join("artifacts")).await?;
    db.migrate().await?;
    let (meta, d, agent, inputs) = projection_inputs(&db).await?;
    db.reserve_head_policy(&meta.id, "root", &agent, 1, &inputs)
        .await?;
    assert!(db.frozen_policy(&meta.id).await.is_err());
    abandoned_registration(&db, &meta.id, &agent, &inputs).await?;
    db.reserve_session_policy(&meta.id, "root", &agent, 1, &inputs)
        .await?;
    let mut conflict = inputs.clone();
    conflict[0].revision += 1;
    assert!(
        db.reserve_session_policy(&meta.id, "root", &agent, 1, &conflict)
            .await
            .is_err()
    );
    db.insert_session(&meta).await?;
    check_creation_recovery(&db, &meta.id, &agent).await?;
    check_local_creation(&db, &d).await?;
    let frozen = db.frozen_policy(&meta.id).await?.unwrap();
    db.revise_agent("root", &agent, 1, "Next", &d, false)
        .await?;
    assert!(
        db.revise_agent("root", &agent, 1, "Stale", &d, false)
            .await
            .is_err()
    );
    reject_superseded(&db, &agent, &inputs).await;
    assert_eq!(db.profile_cards("root").await?[0].revision, 2);
    assert_eq!(db.frozen_policy(&meta.id).await?.unwrap(), frozen);
    check_adoption(&db, &agent, &d).await?;
    switch_and_reactivate(&db, &frozen).await?;
    multiple_profiles(&db, d.clone()).await?;
    additions(&db, d.clone()).await?;
    shared_narrowing(&db, d.clone()).await?;
    private_and_mcp(&db, d).await?;
    if url.starts_with("postgres") {
        // Copy after one of two consumers moved to the new head. Recovery
        // must reproduce canonical bytes even though a newer profile exists.
        let artifacts = dir.path().join("artifacts");
        let target_url = format!(
            "sqlite://{}",
            dir.path().join("projection.sqlite").display()
        );
        let report = Box::pin(crate::store::postgres_to_sqlite(
            url,
            &target_url,
            artifacts.clone(),
        ))
        .await?;
        assert_eq!(serde_json::to_value(report)?["integrity_check"], "ok");
        let target = Store::connect(&target_url, artifacts).await?;
        target.migrate().await?;
        assert_eq!(
            target.profile_cards("root").await?,
            db.profile_cards("root").await?
        );
        assert_eq!(
            target.frozen_policy(&meta.id).await?.unwrap().encode()?,
            frozen.encode()?
        );
        target.close_for_test().await;
    }
    db.reconcile_session_agents().await?;
    db.execute_for_test(
        "UPDATE session_agents SET policy_digest='corrupt' WHERE session_id='policy-session'",
    )
    .await?;
    assert!(db.reconcile_session_agents().await.is_err());
    db.execute_for_test("DELETE FROM session_agents WHERE session_id='policy-session'")
        .await?;
    assert!(db.reconcile_session_agents().await.is_err());
    assert!(db.frozen_policy(&meta.id).await.is_err());
    Ok(())
}
#[tokio::test]
async fn sqlite_projection_contract() -> anyhow::Result<()> {
    projection_contract("sqlite::memory:").await
}
#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture; just test-postgres"]
async fn postgres_projection_contract() -> anyhow::Result<()> {
    projection_contract(&std::env::var("COWBOY_TEST_POSTGRES_URL")?).await
}

async fn check_adoption(
    db: &crate::store::Store,
    agent: &str,
    d: &crate::store::reader_floor::AgentRevision,
) -> anyhow::Result<()> {
    use registry::{Resource, Selection};
    let other = db.create_agent("root", "Other", d, None).await?;
    let profile = Resource::Profile(db.pinned_profiles("root", agent, 2).await?.remove(0).policy);
    let (id, revision) = db
        .append_resource_revision("root", &profile, None, false)
        .await?;
    let set = [Selection {
        id: id.clone(),
        revision,
        constraints: None,
    }];
    assert!(db.adopt_resources("root", agent, 2, &[]).await.is_err());
    assert!(db.adopt_resources("other", agent, 2, &set).await.is_err());
    db.adopt_resources("root", agent, 2, &set).await?;
    db.adopt_resources("root", &other, 1, &set).await?;
    assert_eq!(db.profile_cards("root").await?[0].affected_agents.len(), 2);
    let restrictions = Resource::Profile(policy(0));
    let (_, next) = db
        .append_resource_revision("root", &restrictions, Some((&id, 1)), false)
        .await?;
    assert!(
        db.append_resource_revision("root", &profile, Some((&id, 1)), false)
            .await
            .is_err()
    );
    assert!(db.adopt_resources("root", agent, 3, &set).await.is_err());
    let new = [Selection {
        id: id.clone(),
        revision: next,
        constraints: None,
    }];
    assert!(db.adopt_resources("root", agent, 3, &new).await.is_err());
    assert_eq!(db.pinned_profiles("root", agent, 3).await?[0].revision, 1);
    assert_eq!(db.pinned_profiles("root", &other, 2).await?[0].revision, 1);
    db.append_resource_revision("root", &profile, Some((&id, next)), true)
        .await?;
    assert!(
        db.adopt_resources(
            "root",
            agent,
            3,
            &[Selection {
                id,
                revision: next + 1,
                constraints: None
            }]
        )
        .await
        .is_err()
    );
    Ok(())
}

#[test]
fn skill_requirements_and_mcp_selections_do_not_grant_access() {
    use crate::store::{
        mcp_servers::{Placement, Server, Transport},
        skills::Skill,
    };
    let skill = Skill {
        catalog_id: "review".into(),
        summary: String::new(),
        triggers: Names::new(),
        runtimes: ["codex".into()].into(),
        agents: Some(["agent".into()].into()),
        requires: ["review".into()].into(),
    };
    let mut capabilities = EffectivePolicy::default();
    assert!(skill.compatible("codex", "agent", &capabilities));
    capabilities.denials = skill.requires.clone();
    assert!(!skill.compatible("codex", "agent", &capabilities));
    capabilities.denials.clear();
    capabilities.tools = Some(skill.requires.clone());
    assert!(skill.compatible("codex", "agent", &capabilities));
    assert!(!skill.compatible(
        "codex",
        "agent",
        &EffectivePolicy {
            tools: Some(Names::new()),
            ..Default::default()
        }
    ));
    assert!(!skill.compatible("codex", "other", &capabilities));
    assert!(!skill.compatible("other", "agent", &capabilities));
    let mut selected = Server {
        name: "reports".into(),
        transport: Transport::Stdio,
        placement: Placement::Workspace,
        tools: ["list".into()].into(),
        sources: Names::new(),
    };
    let signed = selected.clone();
    let allowed = selected.admission(&signed, true, true).unwrap();
    assert_eq!(allowed.sources, Some(Names::new()));
    assert!(selected.admission(&signed, false, true).is_none());
    assert!(selected.admission(&signed, true, false).is_none());
    selected.sources.insert("private".into());
    assert!(selected.admission(&signed, true, true).is_none());
    selected.transport = Transport::Http;
    assert!(!selected.supported());
    selected.placement = Placement::AuthorizedEndpoint;
    assert!(selected.supported());
}

#[test]
fn binding_epoch_and_empty_source_denial_survive_snapshot_round_trip() {
    let mut inputs = floors();
    inputs[0].policy.tools = Some(["list".into()].into());
    inputs[0].policy.sources = Some(Names::new());
    let scope = Scope {
        owner: "root".into(),
        session: "s".into(),
        incarnation: 100,
        agent_no: 1,
        agent: "agent".into(),
        revision: 1,
        placement: "hawk".into(),
    };
    let epoch = "a".repeat(32);
    let mut binding:crate::mcp_binding::Binding=serde_json::from_value(serde_json::json!({"name":"reports","server":{"plugin_id":"suger","generation_digest":format!("sha256:{}", "a".repeat(64))},"tools":["list"]})).unwrap();
    inputs.push(Floor::signed(epoch.clone(), vec![binding.clone()]).unwrap());
    let pin = Pin {
        id: "mcp-example".into(),
        revision: 2,
        epoch: Some(epoch.clone()),
    };
    let snapshot = Snapshot::admit(scope.clone(), [pin].into(), inputs).unwrap();
    let (digest, json) = snapshot.encode().unwrap();
    let restored = Snapshot::verify(&scope, &digest, &json).unwrap();
    assert_eq!(restored.signed_epoch(), Some(epoch.as_str()));
    assert!(restored.maximum.admits_binding(&binding, None));
    binding.sources.push("private".into());
    assert!(!restored.maximum.admits_binding(&binding, None));
    binding.sources.clear();
    binding.server.generation_digest = format!("sha256:{}", "b".repeat(64));
    assert!(!restored.maximum.admits_binding(&binding, None));
}

async fn shared_narrowing(
    db: &crate::store::Store,
    mut d: crate::store::reader_floor::AgentRevision,
) -> anyhow::Result<()> {
    d.concurrency = 3;
    let a = db.create_agent("root", "A", &d, None).await?;
    let b = db.create_agent("root", "B", &d, None).await?;
    let id = db.pinned_profiles("root", &a, 1).await?.remove(0).id;
    let selection = |revision| registry::Selection {
        id: id.clone(),
        revision,
        constraints: None,
    };
    db.adopt_profile("root", &b, 1, selection(1)).await?;
    let (left, right) = tokio::join!(
        db.narrow_profile("root", &id, 1, 2),
        db.narrow_profile("root", &id, 1, 2)
    );
    assert_ne!(left.is_ok(), right.is_ok());
    assert!(db.narrow_profile("root", &id, 2, 3).await.is_err());
    db.adopt_profile("root", &a, 1, selection(2)).await?;
    assert!(db.adopt_profile("root", &a, 1, selection(2)).await.is_err());
    assert_eq!(
        db.agent("root", &a).await?.unwrap().definition.concurrency,
        2
    );
    assert_eq!(
        db.agent("root", &b).await?.unwrap().definition.concurrency,
        3
    );
    assert_eq!(db.pinned_profiles("root", &b, 2).await?[0].revision, 1);
    Ok(())
}

#[test]
fn signed_sources_are_monotonic_per_server_and_generation() {
    let binding = |name: &str, bits: u8| {
        let sources: Vec<_> = (0..4)
            .filter(|i| bits & (1 << i) != 0)
            .map(|i| format!("source_{i}"))
            .collect();
        serde_json::from_value::<crate::mcp_binding::Binding>(serde_json::json!({
            "name":name,"server":{"plugin_id":"suger","generation_digest":format!("sha256:{}", "a".repeat(64))},
            "tools":["list"],"sources":sources
        })).unwrap()
    };
    for mask in 0..16 {
        for subset in 0..16 {
            let original = Floor::signed(
                "a".repeat(32),
                vec![binding("first", mask), binding("second", 15)],
            )
            .unwrap();
            let mut current = Floor::signed(
                "b".repeat(32),
                vec![binding("second", 15), binding("first", subset)],
            )
            .unwrap();
            current.kind = Input::Frozen;
            let mut rows = floors();
            rows.extend([original, current]);
            let result = EffectivePolicy::resolve(&rows).unwrap();
            assert!(result.admits_binding(&binding("first", mask & subset), None));
            assert!(result.admits_binding(&binding("second", 15), None));
            for i in 0..4 {
                assert_eq!(
                    result.admits_binding(&binding("first", 1 << i), None),
                    mask & subset & (1 << i) != 0
                );
            }
            rows.reverse();
            assert_eq!(EffectivePolicy::resolve(&rows).unwrap(), result);
        }
    }
}

async fn private_and_mcp(
    db: &crate::store::Store,
    mut d: crate::store::reader_floor::AgentRevision,
) -> anyhow::Result<()> {
    use crate::store::mcp_servers::{Placement, Server, Transport};
    use registry::{Resource, Selection};
    d.concurrency = 4;
    d.mcp_bindings = vec!["reports".into()];
    let id = db.create_agent("root", "Bound", &d, None).await?;
    let profile = db.pinned_profiles("root", &id, 1).await?.remove(0);
    assert_eq!(
        db.edit_private_profile("root", &profile.id, 1, &id, 1, 3)
            .await?,
        2
    );
    assert!(
        db.edit_private_profile("root", &profile.id, 1, &id, 1, 2)
            .await
            .is_err()
    );
    assert_eq!(
        db.agent_revision("root", &id, 1)
            .await?
            .unwrap()
            .concurrency,
        4
    );
    assert_eq!(
        db.agent_revision("root", &id, 2)
            .await?
            .unwrap()
            .concurrency,
        3
    );
    let server = Resource::Mcp(Server {
        name: "reports".into(),
        transport: Transport::Stdio,
        placement: Placement::Workspace,
        tools: ["list".into()].into(),
        sources: ["public".into()].into(),
    });
    let (server, revision) = db
        .append_resource_revision("root", &server, None, false)
        .await?;
    let pins = [
        Selection {
            id: profile.id,
            revision: 2,
            constraints: None,
        },
        Selection {
            id: server,
            revision,
            constraints: Some(EffectivePolicy {
                sources: Some(Names::new()),
                ..Default::default()
            }),
        },
    ];
    db.adopt_resources("root", &id, 2, &pins).await?;
    let mut wider = pins.clone();
    wider[1].constraints = None;
    assert!(db.adopt_resources("root", &id, 3, &wider).await.is_err());
    preserve_mcp_pin(db, &id, &pins[1]).await?;
    assert!(db.resource_heads("other").await?.is_empty());
    let mut rows = floors();
    rows.retain(|f| f.kind != Input::Profile);
    rows.extend(db.pinned_profiles("root", &id, 3).await?);
    let mut meta = crate::store::fixtures::session("bound-session");
    meta.owner_user_id = Some("root".into());
    assert!(
        db.reserve_session_policy(&meta.id, "root", &id, 3, &rows)
            .await
            .is_err()
    );
    let mut signed: crate::mcp_binding::Binding = serde_json::from_value(
        serde_json::json!({"name":"reports","server":{"plugin_id":"suger","generation_digest":format!("sha256:{}", "a".repeat(64))},"tools":["list","write"],"sources":["public","other"]}),
    )?;
    let epoch = "a".repeat(32);
    rows.push(Floor::signed(epoch.clone(), vec![signed.clone()]).unwrap());
    db.reserve_session_policy(&meta.id, "root", &id, 3, &rows)
        .await?;
    db.insert_session(&meta).await?;
    let frozen = db.frozen_policy(&meta.id).await?.unwrap();
    assert_eq!(frozen.signed_epoch(), Some(epoch.as_str()));
    assert!(!frozen.maximum.admits_binding(&signed, None));
    signed.tools.truncate(1);
    assert!(!frozen.maximum.admits_binding(&signed, None));
    signed.sources.clear();
    assert!(frozen.maximum.admits_binding(&signed, None));
    Ok(())
}

#[test]
fn predecessor_without_source_denials_cannot_admit_the_shadow() {
    let mut rows = floors();
    rows.iter_mut()
        .find(|f| f.kind == Input::Profile)
        .unwrap()
        .policy
        .sources = Some(Names::new());
    assert_eq!(
        EffectivePolicy::resolve_shadowed(&rows),
        Err(Refusal::RollbackMismatch)
    );
    rows.iter_mut()
        .find(|f| f.kind == Input::Agent)
        .unwrap()
        .policy
        .sources = Some(Names::new());
    assert_eq!(
        EffectivePolicy::resolve_shadowed(&rows).unwrap().sources,
        Some(Names::new())
    );
}

async fn multiple_profiles(
    db: &crate::store::Store,
    mut d: crate::store::reader_floor::AgentRevision,
) -> anyhow::Result<()> {
    use registry::{Resource, Selection};
    d.concurrency = 5;
    let id = db.create_agent("root", "Multiple", &d, None).await?;
    let pins = db.pinned_profiles("root", &id, 1).await?;
    let resource = Resource::Profile(pins[0].policy.clone());
    let (second, revision) = db
        .append_resource_revision("root", &resource, None, false)
        .await?;
    let original = Selection {
        id: pins[0].id.clone(),
        revision: 1,
        constraints: None,
    };
    let mut moved = Selection {
        id: second,
        revision,
        constraints: None,
    };
    db.adopt_resources("root", &id, 1, &[original.clone(), moved.clone()])
        .await?;
    db.narrow_profile("root", &original.id, 1, 2).await?;
    moved.revision = db.narrow_profile("root", &moved.id, 1, 4).await?;
    db.adopt_profile("root", &id, 2, moved.clone()).await?;
    let next = db.agent_resources("root", &id, 3).await?;
    assert_eq!(next.len(), 2);
    assert!(next.iter().any(|b| b.selection == original));
    assert!(next.iter().any(|b| b.selection == moved));
    assert!(db.adopt_profile("root", &id, 2, moved).await.is_err());
    Ok(())
}

async fn switch_and_reactivate(
    db: &crate::store::Store,
    original: &Snapshot,
) -> anyhow::Result<()> {
    use crate::session_agent_key::SessionAgentKey;
    use crate::store::session_agents::advance::{AgentRef, ExitProof, Target};
    let scope = original.scope();
    let account = db
        .agent_revision(&scope.owner, &scope.agent, scope.revision)
        .await?
        .unwrap()
        .account_id;
    let identity = |agent_no| AgentRef {
        agent_no,
        provider: "codex".into(),
        provider_account_id: account.clone(),
    };
    let selected = std::sync::atomic::AtomicBool::new(false);
    db.install_advance_policy(Box::new(move |active, to, prior| {
        // The original selector disappears after planning. Neither plan retry
        // nor commit may reselect it from the mutable Agent head.
        if prior.is_none() {
            assert!(!selected.swap(true, std::sync::atomic::Ordering::SeqCst));
        }
        Box::pin(async move {
            if let Some(retained) = prior {
                return Ok(retained);
            }
            let mut scope = active.scope().clone();
            scope.agent_no = i32::try_from(to.identity.agent_no)?;
            Snapshot::admit(scope, active.pins, active.inputs)
        })
    }));
    for (from, to, op) in [(1, 2, "switch"), (2, 1, "reactivate")] {
        let key = SessionAgentKey::new(&scope.session, from);
        let target = Target {
            identity: identity(to),
            version: "fixture".into(),
            digest: "fixture".into(),
            auth_generation: None,
            behavior: None,
            preferences: serde_json::json!({}),
            binding: None,
            native: None,
        };
        db.plan_agent_advance_target(&key, op, &identity(from), &target)
            .await?;
        db.plan_agent_advance_target(&key, op, &identity(from), &target)
            .await?;
        db.phase_agent_advance(&key, op, "planned", "stop_requested", None)
            .await?;
        db.phase_agent_advance(
            &key,
            op,
            "stop_requested",
            "machine_advanced",
            Some(&ExitProof {
                tree_exited: true,
                stops_settled: true,
                admission_released: true,
            }),
        )
        .await?;
        db.commit_agent_advance(&key, op, &target).await?;
        let snapshot = db.frozen_policy(&scope.session).await?.unwrap();
        assert_eq!(snapshot.scope().agent_no, i32::try_from(to)?);
        assert_eq!(snapshot.maximum, original.maximum);
    }
    assert_eq!(
        db.frozen_policy(&scope.session).await?.as_ref(),
        Some(original)
    );
    Ok(())
}

#[test]
fn policy_profiles_preview_uses_consumer_limits() {
    for (provider, limit, expected) in [("alpha", 2, 2), ("beta", 9, 4)] {
        let rows = [
            (Input::Global, provider, limit),
            (Input::Agent, "agent", 8),
            (Input::Profile, "first", 6),
            (Input::Profile, "second", 4),
        ]
        .map(|(kind, id, limit)| Floor {
            kind,
            id: id.into(),
            revision: 1,
            policy: EffectivePolicy {
                concurrency: Some(limit),
                ..Default::default()
            },
        });
        assert_eq!(EffectivePolicy::preview_concurrency(&rows), Ok(expected));
        assert_eq!(EffectivePolicy::resolve(&rows), Err(Refusal::MissingFloor));
        assert!(EffectivePolicy::preview_concurrency(&rows[1..]).is_err());
    }
}

async fn preserve_mcp_pin(
    db: &crate::store::Store,
    id: &str,
    pin: &registry::Selection,
) -> anyhow::Result<()> {
    let mut edited = db.agent_revision("root", id, 3).await?.unwrap();
    assert_eq!(edited.required_policy_schema, Some(1));
    edited.required_policy_schema = None;
    edited.mcp_bindings.insert(0, "another".into());
    db.revise_agent("root", id, 3, "Bound", &edited, false)
        .await?;
    assert!(
        db.agent_revision("root", id, 4)
            .await?
            .unwrap()
            .required_policy_schema
            == Some(1)
            && db
                .agent_resources("root", id, 4)
                .await?
                .iter()
                .any(|b| &b.selection == pin)
    );
    Ok(())
}

async fn abandoned_registration(
    db: &crate::store::Store,
    id: &str,
    agent: &str,
    inputs: &[Floor],
) -> anyhow::Result<()> {
    let reservation = db.registration_intent(id, "root").await?;
    assert!(db.registration_intent(id, "other").await.is_err());
    db.cancel_session_policy(&reservation).await?;
    db.cancel_session_policy(&reservation).await?;
    db.reconcile_session_agents().await?;
    db.load_restore_index().await?;
    let mut changed = inputs.to_vec();
    changed[0].revision += 1;
    db.reserve_session_policy(id, "root", agent, 1, &changed)
        .await?;
    db.cancel_session_policy(&reservation).await?;
    assert!(db.frozen_policy(id).await.is_err());
    db.reconcile_session_agents().await?;
    assert!(db.frozen_policy(id).await?.is_none());
    db.reserve_session_policy(id, "root", agent, 1, inputs)
        .await?;
    db.load_restore_index().await?;
    assert!(db.frozen_policy(id).await.is_err());
    db.cancel_session_policy(&reservation).await?;
    let mut meta = crate::store::fixtures::session(id);
    meta.owner_user_id = Some("root".into());
    assert!(reservation.bind(db.insert_session(&meta)).await.is_err());
    assert!(db.frozen_policy(id).await?.is_none());
    Ok(())
}

async fn additions(
    db: &crate::store::Store,
    mut d: crate::store::reader_floor::AgentRevision,
) -> anyhow::Result<()> {
    use crate::store::mcp_servers::{Placement, Server, Transport};
    use registry::{Resource, Selection};
    let id = db.create_agent("root", "Additions", &d, None).await?;
    let previous = db.agent_resources("root", &id, 1).await?;
    let mut set = vec![previous[0].selection.clone()];
    let server = Resource::Mcp(Server {
        name: "reports".into(),
        placement: Placement::Workspace,
        transport: Transport::Stdio,
        tools: ["list".into()].into(),
        sources: Names::new(),
    });
    for resource in [catalog::skill("review", &d.runtime), server] {
        let (id, revision) = db
            .append_resource_revision("root", &resource, None, false)
            .await?;
        set.push(Selection {
            id,
            revision,
            constraints: None,
        });
    }
    db.project_additions("root", &mut d, &previous, &set)
        .await?;
    assert_eq!(d.skills, ["review"]);
    assert_eq!(d.mcp_bindings, ["reports"]);
    let failure = db.adopt_resources("root", &id, 1, &set).await.unwrap_err();
    assert_eq!(failure.to_string(), "step_up_required");
    assert_eq!(db.agent("root", &id).await?.unwrap().current_revision, 1);
    let mut profile = set.remove(0);
    profile.constraints = Some(EffectivePolicy {
        tools: Some(Names::new()),
        ..Default::default()
    });
    db.adopt_resources("root", &id, 1, &[profile]).await?;
    assert_eq!(
        db.agent_revision("root", &id, 2)
            .await?
            .unwrap()
            .tool_ceiling(),
        Some(Names::new())
    );
    assert!(
        !db.pinned_profiles("root", &id, 2).await?[0]
            .policy
            .permits_tool("skills.list")
    );
    Ok(())
}

async fn reject_superseded(db: &crate::store::Store, agent: &str, inputs: &[Floor]) {
    let key = "session_context:stage-test";
    let saved = db.get_setting(key).await.unwrap().unwrap();
    assert!(
        !db.stage_context_at_head(
            key,
            Some(&saved),
            &serde_json::json!({"revision":2}),
            "root",
            agent,
            1
        )
        .await
        .unwrap()
    );
    assert_eq!(db.get_setting(key).await.unwrap(), Some(saved));
    assert!(db.registration_intent("superseded", "root").await.is_err());
    assert_eq!(
        db.reserve_head_policy("superseded", "root", agent, 1, inputs)
            .await
            .unwrap_err()
            .to_string(),
        "agent_conflict"
    );
}

async fn check_creation_recovery(
    db: &crate::store::Store,
    id: &str,
    agent: &str,
) -> anyhow::Result<()> {
    let claim = serde_json::json!({"owner":"root","session_id":id,"pending":true});
    db.claim_creation("lost", &claim).await?;
    let conflict = serde_json::json!({"status":409,"body":"finalize failed"});
    assert_eq!(
        db.resolve_creation(&claim, Some(conflict)).await?["status"],
        201
    );
    db.recover_creations().await?;
    let result = db.creation_receipt("lost").await?.unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(result["body"].as_str().unwrap())?["session_id"],
        id
    );
    let key = "session_context:stage-test";
    let context = serde_json::json!({"revision":1});
    assert!(
        db.stage_context_at_head(key, None, &context, "root", agent, 1)
            .await?
    );
    assert!(
        !db.stage_context_at_head(key, None, &context, "root", agent, 1)
            .await?
    );
    assert!(
        !db.stage_context_at_head(key, Some(&context), &context, "root", agent, 2)
            .await?
    );
    Ok(())
}

async fn check_local_creation(
    db: &crate::store::Store,
    d: &crate::store::reader_floor::AgentRevision,
) -> anyhow::Result<()> {
    let mut meta = crate::store::fixtures::session("local-policy-session");
    meta.owner_user_id = Some("local".into());
    let agent = db.create_agent("local", "Local", d, None).await?;
    db.index_agent_resources().await?;
    let mut inputs = floors();
    let card = db.profile_cards("local").await?.pop().unwrap();
    let registry::Resource::Profile(profile) = card.resource else {
        unreachable!()
    };
    inputs.retain(|f| f.kind != Input::Profile);
    inputs.push(Floor {
        kind: Input::Profile,
        id: card.id,
        revision: 1,
        policy: profile,
    });
    db.reserve_head_policy(&meta.id, "local", &agent, 1, &inputs)
        .await?;
    db.insert_session(&meta).await?;
    db.bind_session_agent("local", &meta.id, &agent, 1, &meta.provider)
        .await?;
    assert_eq!(
        db.frozen_policy(&meta.id).await?.unwrap().scope().owner,
        "local"
    );
    Ok(())
}

//! What reads or writes the catalog beside the changes of `sequence.rs`: the
//! profile of the defaults, the supply of models, the targets of bindings and
//! revisions staged for automations. Recorded with the SQL tables as the only
//! place. The texts name no database error, so both backends must answer them.
use super::{
    adoption::{OWNER, approved, definition},
    tests::{postgres, store},
    *,
};
use crate::store::{
    p10_management::{
        NewP10ProfileBinding, P10BindingTargetKind, P10ProfileKind, PutP10ManagementProfile,
        compute_profile_payload_digest,
    },
    portolan::defaults,
    supply::{
        Card, Choice, Evidence, Facet, Lineage, NewToolGrant, Pin, Protocol, Selector, Task,
        ToolGrantHoldRequest, ToolGrantTask,
    },
};

/// The database's own text differs between the two backends.
fn said<T: Debug>(result: Result<T>) -> String {
    match result {
        Err(error) if format!("{error:#}").contains("constraint") => "error constraint".into(),
        result => answer(result),
    }
}

/// To compare them line by line.
fn write(name: &str, text: &str) {
    if let Some(dir) = std::env::var_os("CATALOG_ANSWERS") {
        std::fs::write(std::path::Path::new(&dir).join(name), text).unwrap();
    }
}

fn check(name: &str, lines: &[String], expected: &str) {
    let text = lines.join("\n");
    write(name, &text);
    assert_eq!(
        crate::digest::hex_sha256(text.as_bytes()),
        expected,
        "{text}"
    );
}

const DEFAULTS: &str = "a54bcecbbd0f24a8acae510134deed678f1fb0cca3b4b5df0b305d8de033b5d3";
const STAGED: &str = "344e868249109f6367852b5a14bd88f5df5e3c6852a13a2a23a309e3bdcc1527";
const SUPPLY: &str = "3dd565a6c30b6d3f9b2927a278fccfb1da13731ba679bb166ce02027b3a42683";
const TARGETS: &str = "3b178b9bf7f7dbd9106148709cc9f8d42c25cc7580d981aac0ac8f1eeea11a71";

#[tokio::test]
async fn the_profile_of_the_defaults_is_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path(), true).await;
    check("defaults.txt", &defaults_profile(&store).await, DEFAULTS);
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL via just test-postgres"]
async fn postgres_the_profile_of_the_defaults_is_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let store = postgres(dir.path(), true).await;
    check("defaults.txt", &defaults_profile(&store).await, DEFAULTS);
}

#[tokio::test]
async fn revisions_staged_inside_a_replacement_are_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let store = short_id::seeded(7, store(dir.path(), true)).await;
    let lines = short_id::seeded(8, Box::pin(staged(&store))).await;
    check("staged.txt", &lines, STAGED);
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL via just test-postgres"]
async fn postgres_revisions_staged_inside_a_replacement_are_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let store = short_id::seeded(7, postgres(dir.path(), true)).await;
    let lines = short_id::seeded(8, Box::pin(staged(&store))).await;
    check("staged.txt", &lines, STAGED);
}

#[tokio::test]
async fn the_agents_that_supply_and_bindings_accept_are_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path(), true).await;
    supply_and_targets(&store).await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL via just test-postgres"]
async fn postgres_the_agents_that_supply_and_bindings_accept_are_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let store = postgres(dir.path(), true).await;
    supply_and_targets(&store).await;
}

async fn supply_and_targets(store: &Store) {
    let supply = short_id::seeded(9, Box::pin(supply(store))).await;
    let targets = short_id::seeded(10, Box::pin(targets(store))).await;
    write("targets.txt", &targets.join("\n"));
    check("supply.txt", &supply, SUPPLY);
    check("targets.txt", &targets, TARGETS);
}

/// Let the three settings of `codex` have this revision and these calls.
async fn settings(store: &Store, revision: i64, concurrent: u32) {
    let values = [
        json!({"memory":{"tools":true,"recall":false},"calls":{"enabled":true,"images":false,"self_images":false,"max_concurrent":concurrent}}),
        json!({}),
        json!({"max_per_turn":3}),
    ];
    for (key, value) in defaults::keys("codex").iter().zip(values) {
        let query = "INSERT INTO settings(key,value,revision) VALUES($1,$2,$3) \
             ON CONFLICT(key) DO UPDATE SET value=excluded.value,revision=excluded.revision";
        match &store.backend {
            StorageBackend::Postgres(db) => sql::query(query)
                .bind(key)
                .bind(value)
                .bind(revision)
                .execute(&db.pool)
                .await
                .map(drop),
            StorageBackend::Sqlite(db) => sql::query(query)
                .bind(key)
                .bind(value)
                .bind(revision)
                .execute(&db.pool)
                .await
                .map(drop),
        }
        .unwrap();
    }
}

/// Write the profile as a change of the defaults does, in its transaction.
async fn shadow(store: &Store) -> Result<()> {
    macro_rules! run {
        ($db:expr) => {{
            let mut tx = sql::begin(&$db.pool).await?;
            $db.shadow_defaults(&mut tx, OWNER, "codex").await?;
            sql::commit(tx).await?;
        }};
    }
    match &store.backend {
        StorageBackend::Postgres(db) => run!(db),
        StorageBackend::Sqlite(db) => run!(db),
    }
    Ok(())
}

/// The rows of the defaults, and what a check with either limit gets.
async fn floors_of(store: &Store) -> String {
    let query = "SELECT id||' '||CAST(revision AS TEXT)||' '||payload||' '||digest \
         FROM policy_profiles WHERE payload LIKE '%defaults%' ORDER BY revision";
    let rows: Vec<String> = match &store.backend {
        StorageBackend::Postgres(db) => sql::query_scalar(query).fetch_all(&db.pool).await,
        StorageBackend::Sqlite(db) => sql::query_scalar(query).fetch_all(&db.pool).await,
    }
    .unwrap();
    let mut line = format!("{rows:?}");
    for (owner, concurrency) in [(OWNER, 2), (OWNER, 4), (OWNERS[1], 2)] {
        let legacy = EffectivePolicy {
            concurrency: Some(concurrency),
            delegation: Some(3),
            denials: ["images", "memory_recall", "self_images"]
                .map(String::from)
                .into(),
            ..Default::default()
        };
        let floor = store.global_floor(owner, "codex", legacy).await;
        line += " ";
        line += &said(floor);
    }
    line
}

async fn defaults_profile(store: &Store) -> Vec<String> {
    let mut lines = vec![floors_of(store).await];
    for (what, revision, concurrent) in [
        ("first", 1, 2),
        ("again", 1, 2),
        ("newer", 3, 4),
        ("older", 2, 2),
        ("same revision, other text", 3, 2),
    ] {
        settings(store, revision, concurrent).await;
        let done = said(shadow(store).await);
        lines.push(format!("{what}: {done} {}", floors_of(store).await));
    }
    for (what, change) in [
        ("archived", "archived=TRUE"),
        (
            "other digest",
            "digest='0000000000000000000000000000000000000000000000000000000000000000'",
        ),
        ("damaged", "payload='{\"defaults\"'"),
    ] {
        settings(store, 3, 4).await;
        let damage = format!(
            "UPDATE policy_profiles SET {change} WHERE revision=2 AND payload LIKE '%defaults%'"
        );
        store.execute_for_test(&damage).await.unwrap();
        let done = said(shadow(store).await);
        lines.push(format!("{what}: {done} {}", floors_of(store).await));
    }
    lines
}

/// A replacement that brings the revisions its automations are staged with.
async fn staged(store: &Store) -> Vec<String> {
    let mut lines = Vec::new();
    let old = definition(0);
    let d = definition(1);
    let source = store.create_agent(OWNER, "Source", &old, None);
    let source = source.await.unwrap();
    let ready = store.create_agent(OWNER, "Generated", &d, Some("key-9"));
    let ready = ready.await.unwrap();
    let agent = store.agent(OWNER, &ready).await.unwrap().unwrap();
    let (slug, ..) = store.agent_identity(OWNER, &d).await.unwrap();
    let head = (ready, agent);
    let named = store.consolidate_agents(OWNER, &slug, &head, &[]).await;
    named.unwrap();
    // An agent with the same tools would only be a second name for it.
    let fresh = AgentRevision {
        tools: vec![],
        explicit_empty_tools: true,
        ..d.clone()
    };
    let free = store.proposed_slug(OWNER, None, &fresh).await.unwrap();

    let first = store.next_private_revision(OWNER, "agt-new").await.unwrap();
    let row = |number, tools: &[&str]| PrivateRevision {
        number,
        definition: AgentRevision {
            tools: tools.iter().map(ToString::to_string).collect(),
            ..d.clone()
        },
    };
    let ids = ["rev-one".to_owned(), "rev-two".to_owned()];
    for (operation, adopt, private) in [
        ("public number", false, vec![row(2, &[])]),
        ("same number", false, vec![row(first, &[]), row(first, &[])]),
        (
            "both",
            false,
            vec![row(first - 1, &["skills.list"]), row(first, &[])],
        ),
        ("adopted", true, vec![row(first, &["skills.load"])]),
    ] {
        let inputs = store.replacement_inputs(OWNER, &source, ACCOUNTS[1].2);
        let inputs = inputs.await.unwrap();
        let id = if adopt { &head.0 } else { "agt-new" };
        let replacement = Replacement {
            adopt,
            owner: OWNER,
            source: &source,
            id,
            name: if adopt { "Generated" } else { "New" },
            slug: if adopt { &slug } else { &free },
            operation,
            digest: operation,
            inputs: &inputs,
            selected: &Chosen::default(),
            definition: if adopt { &d } else { &fresh },
            private: &private,
            staged: &ids[..private.len()],
        };
        let work = store.replace_agent(replacement);
        let (result, _) = approved(Purpose::Agent, operation, usize::MAX, work).await;
        let result = said(result.map_err(anyhow::Error::msg));
        lines.push(format!("{operation}: {id} {result}"));
        lines.push(answer(store.agent(OWNER, id).await));
        lines.push(answer(store.next_private_revision(OWNER, id).await));
        for revision in [1, 2, first - 1, first] {
            lines.push(format!(
                "{revision} {} {} {}",
                answer(store.agent_revision(OWNER, id, revision).await),
                answer(store.agent_resources(OWNER, id, revision).await),
                answer(store.pinned_profiles(OWNER, id, revision).await),
            ));
        }
    }
    for row in store.portolan_history().await.unwrap() {
        lines.push(format!("audit {} {}", row.revision, row.projection));
    }
    lines
}

const POOL: &str = "44444444-4444-4444-8444-444444444444";
/// Agents of the Pi runtime, and one of Codex, in every state.
const AGENTS: [&str; 6] = ["head", "revised", "archived", "alias", "codex", "missing"];

async fn agents_for_supply(store: &Store) {
    let pi = AgentRevision {
        account_id: POOL.into(),
        ..draft("pi", "pi.openai_chat")
    };
    let codex = AgentRevision {
        account_id: POOL.into(),
        ..draft("codex", "codex.openai")
    };
    for (id, head, archived, alias, definition) in [
        ("head", 1, false, None, &pi),
        ("revised", 2, false, None, &pi),
        ("archived", 1, true, None, &pi),
        ("alias", 1, true, Some("head"), &pi),
        ("codex", 1, false, None, &codex),
    ] {
        let alias = alias.map_or("NULL".to_owned(), |id| format!("'{id}'"));
        let query = format!(
            "INSERT INTO agents(owner_user_id,id,name,current_revision,archived,alias_of) VALUES($1,$2,$2,{head},{archived},{alias})"
        );
        execute(store, &query, &[OWNER, id]).await.unwrap();
        let text = serde_json::to_string(definition).unwrap();
        for revision in 1..=head {
            let query = format!(
                "INSERT INTO agent_revisions(owner_user_id,agent_id,revision,schema_version,payload) VALUES($1,$2,{revision},1,$3)"
            );
            execute(store, &query, &[OWNER, id, &text]).await.unwrap();
        }
    }
    let accounts = json!([{"id":POOL,"provider_id":"matrix-pi","label":"pool","enabled":true,"portable_credentials":true}]);
    let registry = json!({"revision":1,"accounts":accounts,"defaults":{}});
    execute(
        store,
        "UPDATE provider_account_registries SET value=$2 WHERE owner_user_id=$1",
        &[OWNER, &registry.to_string()],
    )
    .await
    .unwrap();
    execute(
        store,
        "INSERT INTO account_metadata VALUES($1,$2,'maker','api_key','native','portable','ready',1,'matrix-pi',NULL,'allow')",
        &[OWNER, POOL],
    )
    .await
    .unwrap();
}

/// One provider and model with an offering for agents and one for a tool.
async fn offerings(store: &Store) -> [Pin; 2] {
    let provider = Card::Provider {
        provider_key: "maker".into(),
        label: "Maker".into(),
        descriptor_digest: "a".repeat(64),
        endpoint: "https://api.example.com".into(),
    };
    let provider = store.append_supply(OWNER, None, &provider).await.unwrap();
    let model = Card::Model {
        canonical_id: "model".into(),
        maker: "maker".into(),
        lineage: Lineage::Exact,
    };
    let model = store.append_supply(OWNER, None, &model).await.unwrap();
    let mut pins = Vec::new();
    for (task, protocol, proven) in [
        (Task::Agentic, Protocol::OpenaiChat, "chat"),
        (Task::Embed, Protocol::EmbeddingsV1, "embed"),
    ] {
        let card = Card::Offering {
            provider: provider.clone(),
            model: model.clone(),
            remote_id: "remote".into(),
            endpoint: "/v1".into(),
            protocol,
            task,
            data_policy: "standard".into(),
            context_window: 4096,
            pricing_revision: 1,
            capabilities: [(proven.to_owned(), Evidence::Verified)].into(),
            serving_hosts: Vec::new(),
        };
        pins.push(store.append_supply(OWNER, None, &card).await.unwrap());
    }
    pins.try_into().unwrap()
}

fn grant(agent: &Pin, offering: &Pin) -> NewToolGrant {
    NewToolGrant {
        owner_confirmed: true,
        agent: agent.clone(),
        tool_id: "tool".into(),
        tool_revision: 1,
        task: ToolGrantTask::Embed,
        offering: offering.clone(),
        account_id: POOL.into(),
        credential_generation: 1,
        entitlement_id: "ent-pool".into(),
        expires_at_ms: FAR,
        cap_usd_micros: 1_000,
        now_ms: 1,
    }
}

fn hold(id: &str, operation: &str, grant: &NewToolGrant) -> ToolGrantHoldRequest {
    ToolGrantHoldRequest {
        operation_id: operation.into(),
        grant_id: id.into(),
        agent: grant.agent.clone(),
        tool_id: grant.tool_id.clone(),
        tool_revision: grant.tool_revision,
        task: grant.task,
        offering: grant.offering.clone(),
        account_id: grant.account_id.clone(),
        credential_generation: grant.credential_generation,
        entitlement_id: grant.entitlement_id.clone(),
        worst_case_usd_micros: Some(10),
        narrower_cap_usd_micros: None,
        explicit_block: false,
        now_ms: 2,
    }
}

async fn links(store: &Store) -> String {
    let mine = store.supply_links(OWNER, Facet::Offering).await;
    let other = store.supply_links(OWNERS[1], Facet::Offering).await;
    format!("links {} {}", said(mine), said(other))
}

async fn supply(store: &Store) -> Vec<String> {
    agents_for_supply(store).await;
    let [chat, embed] = offerings(store).await;
    let choice = Choice {
        offering_id: chat.id,
        offering_revision: chat.revision,
    };
    let mut lines = vec![links(store).await];
    let mut held = Vec::new();
    for (owner, id, revision) in AGENTS
        .into_iter()
        .flat_map(|id| [1, 2, 3].map(|revision| (OWNER, id, revision)))
        .chain([(OWNERS[1], "head", 1)])
    {
        let agent = Pin {
            id: id.into(),
            revision,
        };
        let one = std::slice::from_ref(&choice);
        let bound = store.bind_shortlist(owner, &agent, &choice, one).await;
        let mut line = format!("{owner} {id} {revision}: {}", said(bound));
        for selector in [
            Selector::Default,
            Selector::Exact(&choice),
            Selector::Legacy("model"),
        ] {
            let chosen = store.select_offering(owner, &agent, selector).await;
            line += " ";
            line += &said(chosen);
        }
        let wanted = grant(&agent, &embed);
        let made = store.issue_tool_grant(owner, &wanted).await;
        if let Ok(grant) = &made {
            let request = hold(&grant.grant_id, &format!("hold-{id}-{revision}"), &wanted);
            let taken = store.hold_tool_grant_cost(owner, &request).await;
            line += " ";
            line += &said(taken);
            held.push((grant.grant_id.clone(), wanted.clone()));
        }
        line += " ";
        line += &said(made);
        let operation = format!("grant-{id}-{revision}");
        for _ in 0..2 {
            let made = store.issue_tool_grant_idempotent(owner, Some(&operation), &wanted);
            line += " ";
            line += &said(made.await);
        }
        lines.push(line);
    }
    lines.push(links(store).await);
    // What a later change of the agent leaves of it.
    for (id, change) in [("head", "archived=TRUE"), ("revised", "current_revision=1")] {
        let change = format!("UPDATE agents SET {change} WHERE id='{id}'");
        store.execute_for_test(&change).await.unwrap();
    }
    lines.push(links(store).await);
    for (number, (id, wanted)) in held.iter().enumerate() {
        let request = hold(id, &format!("late-{number}"), wanted);
        let taken = store.hold_tool_grant_cost(OWNER, &request).await;
        let chosen = store.select_offering(OWNER, &wanted.agent, Selector::Default);
        let chosen = said(chosen.await);
        lines.push(format!("{:?} {} {chosen}", wanted.agent, said(taken)));
    }
    lines
}

const ENVIRONMENT: &str = r#"{"runtime":{"classes":["host_confined"],"drivers":["systemd"],"isolated":true,"mounts":["repo"],"network":{"allow":[],"deny":[],"require":[]},"mediated_egress":true},"execution":{"classes":["host_confined"],"drivers":["systemd"],"isolated":true,"mounts":["repo"],"network":{"allow":[],"deny":[],"require":[]},"mediated_egress":true}}"#;

/// A management profile that every target may be bound to.
async fn management_profile(store: &Store) -> String {
    let digest = compute_profile_payload_digest(ENVIRONMENT, &[]).unwrap();
    let profile = PutP10ManagementProfile {
        owner_user_id: OWNER.into(),
        kind: P10ProfileKind::EnvironmentProfile,
        slug: "confined".into(),
        expected_revision: 0,
        payload_json: ENVIRONMENT.into(),
        dependencies: vec![],
        payload_digest: digest.clone(),
        archived: false,
        actor_id: format!("person:{OWNER}"),
        operation_id: "put-profile".into(),
        agent_session: None,
        portolan_base: None,
        portolan_digest: None,
        privileged: false,
        now_ms: 1,
    };
    store
        .p10_put_management_profile(&profile, None)
        .await
        .unwrap();
    digest
}

async fn targets(store: &Store) -> Vec<String> {
    let mut lines = Vec::new();
    let digest = management_profile(store).await;
    let text = "0".repeat(64);
    for revision in [1, 2] {
        for (id, archived) in [("pol-free", false), ("pol-shut", revision == 2)] {
            let query = format!(
                "INSERT INTO policy_profiles VALUES($1,$2,{revision},1,'text',$3,{archived})"
            );
            execute(store, &query, &[OWNER, id, &text]).await.unwrap();
        }
    }
    let current = |store: &Store| {
        let store = store.clone();
        async move {
            let rows = store.p10_list_current_target_bindings_with_profiles(OWNER);
            let other = store.p10_list_current_target_bindings_with_profiles(OWNERS[1]);
            format!("current {} {}", said(rows.await), said(other.await))
        }
    };
    let agents = AGENTS.map(|id| (P10BindingTargetKind::Agent, id));
    let others = [
        (P10BindingTargetKind::Route, "old"),
        (P10BindingTargetKind::Route, "none"),
        (P10BindingTargetKind::PolicyProfile, "pol-free"),
        (P10BindingTargetKind::PolicyProfile, "pol-shut"),
        (P10BindingTargetKind::PolicyProfile, "head"),
    ];
    let session = login(OWNER);
    for (kind, id) in agents.into_iter().chain(others) {
        for revision in 1..=3 {
            let operation = format!("bind-{}-{id}-{revision}", kind.as_str());
            let binding = NewP10ProfileBinding {
                owner_user_id: OWNER.into(),
                target_kind: kind,
                target_id: id.into(),
                target_revision: revision,
                profile_kind: P10ProfileKind::EnvironmentProfile,
                profile_slug: "confined".into(),
                profile_revision: 1,
                payload_digest: digest.clone(),
                operation_id: operation.clone(),
                agent_session: None,
                privileged: true,
                portolan_base: None,
                portolan_digest: None,
                expected_prior_digest: None,
                now_ms: 1,
            };
            let base = i64::try_from(store.portolan_history().await.unwrap().len()).unwrap();
            // Every proof counts once.
            let commit = BlueprintCommit {
                base,
                digest: &operation,
                confirmation: Some(Confirmation {
                    owner: OWNER,
                    digest: &operation,
                    session: &session,
                    expires_ms: FAR,
                }),
            };
            let work = store.p10_bind_profile_revision(&binding, Some(commit));
            let (result, _) = approved(Purpose::Blueprint, &operation, usize::MAX, work).await;
            let result = said(result.map_err(anyhow::Error::msg));
            lines.push(format!("{operation}: {result}"));
        }
    }
    lines.push(current(store).await);
    for change in [
        "UPDATE agents SET archived=FALSE,current_revision=2 WHERE id IN ('head','archived')",
        "UPDATE routes SET revision=revision+1 WHERE id='old'",
        "UPDATE policy_profiles SET archived=FALSE WHERE id='pol-shut'",
    ] {
        store.execute_for_test(change).await.unwrap();
        lines.push(current(store).await);
    }
    lines
}

#[tokio::test]
async fn defaults_behind_writer() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path(), false).await;
    settings(&store, 1, 3).await;
    let tools = json!({"memory":{"tools":true,"recall":false},"calls":{"enabled":true,"images":false,"self_images":false,"max_concurrent":2}});
    let digest = crate::managed_calls::canonical_digest(&tools);
    let edit = defaults::Defaults {
        agent: "codex",
        owner: OWNER,
        operation: "narrow",
        commit: None,
        expected: [1; 3],
        values: [
            tools,
            json!({}),
            json!({"max_per_turn":3,"document":digest}),
        ],
    };
    let work = store.persist_defaults(edit, |_| {}, Some(|_, values| values));
    crate::store::fixtures::behind_writer(&store, work)
        .await
        .unwrap();
    assert_eq!(store.defaults_revisions("codex").await.unwrap(), [2; 3]);
}

//! Real native/Pack path with a scripted Machine. Run with test-join.sh.
#![allow(clippy::disallowed_methods)]
#[path = "join/account.rs"]
mod account;
use actor_contract::{self as a, EffectClass, Outcome, WorkerLink};
use anyhow::Result;
use ledger::Journal;
use machine_fake::{Machine, Store};
use machine_link::{Challenge, Session};
use machine_wire::{MachineEnrollRequest, StartSession};
use pack_host::{Catalog, Directory, Limits, Runtime, Sample};
use serde_json::{Value, json};
use service::{
    generated::*,
    http::{Caller, router},
    join::Joined,
};
use std::{fs, path::Path, sync::Arc};

async fn catalog() -> Result<Arc<Catalog>> {
    catalog_for("fixture").await
}
#[path = "join/catalog.rs"]
mod staged;
use staged::catalog_for;

async fn post(service: &Joined, body: Value) -> Result<(axum::http::StatusCode, Response)> {
    post_as(service, body).await
}
async fn post_as<T: serde::de::DeserializeOwned>(
    service: &Joined,
    body: Value,
) -> Result<(axum::http::StatusCode, T)> {
    use tower::ServiceExt;
    let app = router(service.clone()).layer(axum::Extension(Caller::Person {
        subject: "reader".into(),
    }));
    let http = axum::http::Request::post(service::PATH)
        .header("matrix-reads", "drafts")
        .header("content-type", "application/json")
        .body(axum::body::Body::from(body.to_string()))?;
    let response = app.oneshot(http).await?;
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), service::MAX_RESPONSE).await?;
    let result: T = serde_json::from_slice(&bytes)?;
    Ok((status, result))
}
async fn call(service: &Joined, body: Value) -> Result<Value> {
    let request: Request = serde_json::from_value(body.clone())?;
    let (status, result) = post(service, body).await?;
    assert!(status.is_success(), "{result:?}");
    assert!(result.matches_request(&request), "{result:?}");
    Ok(serde_json::to_value(result)?)
}
async fn history(service: &Joined) -> Result<Value> {
    call(service, json!({"tag":"history","session":"n-a"})).await
}

// Frame fixtures adapted from machine-fake/tests/link.rs at 9362e1cecc.
fn session(id: &str, worker: Option<&str>) -> Session {
    Session {
        account: "fixture".into(),
        epoch: 1,
        worker: worker.map(Into::into),
        launch: StartSession {
            session_id: id.into(),
            provider: "fixture".into(),
            provider_version: "1".into(),
            provider_generation_digest: "digest".into(),
            generation: "build".into(),
            cwd: "/".into(),
            ..Default::default()
        },
    }
}
// Keep the authenticated line alive while the paid Create is admitted.
fn paid_line(db: &Journal, joined: &Joined) -> machine_link::Link<account::Adapter> {
    let store = Store::default();
    let account = account::adapter(db.clone(), joined.clone(), store.clone());
    let link = machine_link::Link::new("node".into(), account, store.clone());
    link.enroll(enrollment()).unwrap();
    let c = link
        .connect(Machine::new(&store, None), challenge("first"), 0)
        .unwrap();
    link.receive(c, &hello("first").to_string(), 1).unwrap();
    link.receive(c, &inventory(vec![]), 1).unwrap();
    link
}
fn enrollment() -> MachineEnrollRequest {
    MachineEnrollRequest {
        token: "ticket".into(),
        public_key: "public".into(),
        encryption_public_key: "box".into(),
    }
}
fn challenge(id: &str) -> Challenge {
    Challenge {
        id: id.into(),
        nonce: id.into(),
        expires_at_ms: 100,
    }
}
fn hello(id: &str) -> Value {
    json!({"type":"hello","hello":{
        "machine_id":"node","display_name":"test","platform":"linux","arch":"fixture",
        "connection_mode":"outbound_tls","min_protocol":1,"max_protocol":81,
        "components":[],"plugins":[],"workspace_identities":[],"workspaces":[],
        "capacity":{"max_sessions":2,"draining":false},
        "min_runtime_protocol":1,"max_runtime_protocol":13,"host_build":"0.1.0",
        "challenge_id":id,"challenge_signature":format!("fake-{id}"),"encryption_public_key":"box"
    }})
}
fn worker(seq: u64) -> Value {
    json!({"session_id":"n-a","worker_epoch":"w","generation":"build","launch":session("n-a",None).launch,"state":"running","last_runtime_seq":seq+1,
        "delivery_controls":{"version":1,"next_checkpoint":false},"pending_permissions":[],
        "agent_session_id":"native","background_tasks":0,"pending_prompt_count":0,"supports_current_turn":true,"drain_requested":false})
}
fn frame(inner: Value) -> String {
    json!({"type":"runtime","frame":inner}).to_string()
}
fn inventory(workers: Vec<Value>) -> String {
    frame(json!({"type":"welcome","protocol":13,"controller_epoch":1,"workers":workers}))
}
fn event(seq: u64, event: Value) -> String {
    frame(
        json!({"type":"worker_event","session_id":"n-a","worker_epoch":"w","runtime_seq":seq+1,"event":event}),
    )
}
fn started(seq: u64, id: &str) -> String {
    event(
        seq,
        json!({"event":"turn_started","turn_id":id,"command_id":id}),
    )
}

#[tokio::test]
#[ignore = "uses staged Wasm and the pinned runtime via test-join.sh"]
async fn story() -> Result<()> {
    provider_story("fixture", service::join::ProviderKind::Codex, false, None).await
}

/// The disk fills up while the turn runs. All that belongs to it goes on.
#[tokio::test]
#[ignore = "staged Pack"]
async fn sf_story_on_a_full_disk() -> Result<()> {
    provider_story("fixture", service::join::ProviderKind::Codex, true, None).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn person_provider_first_prompt() -> Result<()> {
    use service::join::ProviderKind;
    for (provider, kind) in [
        ("grok", ProviderKind::Grok),
        ("matrix-pi-openai", ProviderKind::PiOpenAi),
        ("codex-deepseek", ProviderKind::DeepSeek),
        ("deepseek-harness", ProviderKind::DeepSeek),
        ("matrix-pi-deepseek", ProviderKind::DeepSeek),
    ] {
        provider_story(provider, kind, false, None).await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn paid_missing_machine() -> Result<()> {
    paid_disconnect(false).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn paid_lost_worker() -> Result<()> {
    paid_disconnect(true).await
}
async fn paid_disconnect(exit: bool) -> Result<()> {
    use service::join::ProviderKind::*;
    for (name, kind) in [
        ("codex-deepseek", DeepSeek),
        ("deepseek-harness", DeepSeek),
        ("matrix-pi-deepseek", DeepSeek),
        ("matrix-pi-openai", PiOpenAi),
    ] {
        provider_story(name, kind, false, Some(exit)).await?;
    }
    Ok(())
}

async fn provider_story(
    provider: &str,
    kind: service::join::ProviderKind,
    fills: bool,
    paid_exit: Option<bool>,
) -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = std::env::var_os("JOIN_TEST_ROOT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| root.path().into())
        .join("db");
    let db = Journal::create(&path, &path.with_extension("witness"))?;
    Joined::install_events(&db)?;
    let plugins = catalog_for(provider).await?;
    let digest = plugins.pin(provider)?.digest().to_owned();
    let full = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let low = full.clone();
    let service = fixture_service(db.clone(), plugins.clone(), "fixture".into())
        .with_steer_source(false, true)
        .with_storage(move || low.load(std::sync::atomic::Ordering::SeqCst))
        .with_provider_kinds([(digest.clone(), kind)]);
    let binding = |worker| {
        let mut s = session("n-a", worker);
        s.launch.provider = provider.into();
        s
    };
    let create = json!({"tag":"create","provider":provider,"session":"n-a","operation":"one","first":"first text"});
    if matches!(
        kind,
        service::join::ProviderKind::DeepSeek | service::join::ProviderKind::PiOpenAi
    ) {
        let held = service
            .clone()
            .with_admission(|_| service::join::StartGate::AccountHold);
        assert_eq!(post(&held, create.clone()).await?.0, 409);
        assert!(db.item("session:n-a", "command:one")?.is_none());
    }
    if paid_exit.is_some() {
        assert_eq!(
            post(&service, create.clone()).await?.0,
            409,
            "paid first while away"
        );
        assert!(db.item("session:n-a", "command:one")?.is_none());
    }
    let store = Store::default();
    store.route(&binding(None).launch);
    let account = account::adapter(db.clone(), service.clone(), store.clone());
    let link = machine_link::Link::new("node".into(), account, store.clone());
    let peer = Machine::new(&store, None);
    link.enroll(enrollment()).unwrap();
    link.bind(binding(None)).unwrap();
    let c = link.connect(peer.clone(), challenge("first"), 0).unwrap();
    let feed = |text: String| link.receive(c, &text, 1).unwrap();
    feed(hello("first").to_string());
    feed(inventory(vec![]));
    call(&service, create.clone()).await?;
    assert_eq!(history(&service).await?["items"][0]["text"], "first text");

    let send = || async {
        let claim = service.reserve("n-a")?.expect("expected committed effect");
        let attempt = claim.request().attempt.clone();
        assert_eq!(&attempt, &claim.request().attempt);
        assert_eq!(claim.by(), account_authority::By::Person);
        assert!(db.attempt(&attempt.attempt_id)?.is_none());
        assert!(matches!(claim.send(&link).await?, Outcome::Unknown(_)));
        assert!(service.reserve("n-a")?.is_none());
        Ok::<_, anyhow::Error>(attempt)
    };
    let start = send().await?;
    assert_eq!(peer.commands().len(), 1);
    link.bind(binding(Some("w"))).unwrap();
    let mut snapshot = worker(0);
    snapshot["launch"]["provider"] = json!(provider);
    feed(frame(json!({"type":"snapshot","worker":snapshot})));
    feed(event(0, json!({"event":"status","state":"running"})));
    let state = account::state(&db)?;
    let entry = state.sessions["n-a"].start.as_ref().unwrap();
    assert_eq!(entry.attempt.id, start.attempt_id);
    assert_eq!(entry.stage, account_authority::Stage::Began);
    service.record_result(
        &start,
        &Outcome::Written(a::Written {
            tag: a::WrittenTag::Written,
        }),
    )?;
    service.step("n-a", 1).await?;
    service.step("n-a", 1).await?;
    // A later committed turn cannot hide the previous turn's unsent effect.
    let second = json!({"tag":"prompt","session":"n-a","operation":"two","text":"queued"});
    let paid = matches!(
        kind,
        service::join::ProviderKind::DeepSeek | service::join::ProviderKind::PiOpenAi
    );
    if paid {
        assert_eq!(
            post(&service, second.clone()).await?.0,
            409,
            "{provider} queued a paid prompt"
        );
    } else {
        call(&service, second.clone()).await?;
    }
    full.store(fills, std::sync::atomic::Ordering::SeqCst);
    if fills {
        let third = json!({"tag":"prompt","session":"n-a","operation":"three","text":"new"});
        assert_eq!(post(&service, third).await?.0, 507);
    }

    let prompt = send().await?;
    feed(started(1, &prompt.attempt_id));
    let proof = link.lookup(&prompt.attempt_id).await;
    assert!(matches!(proof, Outcome::Written(_)));
    service.record_result(&prompt, &proof)?;
    service.step("n-a", 2).await?;
    service.step("n-a", 2).await?;
    assert!(service.reserve("n-a")?.is_none());
    let page = history(&service).await?;
    assert_eq!(page["items"][0]["state"]["tag"], "running");
    assert_eq!(
        service.end_target("n-a")?.as_ref(),
        Some(&prompt.attempt_id)
    );
    if paid {
        assert_eq!(post(&service, second.clone()).await?.0, 409);
        assert_eq!(
            history(&service).await?["items"].as_array().unwrap().len(),
            1
        );
    } else {
        assert_eq!(page["items"][1]["state"]["reason"]["tag"], "queued");
    }
    if let Some(exit) = paid_exit {
        feed(event(
            2,
            json!({"event":"turn_ended","turn_id":prompt.attempt_id,"stop_reason":"end_turn"}),
        ));
        service.recover(7).await?;
        if !exit {
            link.disconnect(c).unwrap();
            assert_eq!(post(&service, second).await?.0, 409);
            assert_eq!(
                history(&service).await?["items"].as_array().unwrap().len(),
                1
            );
            return Ok(());
        }
        call(&service, second.clone()).await?;
        feed(event(
            3,
            json!({"event":"status","state":"exited","detail":null}),
        ));
        service.recover(10).await?;
        let h = history(&service).await?;
        assert_eq!(h["items"][1]["state"]["tag"], "kept", "{h}");
        assert_eq!(h["items"][1]["text"], "queued");
        assert_eq!(h["items"][1]["state"]["reason"], "Paid prompt not sent.");
        assert!(service.reserve("n-a")?.is_none());
        let choice = "paid-1fd00d2dbe8125da986655a8907b17b0abfdf61f9b413f213c3c3dcb30da9281";
        let refused = json!({"tag":"prompt","operation":choice,"session":"n-a","text":"queued"});
        assert_eq!(post(&service, refused.clone()).await?.0, 409);
        assert_eq!(
            post_as::<Value>(
                &service,
                json!({"tag":"close","operation":choice,"session":"n-a"})
            )
            .await?
            .1["tag"],
            "closed"
        );
        assert_eq!(
            post_as::<Value>(
                &service,
                json!({"tag":"lookup","operation":choice,"session":"n-a"})
            )
            .await?
            .1["rule"],
            "operation closed"
        );
        assert_eq!(
            history(&service).await?["items"][1]["state"]["reason"],
            "Paid prompt not sent."
        );
        let choice = format!("{choice}-1");
        let take = json!({"tag":"save_draft","operation":choice,"session":"n-a","text":"queued"});
        let again = json!({"tag":"prompt","operation":choice,"session":"n-a","text":"queued"});
        let back = provider == "deepseek-harness";
        if back {
            call(&service, take.clone()).await?;
            call(&service, take.clone()).await?;
            assert_eq!(history(&service).await?["items"][1]["moved"], true);
            assert_eq!(post(&service, again.clone()).await?.0, 409);
        }
        call(&service, second).await?;
        call(
            &service,
            json!({"tag":"resume","session":"n-a","operation":"resume"}),
        )
        .await?;
        assert!(service.reserve("n-a")?.unwrap().request().action == machine_link::Action::Start);
        assert_eq!(peer.commands().len(), 2);
        let next = |worker| Session {
            epoch: 2,
            ..binding(worker)
        };
        link.bind(next(None)).unwrap();
        let resumed = send().await?;
        link.bind(next(Some("w2"))).unwrap();
        let mut snapshot = worker(0);
        snapshot["launch"]["provider"] = json!(provider);
        snapshot["launch"]["agent_session_id"] = json!("native");
        snapshot["worker_epoch"] = json!("w2");
        feed(frame(json!({"type":"snapshot","worker":snapshot})));
        feed(frame(
            json!({"type":"worker_event","session_id":"n-a","worker_epoch":"w2","runtime_seq":1,
            "event":{"event":"status","state":"running"}}),
        ));
        service.record_result(
            &resumed,
            &Outcome::Written(a::Written {
                tag: a::WrittenTag::Written,
            }),
        )?;
        service.recover(20).await?;
        assert!(service.reserve("n-a")?.is_none());
        assert_eq!(peer.commands().len(), 3);
        if !back {
            call(&service, again.clone()).await?;
            call(&service, again).await?;
            assert_eq!(post(&service, take).await?.0, 409);
            send().await?;
            assert_eq!(peer.commands().len(), 4);
        }
        assert_eq!(post(&service, refused).await?.0, 409);
        return Ok(());
    }
    feed(event(
        2,
        json!({"event":"permission_request","request_id":"request","tool_call":{"title":"Continue?"},"options":[{"optionId":"yes"},{"optionId":"no"}]}),
    ));
    service.follow("n-a", "w", 4).await?;
    call(&service,json!({"tag":"approve","session":"n-a","operation":"approval","request":"request","epoch":1,"sequence":1,"option":"yes"})).await?;

    send().await?;
    service.step("n-a", 5).await?;
    feed(event(
        3,
        json!({"event":"permission_resolved","request_id":"request","option_id":"yes"}),
    ));
    call(
        &service,
        json!({"tag":"stop","session":"n-a","operation":"cancel","prompt":"one"}),
    )
    .await?;

    send().await?;
    assert_eq!(peer.commands().len(), 4);
    assert_eq!(
        peer.commands()
            .iter()
            .filter(|cmd| cmd["command"] == "cancel_turn")
            .count(),
        1
    );
    service.step("n-a", 6).await?;
    feed(event(
        4,
        json!({"event":"turn_ended","turn_id":prompt.attempt_id,"stop_reason":"Cancelled"}),
    ));
    drop(link);
    drop(service);
    drop(db);
    let restored = fixture_service(
        Journal::open(&path, &path.with_extension("witness"))?,
        plugins,
        "fixture".into(),
    )
    .with_storage(move || fills)
    .with_provider_kinds([(digest, kind)]);
    // No worker identity is supplied by the caller after reopening.
    assert!(restored.recover(7).await?.is_empty());
    assert!(restored.recover(8).await?.is_empty());
    call(&restored, create).await?;
    if paid {
        assert!(restored.reserve("n-a")?.is_none());
        let page = history(&restored).await?;
        assert_eq!(page["items"][0]["state"]["tag"], "ended");
        assert_eq!(page["items"].as_array().unwrap().len(), 1);
        return Ok(());
    }
    call(&restored, second).await?;
    let page = history(&restored).await?;
    assert_eq!(page["items"][0]["state"]["tag"], "ended");
    assert_eq!(page["items"][1]["text"], "queued");
    assert_eq!(page["items"].as_array().unwrap().len(), 2);
    assert!(restored.reserve("n-a")?.is_none());
    Ok(())
}

#[tokio::test]
#[ignore = "reopens the killed child journal in test-kills.py"]
async fn recovery() -> Result<()> {
    let path = std::path::PathBuf::from(std::env::var_os("JOIN_TEST_ROOT").unwrap()).join("db");
    let db = Journal::open(&path, &path.with_extension("witness"))?;
    assert!(!db.needs_review());
    if let Some(bytes) = account::stored(&db)? {
        account_authority::State::read(&bytes).unwrap();
    }
    let service = fixture_service(db.clone(), catalog().await?, "fixture".into());
    if db.item("session:n-a", "command:one")?.is_none() {
        assert!(db.item("session:n-a", "command:two")?.is_none());
        assert!(db.read("session:n-a", None)?.is_none());
        assert_eq!(
            call(&service, json!({"tag":"list"})).await?["sessions"],
            json!([])
        );
        return Ok(());
    }
    let page = history(&service).await?;
    let items = page["items"].as_array().unwrap();
    let second = db.item("session:n-a", "command:two")?.is_some();
    assert_eq!(items.len(), if second { 2 } else { 1 });
    assert_eq!(items[0]["text"], "first text");
    if second {
        assert_eq!(items[1]["text"], "queued");
    }
    for item in items {
        assert!(item["state"]["tag"].is_string());
    }
    let create = json!({"tag":"create","provider":"fixture","session":"n-a","operation":"one","first":"first text"});
    call(&service, create).await?;
    if second {
        call(
            &service,
            json!({"tag":"prompt","session":"n-a","operation":"two","text":"queued"}),
        )
        .await?;
    }
    assert_eq!(history(&service).await?, page);
    if let Some(t) = db.read("session:n-a", None)?
        && let Some(e) = t.proposal.effects.first()
    {
        let claimed = db.attempt(&e.effect_id)?.is_some();
        if claimed {
            assert!(service.reserve("n-a")?.is_none())
        }
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack via test-join.sh"]
async fn held_needs_a_reason_and_person_review() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("witness"))?;
    Joined::install_events(&db)?;
    let plugins = catalog().await?;
    let service = fixture_service(db.clone(), plugins.clone(), "fixture".into());
    let create = json!({"tag":"create","provider":"fixture","session":"n-a","operation":"one","first":"first text"});
    call(&service, create.clone()).await?;
    let actor = "session:n-a";
    let event = a::Input::WorkerEvent(a::WorkerEvent {
        tag: a::WorkerEventTag::WorkerEvent,
        payload: "{}".into(),
    });
    db.accept(actor, "bad", &event)?;
    db.set_aside(
        actor,
        "bad",
        1,
        ledger::Cause::Failed,
        "review needed",
        None,
    )?;
    let held = history(&service).await?;
    assert_eq!(
        held["items"][0]["state"],
        json!({"tag":"held","reason":"review needed"})
    );
    assert_eq!(held["items"][0]["text"], "first text");
    assert!(service.reserve("n-a")?.is_none());
    assert!(matches!(
        serde_json::from_value::<a::PromptState>(held["items"][0]["state"].clone())?,
        a::PromptState::Held(_)
    ));
    for invalid in [json!({"tag":"held"}), json!({"tag":"held","reason":"   "})] {
        assert!(serde_json::from_value::<Visible>(invalid.clone()).is_err());
        assert!(serde_json::from_value::<a::PromptState>(invalid).is_err());
    }
    drop(service);
    drop(db);
    let db = Journal::open(&root.path().join("db"), &root.path().join("witness"))?;
    let reopened = fixture_service(db, plugins, "fixture".into());
    reopened.recover(1).await?;
    assert_eq!(history(&reopened).await?, held);
    assert!(reopened.pending_sessions()?.is_empty());
    assert!(reopened.reserve("n-a")?.is_none());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack via test-join.sh"]
async fn missing_answer_refuses_the_whole_turn() -> Result<()> {
    use service::http::Backend;
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("witness"))?;
    Joined::install_events(&db)?;
    let plugins = catalog().await?;
    let service = fixture_service(db.clone(), plugins.clone(), "fixture".into());
    let create = json!({"tag":"create","provider":"fixture","session":"n-a","operation":"one","first":"accepted"});
    call(&service, create.clone()).await?;
    let prior_turn = db.read("session:n-a", None)?;
    let prior_history = history(&service).await?;
    let prior_effects = service.pending_sessions()?;

    // This plugin returns a structurally valid proposal but no command answer.
    let tmp = tempfile::tempdir()?;
    fs::write(tmp.path().join("manifest.json"),json!({"id":"session","version":"bad","actors":["session"],"requested_rights":[],"settings_schema":"{}","contract_version":"1"}).to_string())?;
    let answer = r#"{"state":"bad","log":[],"messages":[],"timers":[],"effects":[]}"#;
    fs::write(
        tmp.path().join("index.js"),
        format!("export function turn(){{return {answer}}}"),
    )?;
    let plugin = Directory::read(tmp.path())?;
    let hash = plugin.digest().to_owned();
    let prior = plugins.pin("session")?.digest().to_owned();
    plugins
        .install(
            plugin,
            &hash,
            Some(&prior),
            Runtime::pinned().await?,
            Limits::default(),
            &[Sample {
                input: include_str!("join/replay.jsonl")
                    .lines()
                    .next()
                    .unwrap()
                    .as_bytes()
                    .to_vec(),
                answer: answer.as_bytes().to_vec(),
            }],
        )
        .await?;
    let bad_prompt =
        json!({"tag":"prompt","session":"n-a","operation":"two","text":"must stay outside"});
    let person = Caller::Person {
        subject: "reader".into(),
    };
    let refusal = service
        .execute(person, serde_json::from_value(bad_prompt)?)
        .await
        .unwrap_err();
    assert!(
        refusal.rule.contains("missing command answer"),
        "{refusal:?}"
    );
    assert!(db.item("session:n-a", "command:two")?.is_none());
    assert_eq!(db.read("session:n-a", None)?, prior_turn);
    assert_eq!(history(&service).await?, prior_history);
    let mut bad = create;
    bad["session"] = json!("n-b");
    let failure = service
        .execute(
            Caller::Person {
                subject: "reader".into(),
            },
            serde_json::from_value(bad)?,
        )
        .await
        .unwrap_err();
    assert!(
        failure.rule.contains("missing command answer"),
        "{failure:?}"
    );
    assert_eq!(service.pending_sessions()?, prior_effects);
    assert!(db.items("session:n-b", 0, 1)?.is_empty());
    assert!(db.read("session:n-b", None)?.is_none());
    assert!(db.item("session:n-b", "command:one")?.is_none());
    assert_eq!(
        call(&service, json!({"tag":"list"})).await?["sessions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    Ok(())
}

#[test]
fn refusal_scope() -> Result<()> {
    use machine_link::Ledger;
    let home = tempfile::tempdir()?;
    let db = Journal::create(&home.path().join("db"), &home.path().join("witness"))?;
    Joined::install_events(&db)?;
    let mut adapter = account::adapter(
        db.clone(),
        fixture_service(db, Arc::default(), "fixture".into()),
        Store::default(),
    );
    let mut binding = session("n-a", Some("w"));
    binding.launch.provider = "codex".into();
    let mut view = machine_link::View::new(binding).unwrap();
    view.turn = Some("turn".into());
    adapter.bind(&view, None, None).unwrap();
    let refusal = |data: Value| {
        let raw = event(0, data);
        let frame = machine_wire::decode_from(machine_wire::FromPeer::Machine, &raw).unwrap();
        adapter
            .refusals("node", &frame)
            .unwrap()
            .into_iter()
            .next()
            .map(|(account, signal)| (account, signal.name))
    };
    let end = |name: &str| {
        refusal(
            json!({"event":"turn_ended","turn_id":"turn","stop_reason":format!("error: {}",json!({"codexErrorInfo":name}))}),
        )
    };
    for name in [
        "contextWindowExceeded",
        "badRequest",
        "toolError",
        "toolFailure",
        "sandboxError",
        "sandboxFailure",
        "sessionBudgetExceeded",
    ] {
        assert_eq!(end(name), None, "{name}");
    }
    // D11 keeps an unclassified turn error local. Additional refusal
    // evidence still has to stop the account for review.
    for name in ["newName", "badRequestExtra"] {
        assert_eq!(end(name), None, "{name}");
        let detail = json!({"codexErrorInfo":name,"httpStatusCode":401});
        assert_eq!(
            refusal(
                json!({"event":"turn_ended","turn_id":"turn","stop_reason":format!("error: {detail}")})
            ),
            Some(("fixture".into(), "unknown_refusal".into())),
            "{name}"
        );
    }
    for (name, expected) in [
        ("usageLimitExceeded", "usageLimitExceeded"),
        ("serverOverloaded", "serverOverloaded"),
        ("suspension", "suspended"),
        ("misalignmentPolicyViolation", "policy_violation"),
        ("unauthorized", "unknown_refusal"),
        ("apiKeySpendLimitExceeded", "unknown_refusal"),
        ("rateLimitExceeded", "unknown_refusal"),
    ] {
        assert_eq!(
            end(name),
            Some(("fixture".into(), expected.into())),
            "{name}"
        );
    }
    assert_eq!(
        refusal(json!({"event":"update","update":{"signal":"hold"}})),
        None
    );
    assert_eq!(
        refusal(json!({"event":"error","message":"worker diagnostic"})),
        None
    );
    assert_eq!(
        refusal(json!({"event":"turn_ended","turn_id":"turn","stop_reason":"EndTurn"})),
        None
    );
    Ok(())
}

#[path = "join/awaited.rs"]
mod awaited;
use awaited::{awaited, within};
#[path = "join/review.rs"]
mod review;

#[path = "join/aside.rs"]
mod aside;

#[path = "join/dispatch.rs"]
mod dispatch;

#[path = "join/idle.rs"]
mod idle;

#[tokio::test]
#[ignore = "staged Pack"]
async fn missing_placement_cannot_start_or_recover_a_start() -> Result<()> {
    let home = tempfile::tempdir()?;
    let db = Journal::create(&home.path().join("db"), &home.path().join("witness"))?;
    Joined::install_events(&db)?;
    let cat = catalog_for("codex").await?;
    let kinds = fixture_kinds(&cat);
    let closed =
        Joined::new(db.clone(), cat.clone(), "fixture".into()).with_provider_kinds(kinds.clone());
    let create =
        |id: &str| json!({"tag":"create","provider":"codex","session":id,"operation":"one"});
    call(&closed, create("n-a")).await?;
    assert!(closed.reserve("n-a")?.is_none());
    let configured = Joined::new(db, cat, "fixture".into())
        .with_provider_kinds(kinds)
        .with_admission(|_| service::join::StartGate::Open);
    call(&configured, create("n-b")).await?;
    assert!(closed.reserve("n-b")?.is_none());
    assert!(configured.reserve("n-b")?.is_some());
    Ok(())
}

fn fixture_kinds(catalog: &Catalog) -> Vec<(String, service::join::ProviderKind)> {
    use service::join::ProviderKind;
    ["fixture", "codex", "antigravity", "other"]
        .into_iter()
        .filter_map(|id| {
            let pin = catalog.pin(id).ok()?;
            let kind = if id == "antigravity" {
                ProviderKind::Antigravity
            } else {
                ProviderKind::Codex
            };
            Some((pin.digest().to_owned(), kind))
        })
        .collect()
}

fn fixture_service(db: Journal, catalog: Arc<Catalog>, scope: String) -> Joined {
    let kinds = fixture_kinds(&catalog);
    Joined::new(db, catalog, scope)
        .with_provider_kinds(kinds)
        .with_clock(|| 0)
        .with_admission(|_| service::join::StartGate::Open)
}

#[test]
fn refusal_requires_bound_epoch_even_after_exit() -> Result<()> {
    use machine_link::{Ledger, View};
    use service::join::account_refusal;
    let mut store = Store::default();
    let mut binding = session("n-a", Some("w"));
    binding.launch.provider = "antigravity".into();
    let mut view = View::new(binding).unwrap();
    view.turn = Some("turn".into());
    store.bind(&view, None, None).unwrap();
    let frame = |class: &str| {
        let detail = json!({"cowboy":{"antigravity_backend":{"class":class}}});
        let raw = event(
            0,
            json!({"event":"turn_ended","turn_id":"turn","stop_reason":format!("error: antigravity_backend_refusal:{class}: {detail}")}),
        );
        machine_wire::decode_from(machine_wire::FromPeer::Machine, &raw).unwrap()
    };
    let suspension = frame("suspended");
    let report = account_refusal(&store, "fixture", "node", "node", &suspension)
        .unwrap()
        .unwrap();
    assert!(report.stop_workers);
    assert_eq!(report.signal.name, "suspended");
    for class in ["location_unsupported", "verification_required"] {
        let report = account_refusal(&store, "fixture", "node", "node", &frame(class))
            .unwrap()
            .unwrap();
        assert!(!report.stop_workers);
        assert_eq!(report.signal.name, class);
    }
    assert!(account_refusal(&store, "fixture", "node", "other", &suspension).is_err());
    assert!(
        account_refusal(&store, "other", "node", "node", &suspension)
            .unwrap()
            .is_none()
    );
    for change in 0..4 {
        let mut stale = view.clone();
        match change {
            0 => stale.turn = Some("another".into()),
            1 => stale.binding.worker = Some("previous".into()),
            2 => stale.position = 1,
            _ => stale.exited = true,
        }
        store.bind(&stale, Some(&view), None).unwrap();
        assert!(
            account_refusal(&store, "fixture", "node", "node", &suspension)
                .unwrap()
                .is_some()
                == matches!(change, 0 | 3)
        );
        store.bind(&view, Some(&stale), None).unwrap();
    }
    Ok(())
}

// Actor-only fixtures inject a claim directly. The Machine story uses the real writer.
fn fixture_claim(db: &Journal, s: &Joined, session: &str) -> Result<service::join::Reservation> {
    let candidate = s.reserve(session)?.unwrap();
    let a = &candidate.request().attempt;
    let (stored, _) = db.claim(
        "fixture",
        &format!("session:{session}"),
        None,
        &a::AttemptRef {
            attempt_id: a.attempt_id.clone(),
            session: session.into(),
            epoch: a.epoch,
        },
    )?;
    assert_eq!(stored, *a);
    Ok(candidate)
}

#[path = "join/line.rs"]
mod line;

#[path = "join/calls.rs"]
mod calls;
#[cfg(feature = "claude-open")]
#[path = "join/person_send.rs"]
mod person_send;

#[path = "join/steer.rs"]
mod steer;

#[path = "join/uploads.rs"]
mod uploads;

#[path = "join/replacement.rs"]
mod replacement;

#[path = "join/command_outcomes.rs"]
mod command_outcomes;
#[path = "join/delivery_probe.rs"]
mod delivery_probe;
#[path = "join/gap.rs"]
mod gap;
#[path = "join/storage_full.rs"]
mod storage_full;

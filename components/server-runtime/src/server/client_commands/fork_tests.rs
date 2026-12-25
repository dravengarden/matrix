//! Copies of a session, taken from both kinds of sessions.
use super::*;
use super::{contexts::post, upgrades::release_of};
use crate::{
    provider_account::{NativeIdentity, NativeProfileReceipt},
    server::{
        ResolvedProviderGeneration,
        agents::tests_support::{identity, seed},
        capability_exposure::test_support::OWNER_ID,
        client_commands::folder_actor,
        send_delivery::tests::connect_workers,
        session_context::fork::{self, admit_point, finish_duplicate_session},
    },
    session_context::NextAgent,
    store::provider_accounts::logins::{DispatchScope, NativeCompletion, Request},
};
use axum::http::StatusCode;

use crate::core::{ForkRecord, ForkState, PersistenceHealth, StoreSink};

/// Add the session that the product creates for a copy, on a release of the
/// catalog, whose options the copy checks its own against.
async fn add_copy(fixture: &Fixture, id: &str, provider: &str) {
    let package = crate::server::agents::tests_support::package(provider);
    let catalog = &fixture.state.provider_catalog;
    let (version, digest) = catalog.install_fixture_package(package);
    let mut meta = crate::server::capability_exposure::test_support::register(
        &Hub::new(),
        id,
        provider,
        false,
    );
    let like = fixture.state.hub.session_info(HUB).unwrap().meta;
    meta.provider_account_id = like.provider_account_id;
    meta.provider_auth_generation = like.provider_auth_generation;
    meta.provider_version = version;
    meta.provider_generation_digest = digest;
    add_meta(fixture, meta).await;
}

/// Titles, options and drafts of the copies are equal, and a repeat after a
/// crash adds nothing. What waits in the queue stays where it is.
#[tokio::test]
async fn a_copy_of_an_actors_session_is_like_one_of_the_hubs() {
    for provider in ["codex", "claude-code"] {
        let mut desk = Desk::on("default", provider).await;
        let state = Arc::clone(&desk.fixture.state);
        let (hub, owner) = (&state.hub, desk.principal.clone());
        let auth = AuthenticatedProductRequest {
            principal: owner.clone(),
            caller: RequestCaller::Person,
            cookie_session: None,
            device_identity: None,
            permissions: hub.observe_product_permissions("owner"),
        };
        let mut copies = Vec::new();
        for source in [HUB, ACTOR] {
            let info = || hub.session_info(source).unwrap();
            let free = admit_point(hub, &info(), None);
            for command in [
                json!({"type": "rename_session", "title": "mine"}),
                json!({"type": "add_draft", "text": "one", "cmid": "d1"}),
                json!({"type": "schedule_draft", "text": "later", "content": [], "cmid": "d2",
                    "fire_at_ms": 4_000_000_000_000_i64, "delivery": "back"}),
                json!({"type": "add_draft", "text": "old", "cmid": "recovery-d3"}),
                submit("q"),
            ] {
                assert!(desk.ask(source, &command).await, "{command}");
            }
            let busy = admit_point(hub, &info(), None);
            assert!(busy.is_err(), "its prompt is under way or waits");
            let copy = format!("copy-of-{source}");
            add_copy(&desk.fixture, &copy, provider).await;
            let selection: NextAgent = serde_json::from_value(json!({
                "provider": provider, "provider_account_id": "default",
                "machine_id": info().meta.machine_id, "cwd": "columbus",
            }))
            .unwrap();
            let before = desk.seen(source);
            let folder = folder_actor(&state, &owner);
            let none = serde_json::Map::new();
            for _ in 0..2 {
                finish_duplicate_session(
                    &state, &auth, source, &copy, &selection, &none, &folder, false,
                )
                .unwrap();
            }
            assert_eq!(desk.seen(source), before);
            let (queue, drafts) = hub.queue_and_drafts(&copy, |_| true).unwrap();
            let drafts: Vec<_> = drafts
                .into_iter()
                .map(|it| {
                    let cmid = it.cmid.unwrap();
                    assert!(cmid.starts_with(&format!("fork-draft:{source}:")), "{cmid}");
                    (it.text, it.schedule.is_none(), it.origin)
                })
                .collect();
            let texts: Vec<_> = drafts.iter().map(|(text, ..)| text.as_str()).collect();
            assert_eq!(texts, ["one", "later"]);
            assert!(queue.is_empty());
            let title = hub.session_info(&copy).unwrap().meta.title;
            assert_eq!(title, "mine (copy)");
            copies.push((free, busy, drafts, hub.config_preferences(&copy)));
        }
        assert_eq!(copies[0], copies[1], "{provider}");
        desk.host.shutdown().await.unwrap();
    }
}

/// Two sessions with an answer in a turn that is over, over a Hub whose writes
/// reach the main Store as in a Controller. Without an account they get one that
/// the owner added, with the Agents that belong to it.
async fn with_a_store(
    account: Option<&str>,
    provider: &str,
) -> (Desk, tokio::sync::watch::Sender<bool>) {
    let health = Arc::new(PersistenceHealth::default());
    let (sink, writes) = StoreSink::channel(4096, health.clone());
    let fixture = document_fixture_with_hub(Hub::with_store(Some(sink))).await;
    let (stop, stopped) = tokio::sync::watch::channel(false);
    tokio::spawn(crate::server::background_jobs::run_store_writer_with_acks(
        fixture.state.store.as_ref().unwrap().clone(),
        writes,
        health,
        stopped,
        Some(fixture.state.hub.store_ack_sink()),
    ));
    let account = match account {
        Some(account) => account.to_owned(),
        None => seed(&fixture.state, provider).await.unwrap().1,
    };
    let desk = Desk::with(fixture, &account, provider).await;
    for session in [HUB, ACTOR] {
        desk.hub().set_agent_session_id(session, "native".into());
        desk.hub().set_background_tasks(session, 0);
        for (kind, text) in [("user", "question"), ("agent", "answer")] {
            let update = json!({"sessionUpdate": format!("{kind}_message_chunk"),
                "content": {"type": "text", "text": text}});
            desk.hub()
                .push(session, crate::agent_model::Event::Update { update });
        }
    }
    (desk, stop)
}

/// The sessions that a client sees.
fn sessions(desk: &Desk) -> usize {
    desk.hub().session_list().len()
}

/// What a copy has, without the names that only say which session it is of.
fn copied(desk: &Desk, copy: &str, source: &str) -> Value {
    let hub = desk.hub();
    assert!(!hub.is_actor_session(copy), "a copy starts in the Hub");
    let meta = hub.session_info(copy).unwrap().meta;
    assert_eq!(meta.forked_from.as_deref(), Some(source));
    let value = desk.value(copy);
    assert_eq!(value["queue"], json!([]));
    let drafts = value["drafts"].as_array().unwrap().iter();
    let drafts: Vec<_> = drafts
        .map(|row| {
            let cmid = row["cmid"].as_str().unwrap();
            assert!(cmid.starts_with(&format!("fork-draft:{source}:")));
            json!([row["text"], row["origin"], row["schedule"]])
        })
        .collect();
    json!([
        meta.title,
        meta.provider,
        drafts,
        hub.config_preferences(copy)
    ])
}

/// The owner signs in to the account of the two sessions on their Machine. All
/// of it is a record in the Store.
async fn sign_in(desk: &Desk, release: &ResolvedProviderGeneration) {
    let store = desk.fixture.state.store.as_ref().unwrap();
    let meta = desk.hub().session_info(HUB).unwrap().meta;
    let key = base64::engine::general_purpose::STANDARD.encode([9; 32]);
    let machine = store.create_machine_enrollment(&meta.machine_id, "Machine", 60);
    let machine = machine.await.unwrap();
    store
        .consume_machine_enrollment(&machine, &format!("ssh-ed25519 {key}"), &key)
        .await
        .unwrap();
    let catalog = &desk.fixture.state.provider_catalog;
    let package = catalog.package(&meta.provider, &release.version, &release.digest);
    let compatibility = package.unwrap().manifest.compatibility;
    let contract = compatibility.auth_contract_fingerprint;
    let request = Request {
        account_id: meta.provider_account_id,
        machine_id: meta.machine_id,
        provider_version: release.version.clone(),
        generation_digest: release.digest.clone(),
        method: "chatgpt-subscription".into(),
    };
    let claim = store.claim_native_provider_login(OWNER_ID, "login", &request);
    let claim = claim.await.unwrap();
    let scope = DispatchScope {
        registry_revision: store.provider_accounts(OWNER_ID).await.unwrap().revision,
        recipient_fingerprint: crate::digest::hex_sha256(key.as_bytes()),
    };
    store
        .with_provider_login_dispatch(OWNER_ID, "login", &claim, &scope, || Ok(()))
        .await
        .unwrap();
    let done = NativeCompletion {
        machine_id: request.machine_id,
        recipient_fingerprint: scope.recipient_fingerprint,
        profile: NativeProfileReceipt {
            account_id: request.account_id,
            provider_id: meta.provider,
            request_id: claim.receipt.request_id,
            generation: claim.receipt.native_generation.unwrap(),
            method: request.method,
            provider_version: request.provider_version,
            generation_digest: request.generation_digest,
            auth_contract_fingerprint: contract,
            identity: NativeIdentity {
                authority: "chatgpt".into(),
                subject: "fixture".into(),
                tenant: Some("fixture".into()),
            },
        },
    };
    let stored = store.record_native_login_completion(OWNER_ID, "login", &done);
    stored.await.unwrap();
    let revision = scope.registry_revision;
    let bound = store.bind_native_login_identity(OWNER_ID, "login", &done, revision);
    bound.await.unwrap();
    identity(&desk.fixture.state).await.unwrap();
}

/// The whole of a copy, from the request to the session that it makes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_over_http_is_the_same_for_both_kinds_of_sessions() {
    let (mut desk, stop) = with_a_store(None, "codex").await;
    let state = Arc::clone(&desk.fixture.state);
    let release = release_of("codex", &desk, "9.0.0", false).await;
    sign_in(&desk, &release).await;
    release_of("codex", &desk, "9.0.0", true).await;
    let _connected = connect_workers(&desk.fixture, Vec::new()).await;
    let (tx, mut asked) = mpsc::unbounded_channel();
    state.machine_control.install(
        desk.hub().session_info(HUB).unwrap().meta.machine_id,
        "epoch".into(),
        true,
        crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
        tx,
    );
    let store = state.store.as_ref().unwrap();

    let mut seen = Vec::new();
    for source in [HUB, ACTOR] {
        for command in [
            json!({"type": "rename_session", "title": "mine"}),
            json!({"type": "add_draft", "text": "one", "cmid": "d1"}),
            submit("a"),
            submit("b"),
        ] {
            assert!(desk.ask(source, &command).await, "{command}");
        }
        let (before, others) = (desk.seen(source), sessions(&desk));
        while desk.left.try_recv().is_ok() {}
        let account = desk.hub().session_info(source).unwrap().meta;
        let account = account.provider_account_id;
        let request = json!({"operation": "copy", "provider": "codex",
            "provider_account_id": account});
        let mut copies = Vec::new();
        for _ in 0..2 {
            let (status, body) = post(&desk, source, request.clone(), fork::duplicate).await;
            assert_eq!(status, StatusCode::CREATED, "{source}: {body}");
            let body: Value = serde_json::from_str(&body).unwrap();
            copies.push(body["session_id"].as_str().unwrap().to_owned());
        }
        assert_eq!(copies[0], copies[1], "a repeat gives the same copy");
        assert_eq!(sessions(&desk), others + 1);
        assert_eq!(desk.seen(source), before, "the source keeps what waits");
        let edge = store.lineage_edge(&copies[0]).await.unwrap().unwrap();
        assert_eq!(edge.parent_session_id, source);
        assert!(desk.left.try_recv().is_err(), "a copy sends nothing");
        seen.push((copied(&desk, &copies[0], source), edge.before_seq));
    }
    assert_eq!(seen[0], seen[1], "left is the Hub, right the actor");
    assert_eq!(seen[0].0[0], json!("mine (copy)"));
    assert_eq!(seen[0].0[2][0][0], json!("one"));
    assert!(seen[0].1 > 0, "it has the conversation");
    let mut worktrees = 0;
    while let Ok(command) = asked.try_recv() {
        worktrees += 1;
        assert!(worktrees <= 2, "one for each copy, not {command:?}");
    }
    stop.send_replace(true);
    desk.host.shutdown().await.unwrap();
}

/// A native fork waits for the turn and the queue. One whose session exists but
/// was not finished is finished by a repeat of the request.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_native_fork_over_http_is_the_same_for_both_kinds_of_sessions() {
    for provider in ["codex", "claude-code"] {
        let (mut desk, stop) = with_a_store(Some(ACCOUNT), provider).await;
        let state = Arc::clone(&desk.fixture.state);
        let mut seen = Vec::new();
        for source in [HUB, ACTOR] {
            let draft = json!({"type": "add_draft", "text": "one", "cmid": "d1"});
            assert!(desk.ask(source, &draft).await);
            assert!(desk.ask(source, &submit("a")).await);
            let (before, others) = (desk.seen(source), sessions(&desk));
            let request = |operation: &str| json!({"operation": operation});
            let (status, busy) = post(&desk, source, request("busy"), fork::fork).await;
            assert_eq!(status, StatusCode::CONFLICT, "{busy}");
            assert!(busy.contains("finish its turn and queue"), "{busy}");
            assert_eq!(sessions(&desk), others, "nothing is made");

            let copy = format!("fork-of-{source}");
            add_copy(&desk.fixture, &copy, provider).await;
            let (thread, generation) = desk.hub().snapshot_native_source_identity(source).unwrap();
            let record = ForkRecord {
                staged_agent: None,
                source_agent_no: None,
                source_session_id: source.into(),
                source_agent_session_id: thread,
                message_id: None,
                point: None,
                before_seq: Some(2),
                source_context_generation: generation,
                config: Some(serde_json::Map::new()),
                operation: "fork".into(),
                state: ForkState::Staging,
            };
            state.hub.stage_fork(&copy, &record);
            for _ in 0..2 {
                let (status, body) = post(&desk, source, request("fork"), fork::fork).await;
                assert_eq!(status, StatusCode::OK, "{provider} {source}: {body}");
                let body: Value = serde_json::from_str(&body).unwrap();
                assert_eq!(body["session_id"], json!(copy));
            }
            assert_eq!(sessions(&desk), others + 1);
            assert_eq!(desk.seen(source), before);
            let record = desk.hub().session_fork(&copy).unwrap();
            assert_eq!(record.state, ForkState::Pending);
            seen.push((busy, copied(&desk, &copy, source)));
        }
        assert_eq!(seen[0], seen[1], "{provider}");
        stop.send_replace(true);
        desk.host.shutdown().await.unwrap();
    }
}

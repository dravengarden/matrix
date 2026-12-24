//! Copies of a session, taken from both kinds of sessions.
use super::*;
use crate::{
    server::{
        client_commands::folder_actor,
        session_context::fork::{admit_point, finish_duplicate_session},
    },
    session_context::NextAgent,
};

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
                finish_duplicate_session(&state, &auth, source, &copy, &selection, &none, &folder)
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

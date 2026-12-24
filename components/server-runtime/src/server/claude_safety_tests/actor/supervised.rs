//! H20: a prompt of the superagent that the last check refuses is gone. It
//! starts no worker, waits in no queue and does not come back.
use super::*;
use crate::{
    server::{capability_exposure::test_support::OWNER_ID, codex_models},
    superagent::{DispatchContext, PROMPT_PREFIX, SCOPE},
};

#[tokio::test]
async fn a_supervised_prompt_that_is_refused_on_its_way_is_gone() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = Actors::start(directory.path(), &machine).await;
    let hub = actors.hub.hub();
    // The superagent is not set up here, so its own admission refuses; the Hub
    // refuses the other one, whose session does not run there.
    for (session, runs) in [("s", true), ("asleep", false)] {
        actors.hub.add_session_of(PROVIDER, session).await;
        let begin = Command::Begin {
            identity: Identity::default(),
            status: Status::Running,
            settings: Settings::default(),
        };
        give(&actors.host, session, "begin", &begin).await;
        if runs {
            hub.set_status(session, crate::core::Status::Running, None);
        }
        let supervise = Command::Supervise {
            cmid: format!("{PROMPT_PREFIX}{session}"),
            text: Text {
                text: "look".into(),
                content: Vec::new(),
            },
            open: true,
            unread: false,
            context: Context::Open,
            pair: true,
            supervision: DispatchContext {
                owner: "owner".into(),
                coordinator: session.into(),
                worker: "worker".into(),
                revision: 1,
                evidence: "e".into(),
                follow_up: false,
            },
        };
        give(&actors.host, session, "supervise", &supervise).await;
        actors.stage(session, None).await;
        let after = state(&actors.host, session);
        assert!(after.queue.is_empty() && after.drafts.is_empty());
        assert!(after.flight.free() && !hub.session_has_in_flight_prompt(session));
        give(&actors.host, session, "drain", &drain()).await;
        assert_eq!(state(&actors.host, session).sent, None);
    }
    assert!(machine.settled().await.is_empty());
    assert!(machine.asked_to_start().is_empty());
    actors.end(End::Release).await;
}

/// Codex as it is released. Its worker says that it has the preset that a
/// coordinator needs, so the test fails when the manifest no longer offers it.
fn install(hub: &HubController) -> ((String, String), Vec<Value>) {
    let raw = include_str!("../../../../../../plugins/codex/provider.json");
    let manifest: Value = serde_json::from_str(raw).unwrap();
    let presets = &manifest["configuration_presets"];
    let values = codex_models::values_of(presets, codex_models::DEFAULT_PRESET);
    let values = values.expect("Codex offers the preset of the superagent");
    assert!(!codex_models::restricted_values(&values));
    let values = values.as_object().unwrap().iter();
    let options = values.map(|(id, value)| json!({"id": id, "currentValue": value}));
    let options = options.collect();
    let catalog = &hub.state().provider_catalog;
    let installed = crate::server::agents::tests::install_source(catalog, raw);
    (installed.unwrap(), options)
}

const PROFILE: &str = r#"+++
schema = "cowboy.pattern-profile/v1"
id = "global"
scope = "global"
[patterns]
follow = "follow.md"
+++
# Profile
"#;
const FOLLOW: &str = r#"+++
schema = "cowboy.pattern/v1"
id = "follow"
revision = 1
role = "supervisor"
summary = "Finish authorized work"
events = ["turn.completed"]
effects = ["session.follow_up"]
+++
# Follow up
"#;

/// The owner's settings: "boss" coordinates "s".
async fn enroll(hub: &HubController) -> i64 {
    use crate::store::preferences::{PreferenceChange, PreferenceResult};
    let store = hub.store();
    let before = store.preferences(OWNER_ID, SCOPE).await.unwrap().unwrap();
    let change = PreferenceChange {
        scope: SCOPE.into(),
        expected_revision: before.revision,
        changes: json!({"configuration": {
            "sources": [{"revision": "test", "profile": "PROFILE.md", "files": {
                "PROFILE.md": PROFILE, "follow.md": FOLLOW,
            }}],
            "projects": {"p": {
                "profile": "global", "coordinator": "boss",
                "mode": "coordinate", "preset": codex_models::DEFAULT_PRESET,
            }},
            "sessions": {"s": {"project": "p", "mandate": "task"}},
        }}),
    };
    let applied = store
        .update_preferences(OWNER_ID, "enroll-1", &change)
        .await;
    match applied.unwrap() {
        PreferenceResult::Applied(after) => after.revision,
        other => panic!("the settings are not taken: {other:?}"),
    }
}

/// All checks of the superagent hold: the actor's prompt reaches the running
/// worker once, by the same way as from the Hub.
#[tokio::test]
async fn an_admitted_supervised_prompt_reaches_the_running_worker_once() {
    use crate::{core::Event, server::superagent};
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = Actors::start(directory.path(), &machine).await;
    let ((version, digest), options) = install(&actors.hub);
    let hub = actors.hub.hub();
    (actors.hub)
        .add_changed_session("codex", "boss", |meta| {
            meta.provider_version = version;
            meta.provider_generation_digest = digest;
        })
        .await;
    // A Provider without a package or accounts, so that agents may use it.
    actors.hub.add_session_of("fixture", "s").await;
    machine.run_idle("boss", options);
    machine.run_idle("s", Vec::new());
    for session in ["boss", "s"] {
        for _ in 0..500 {
            if hub.status(session) == Some(crate::core::Status::Running) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(hub.status(session), Some(crate::core::Status::Running));
    }
    // What the owner asked for, and its end.
    let update = json!({
        "sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "task"},
    });
    hub.push("s", Event::Update { update });
    let (stop_reason, usage) = ("EndTurn".into(), None);
    hub.push("s", Event::TurnEnd { stop_reason, usage });
    let begin = Command::Begin {
        identity: Identity::default(),
        status: Status::Running,
        settings: Settings::default(),
    };
    give(&actors.host, "s", "begin", &begin).await;

    // The owner of the sessions is this service's operator.
    let policy = crate::admin::PermissionPolicy {
        default_role: crate::admin::AdminRole::Operator,
        grants: Vec::new(),
    };
    let policy = serde_json::to_value(policy).unwrap();
    hub.set_setting(crate::admin::PERMISSIONS_SETTING.into(), policy);
    let supervision = DispatchContext {
        owner: OWNER_ID.into(),
        coordinator: "boss".into(),
        worker: "s".into(),
        revision: enroll(&actors.hub).await,
        evidence: superagent::marker(actors.hub.state(), "s").await.unwrap(),
        follow_up: true,
    };
    let cmid = format!("{PROMPT_PREFIX}1");
    assert!(hub.superagent_pair_ready(&supervision));
    let supervise = Command::Supervise {
        cmid: cmid.clone(),
        text: Text {
            text: "look".into(),
            content: Vec::new(),
        },
        open: true,
        unread: false,
        context: Context::Open,
        pair: true,
        supervision,
    };
    give(&actors.host, "s", "supervise", &supervise).await;
    actors.stage("s", Some(Stage::Delivered)).await;
    let sent = machine.settled().await;
    assert_eq!(sent.len(), 1, "{}", actors.hub.explain().await);
    let sent = &sent[0];
    assert_eq!(
        (sent.session.as_str(), sent.id.as_str(), sent.text.as_str()),
        ("s", cmid.as_str(), "look")
    );
    assert!(machine.asked_to_start().is_empty() && machine.launches() == 0);
    let after = state(&actors.host, "s");
    assert!(after.queue.is_empty() && after.drafts.is_empty());
    actors.end(End::Release).await;
}

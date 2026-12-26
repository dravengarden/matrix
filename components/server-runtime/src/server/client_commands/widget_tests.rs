//! A click in a widget is a prompt of an actor's session. The Controller gives it
//! again after a restart, or when the person clicks again, until the transcript
//! shows it. That must never send it twice.
use super::*;
use crate::server::session_actor::sought;

const CLICK: &str = "widget-click";

async fn click(desk: &Desk) -> Admission {
    let text = ("Yes, go on".to_owned(), Vec::new());
    let (state, cmid) = (&desk.fixture.state, Some(CLICK.to_owned()));
    let person = RequestCaller::Person;
    super::super::submit(state, &person, ACTOR, text, cmid, Place::Back).await
}

fn epoch(desk: &Desk) -> u64 {
    desk.state().sent.unwrap().epoch
}

fn returned(epoch: u64) -> Rule {
    Rule::Returned {
        epoch,
        keeps_request: false,
        passes: false,
        reason: None,
    }
}

async fn pause(desk: &mut Desk, on: bool) {
    let pause = json!({"type": "set_paused", "paused": on});
    assert!(desk.ask(ACTOR, &pause).await);
}

async fn on_one(desk: &mut Desk, command: &str, list: &str) {
    let ids = desk.ids(ACTOR, list);
    assert_eq!(ids.len(), 1);
    let command = json!({"type": command, "id": ids[0], "cmid": "by-hand"});
    assert!(desk.ask(ACTOR, &command).await);
}

/// What may have become of the prompt of a click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fate {
    Waits,
    OnItsWay,
    Removed,
    RemovedAfterItCameBack,
    Draft,
    Unconfirmed,
    Parked,
    Over,
}

const FATES: [Fate; 8] = [
    Fate::Waits,
    Fate::OnItsWay,
    Fate::Removed,
    Fate::RemovedAfterItCameBack,
    Fate::Draft,
    Fate::Unconfirmed,
    Fate::Parked,
    Fate::Over,
];

async fn bring_about(desk: &mut Desk, fate: Fate) {
    let waits = matches!(fate, Fate::Waits | Fate::Removed | Fate::Draft);
    pause(desk, waits).await;
    assert_eq!(click(desk).await, Admission::Accepted);
    match fate {
        Fate::Waits | Fate::OnItsWay => {}
        Fate::Removed => on_one(desk, "remove_queued", "queue").await,
        Fate::RemovedAfterItCameBack => {
            pause(desk, true).await;
            desk.worker(returned(epoch(desk))).await;
            on_one(desk, "remove_queued", "queue").await;
        }
        Fate::Draft => on_one(desk, "queued_to_draft", "queue").await,
        Fate::Unconfirmed => {
            let epoch = epoch(desk);
            desk.worker(Rule::Unconfirmed { epoch }).await;
        }
        Fate::Parked => {
            let epoch = epoch(desk);
            desk.worker(Rule::Unconfirmed { epoch }).await;
            let absent = sought(ACTOR, 1, &desk.state().sent.unwrap());
            desk.worker(Rule::NoTrace {
                epoch,
                own: absent.clone(),
                absent,
            })
            .await;
        }
        Fate::Over => {
            let epoch = epoch(desk);
            desk.worker(Rule::Delivered {
                epoch,
                from_seq: None,
            })
            .await;
            let turn = "turn-1".to_owned();
            desk.worker(Rule::TurnStarted { turn: turn.clone() }).await;
            desk.shows(CLICK).await;
            let turn = Some(turn);
            desk.worker(Rule::TurnEnded { turn, normal: true }).await;
        }
    }
    // Whatever waits may leave now, so that a second one would be seen.
    pause(desk, false).await;
}

/// How often the click is queued, a draft, or on its way.
fn copies(state: &State) -> usize {
    let sent = state.sent.as_ref().map(|sent| &sent.item);
    let items = state.queue.iter().chain(&state.drafts).chain(sent);
    items
        .filter(|item| item.cmid.as_deref() == Some(CLICK))
        .count()
}

#[tokio::test]
async fn a_click_that_is_given_again_never_sends_twice() {
    for provider in ["codex", "claude-code"] {
        for fate in FATES {
            let mut desk = Desk::new(provider).await;
            bring_about(&mut desk, fate).await;
            let before = desk.state();
            let gone = matches!(
                fate,
                Fate::Removed | Fate::RemovedAfterItCameBack | Fate::Over
            );
            assert_eq!(copies(&before), usize::from(!gone), "{provider} {fate:?}");
            let effects = desk.scalar("SELECT count(*) FROM effects");
            for _ in 0..3 {
                let answer = click(&desk).await;
                assert_eq!(answer, Admission::Repeated, "{provider} {fate:?}");
            }
            desk.drain().await;
            assert_eq!(desk.state(), before, "{provider} {fate:?}");
            let now = desk.scalar("SELECT count(*) FROM effects");
            assert_eq!(now, effects, "{provider} {fate:?}");
            assert!(desk.left.try_recv().is_err(), "the Hub sent it instead");
            desk.host.shutdown().await.unwrap();
        }
    }
}

use crate::{
    actor_ledger::WriteClass,
    server::session_actor::widgets::{Action, Write},
    store::session_widgets::{
        home::{self, WidgetTables},
        interactions::StoredInteraction,
        order::WidgetAdmission,
    },
};

async fn pending(desk: &mut Desk) -> WidgetAdmission {
    pending_at(desk, chrono::Utc::now().timestamp_millis(), "yes").await
}

async fn pending_at(desk: &mut Desk, at: i64, text: &str) -> WidgetAdmission {
    let ledger = desk.host.ledger();
    ledger.install_core::<WidgetTables>().unwrap();
    ledger
        .core::<WidgetTables, _>(WriteClass::Control, |tx| {
            tx.execute(
                "INSERT INTO core_widgets_moved(singleton,generation,at_ms) VALUES(1,'first',1)",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let command = |action| {
        Command::Widget(Box::new(Write {
            movement: "first".into(),
            admitted: 0,
            action,
        }))
    };
    desk.tell(&command(Action::Publish {
        id: "w".into(),
        document: json!({"title":"Continue?"}),
    }))
    .await;
    desk.tell(&command(Action::Click {
        id: "w".into(),
        record: StoredInteraction {
            cmid: CLICK.into(),
            revision: 1,
            node_id: "n".into(),
            group_key: "n".into(),
            signature: "seen".into(),
            labels: vec!["yes".into()],
            message: text.into(),
            created_at_ms: at,
        },
    }))
    .await;
    let clicks = desk
        .host
        .ledger()
        .read(|db| home::undelivered(db, 0))
        .unwrap();
    assert_eq!(clicks.len(), 1);
    crate::store::session_widgets::sequence::recovered(&clicks[0], "first")
}

async fn recover(state: &Arc<AppState>, admission: &WidgetAdmission) -> bool {
    super::super::recover_widget(state, admission, "yes".into(), CLICK.into()).await
}

fn one_prompt(host: &Host) {
    assert_eq!(copies(&state_of(host, ACTOR)), 1);
    assert_eq!(host.scalar("SELECT count(*) FROM effects"), 1);
    assert!(
        host.ledger()
            .read(|db| home::undelivered(db, 0))
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn a_home_click_recovers_once_through_the_actor() {
    let mut desk = Desk::new("codex").await;
    let admission = pending(&mut desk).await;
    for _ in 0..2 {
        assert!(recover(&desk.fixture.state, &admission).await);
        one_prompt(&desk.host);
    }
}

#[tokio::test]
async fn a_home_click_respects_stop_pause_and_provider_fence() {
    for hold in ["stop", "pause", "fence"] {
        let mut desk = Desk::new("codex").await;
        let admission = pending(&mut desk).await;
        match hold {
            "stop" => {
                desk.both(Status::Busy, None, stop::Reason::Other).await;
                desk.worker(Rule::AskStop {
                    by: crate::matrix_session_rules::session::Origin::Owner,
                })
                .await;
                assert!(desk.state().stop_asked);
            }
            "pause" => pause(&mut desk, true).await,
            _ => {
                let key = provider_fence_key_for_session(desk.hub(), ACTOR).unwrap();
                desk.fixture
                    .state
                    .plugin_lifecycle_fences
                    .write()
                    .insert(key, crate::server::PluginFenceState::Uninstalling);
            }
        }
        let effects = desk.scalar("SELECT count(*) FROM effects");
        let parked = hold != "fence";
        assert_eq!(
            recover(&desk.fixture.state, &admission).await,
            parked,
            "{hold}"
        );
        let state = desk.state();
        assert!(state.sent.is_none() && state.queue.is_empty());
        if parked {
            assert_eq!(state.drafts.len(), 1);
            assert_eq!(desk.value(ACTOR)["drafts"][0]["text"], "yes");
            assert_eq!(state.stop_asked, hold == "stop");
            assert_eq!(state.is_paused(), hold == "pause");
        } else {
            assert!(state.drafts.is_empty());
        }
        assert_eq!(
            desk.scalar("SELECT count(*) FROM effects"),
            effects,
            "{hold}"
        );
        assert_eq!(
            desk.host
                .ledger()
                .read(|db| home::undelivered(db, 0))
                .unwrap()
                .len(),
            usize::from(!parked)
        );
    }
}

#[tokio::test]
async fn an_expired_widget_click_is_a_full_text_owner_only_draft() {
    let mut desk = Desk::new("codex").await;
    let text = "First line\nKeep the whole decision ✓ ".repeat(200);
    let at = chrono::Utc::now().timestamp_millis() - 25 * HOUR;
    let admission = pending_at(&mut desk, at, &text).await;
    for _ in 0..2 {
        assert!(
            super::super::recover_widget(
                &desk.fixture.state,
                &admission,
                text.clone(),
                CLICK.into(),
            )
            .await
        );
        assert_eq!(desk.ids(ACTOR, "drafts").len(), 1);
        assert_eq!(desk.value(ACTOR)["drafts"][0]["text"], text);
        assert!(desk.state().queue.is_empty() && desk.state().sent.is_none());
    }
    assert!(
        desk.host
            .ledger()
            .read(|db| home::undelivered(db, 0))
            .unwrap()
            .is_empty()
    );
    let id = desk.ids(ACTOR, "drafts").remove(0);
    assert!(id.starts_with("recovery-"));
    let send = |cmid: &str| json!({"type":"activate_draft", "id":id, "cmid":cmid});
    desk.ask_as(ACTOR, &RequestCaller::Automation, &send("automatic"))
        .await;
    assert_eq!(desk.scalar("SELECT count(*) FROM effects"), 0);
    assert_eq!(desk.value(ACTOR)["drafts"][0]["text"], text);
    assert!(desk.ask(ACTOR, &send("by-hand")).await);
    assert!(desk.ids(ACTOR, "drafts").is_empty());
    assert_eq!(desk.scalar("SELECT count(*) FROM effects"), 1);
    desk.host.shutdown().await.unwrap();
}

const SAVED: &str = "MATRIX_TEST_WIDGET_ACTOR_HOME";

async fn reopened(path: &std::path::Path) -> (Fixture, Arc<Host>, mpsc::Receiver<DispatchReq>) {
    let fixture = document_fixture().await;
    add(&fixture, ACTOR, "codex", ACCOUNT).await;
    let hub = &fixture.state.hub;
    hub.mark_session(ACTOR, SessionMark::Moved);
    let (tx, left) = mpsc::channel(8);
    hub.set_dispatch_tx(tx);
    let host = ledger(path, hub).await;
    let commands = Commands::new(Arc::clone(&host), SCOPE.into(), hub.clone());
    assert!(
        fixture
            .state
            .session_maintenance
            .commands
            .install(Arc::new(commands))
    );
    Reports::new(Arc::clone(&host), SCOPE.into(), hub.clone())
        .show_all()
        .unwrap();
    (fixture, host, left)
}

#[tokio::test]
#[ignore = "killed before or after the widget recovery commit"]
async fn widget_recovery_child() {
    let Some(path) = std::env::var_os(SAVED) else {
        return;
    };
    let (fixture, host, _left) = reopened(std::path::Path::new(&path)).await;
    let clicks = host.ledger().read(|db| home::undelivered(db, 0)).unwrap();
    let admission = crate::store::session_widgets::sequence::recovered(&clicks[0], "first");
    super::super::recover_widget(
        &fixture.state,
        &admission,
        clicks[0].message.clone(),
        clicks[0].cmid.clone(),
    )
    .await;
    panic!("recovery returned without the kill");
}

async fn kill_recovery(desk: Desk, point: &str) -> tempfile::TempDir {
    use std::os::unix::process::ExitStatusExt as _;
    let dir = tempfile::tempdir().unwrap();
    desk.host.shutdown().await.unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir(&home).unwrap();
    copy(desk._ledger.path(), &home);
    drop(desk);

    let (_, module) = module_path!().split_once("::").unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            &format!("{module}::widget_recovery_child"),
            "--exact",
            "--ignored",
        ])
        .env(SAVED, &home)
        .env("TMPDIR", dir.path())
        .env(
            crate::store::preferences::faults::KILL_AT,
            format!("{point} {CLICK}"),
        )
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(9));
    dir
}

#[tokio::test]
async fn a_home_click_survives_a_kill_between_commit_and_answer() {
    let mut desk = Desk::new("codex").await;
    let admission = pending(&mut desk).await;
    let dir = kill_recovery(desk, "after").await;
    let (fixture, host, _left) = reopened(&dir.path().join("home")).await;
    one_prompt(&host);
    assert!(recover(&fixture.state, &admission).await);
    one_prompt(&host);
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_paused_click_survives_a_crash_past_the_send_window_as_unsent() {
    let mut desk = Desk::new("codex").await;
    let text = "My full decision\nincluding the second line";
    let at = chrono::Utc::now().timestamp_millis() - 25 * HOUR;
    pending_at(&mut desk, at, text).await;
    pause(&mut desk, true).await;
    let dir = kill_recovery(desk, "before").await;
    let (fixture, host, mut left) = reopened(&dir.path().join("home")).await;
    assert!(state_of(&host, ACTOR).is_paused());
    let mut clicks = host.ledger().read(|db| home::undelivered(db, 0)).unwrap();
    assert_eq!(clicks.len(), 1);
    let click = clicks.pop().unwrap();
    let admission = crate::store::session_widgets::sequence::recovered(&click, "first");
    assert!(
        super::super::recover_widget(&fixture.state, &admission, click.message, click.cmid).await
    );
    let Some(Outbound::SyncPatch { value, .. }) = fixture.state.hub.queue_resync(ACTOR) else {
        panic!("no visible drafts");
    };
    assert_eq!(value["queue"], json!([]));
    let drafts = value["drafts"].as_array().unwrap();
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0]["text"], text);
    assert!(
        drafts[0]["id"]
            .as_str()
            .unwrap()
            .starts_with("recovery-held-widget-")
    );
    assert_eq!(drafts[0]["cmid"], format!("recovery-{CLICK}"));
    assert!(state_of(&host, ACTOR).is_paused());
    assert_eq!(host.scalar("SELECT count(*) FROM effects"), 0);
    assert!(left.try_recv().is_err());
    host.shutdown().await.unwrap();
}

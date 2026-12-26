//! What the Hub sees of a worker reaches the actor of its session.
use tokio::sync::{mpsc, watch};

use super::*;
use crate::{
    core::{
        ActorWay, DispatchReq, Hub, RESTART_DETAIL, SessionMark, SessionOrigin,
        SessionRegistration, Status as Seen,
    },
    matrix_session_rules::session::Stage,
    provider_account::ProviderAccountId,
    runtime_router::RuntimeRouter,
    server::session_actor::{
        evidence::{Evidence, Sources},
        reports::{Reports, supervise},
    },
    superagent::{DispatchContext, PROMPT_PREFIX},
};

const SCOPE: &str = "owner/session";

/// A Hub whose dispatcher runs, but takes nothing of its own here.
fn hub(sessions: &[&str]) -> (Hub, mpsc::Receiver<DispatchReq>) {
    hub_on(sessions, "host-a")
}

fn hub_on(sessions: &[&str], machine: &str) -> (Hub, mpsc::Receiver<DispatchReq>) {
    let hub = Hub::new();
    let (tx, rx) = mpsc::channel(8);
    hub.set_dispatch_tx(tx);
    for id in sessions {
        hub.create_session(SessionRegistration {
            id: (*id).into(),
            provider: "codex".into(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: ProviderAccountId::default(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: machine.into(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: "/tmp".into(),
            title: (*id).into(),
            origin: SessionOrigin::Web,
            system: false,
            owner_user_id: Some("owner".into()),
            owner_username: None,
        });
        hub.set_status(id, Seen::Running, None);
        hub.mark_session(id, SessionMark::Moved);
    }
    (hub, rx)
}

async fn shown(path: &Path, hub: &Hub) -> Result<Arc<Host>> {
    let host = open(path).await?;
    let actor = SessionActor::new(host.cas().clone()).shown_in(hub.clone());
    let host = host.with_rust_actor(actor);
    host.ledger().install_core::<SessionTables>()?;
    Ok(Arc::new(host))
}

fn begin() -> Command {
    Command::Begin {
        identity: Identity::default(),
        status: Status::Running,
        settings: Settings::default(),
    }
}

fn reports(host: &Arc<Host>, hub: &Hub) -> Reports<Backend, Executor> {
    Reports::new(Arc::clone(host), SCOPE.into(), hub.clone())
}

/// Everything the Hub has said until now.
async fn bring(reports: Reports<Backend, Executor>) {
    let (_stop, stopped) = watch::channel(true);
    reports.run(stopped).await;
}

fn wakeup() -> Command {
    let rule = Rule::Submit {
        new: New {
            kind: Kind::Timer,
            ..new("w", Some("w"))
        },
        origin: Some(Origin::Automation),
        by: Origin::controller("wakeup"),
        front: false,
        managed: false,
    };
    command(rule, Some("wake"))
}

/// Somebody stops a turn, and the Controller restarts before the worker says
/// that it ended.
#[tokio::test]
async fn a_stop_that_the_restart_overtook_still_holds() -> Result<()> {
    for stopped in [false, true] {
        let dir = tempdir()?;
        let (first, _rx) = hub(&[S]);
        let host = shown(dir.path(), &first).await?;
        give(&host, "request/begin", &begin()).await?;
        let heard = reports(&host, &first);
        let epoch = sent(give(&host, "wake", &wakeup()).await?).unwrap();
        first.set_status(S, Seen::Busy, None);
        if stopped {
            first.note_stop_asked(S);
        }
        bring(heard).await;
        let seen = state(&host);
        assert_eq!((seen.status, seen.stop_asked), (Status::Busy, stopped));
        host.shutdown().await?;
        drop(host);

        let (second, _rx) = hub(&[S]);
        let host = shown(dir.path(), &second).await?;
        second.show_actor(S, None);
        let heard = reports(&host, &second);
        second.set_status(S, Seen::Interrupted, Some(RESTART_DETAIL.into()));
        bring(heard).await;
        give(&host, "worker/back", &command(returned(epoch), None)).await?;
        let seen = state(&host);
        assert_eq!((seen.cut_off(), seen.stop_asked), (!stopped, stopped));

        let retry = Rule::Drain {
            by: Drain::Retry,
            row: None,
            revive: true,
        };
        let left = sent(give(&host, "drain/1", &command(retry, None)).await?);
        assert_eq!(left.is_some(), !stopped);
        if stopped {
            let send = Rule::SendNow {
                id: "w".into(),
                by: Origin::Owner,
                command: None,
            };
            let left = sent(give(&host, "client/now", &command(send, None)).await?);
            assert!(left.is_some(), "a person sends it");
        }
        check(&host);
        host.shutdown().await?;
    }
    Ok(())
}

/// The queue goes on with the report itself, but not while no dispatcher runs.
#[tokio::test]
async fn the_next_prompt_leaves_when_the_hub_sees_the_turn_end() -> Result<()> {
    for open in [true, false] {
        let dir = tempdir()?;
        let (hub, rx) = hub(&[S]);
        let host = shown(dir.path(), &hub).await?;
        give(&host, "request/begin", &begin()).await?;
        let epoch = sent(give(&host, "client/a", &submit("a", "a", "a")).await?).unwrap();
        give(&host, "client/b", &submit("b", "b", "b")).await?;
        give(
            &host,
            "worker/1",
            &command(
                Rule::Delivered {
                    epoch,
                    from_seq: None,
                },
                None,
            ),
        )
        .await?;
        assert_eq!(stored(&host, "a").unwrap()["text"], "a");
        let heard = reports(&host, &hub);
        let origin = crate::prompt_origin::DeliveryOrigin::Owner;
        hub.record_prompt_dispatch(S, "a".into(), origin.clone(), origin, 1);
        hub.set_status(S, Seen::Busy, None);
        hub.note_turn_started(S, "t");
        let update = json!({
            "sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "a"},
        });
        hub.push_tagged(S, crate::core::Event::Update { update }, Some("a".into()));
        hub.end_turn(S, Some("t"), true);
        hub.set_status(S, Seen::Running, None);
        let rx = open.then_some(rx);
        let (stop, stopped) = watch::channel(false);
        let task = tokio::spawn(heard.run(stopped));
        for _ in 0..500 {
            if stored(&host, "a").is_none() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        stop.send_replace(true);
        task.await?;
        let seen = state(&host);
        assert_eq!(stored(&host, "a"), None, "the agent has shown it");
        assert_eq!(seen.sent.is_some(), open);
        assert_eq!(seen.queue.len(), usize::from(!open));
        assert_eq!(
            hub.actor_view(S).map(|view| view.queue.len()),
            Some(seen.queue.len())
        );
        check(&host);
        drop(rx);
        host.shutdown().await?;
    }
    Ok(())
}

/// One session whose reports are not taken waits alone, and hears them later in
/// their order.
#[tokio::test]
async fn a_report_that_fails_is_brought_again_and_holds_only_its_session() -> Result<()> {
    let dir = tempdir()?;
    let (hub, _rx) = hub(&[S, "s2"]);
    let host = shown(dir.path(), &hub).await?;
    give_to(&host, "s2", "request/begin", &begin()).await?;
    // The ledger does not know that this one moves.
    hub.show_actor(S, None);
    let (stop, stopped) = watch::channel(false);
    let task = tokio::spawn(reports(&host, &hub).run(stopped));
    for id in [S, "s2"] {
        hub.set_status(id, Seen::Busy, None);
        hub.set_status(id, Seen::Crashed, Some("boom".into()));
    }
    let status = |id: &str| {
        let state = host.actor_state(&format!("session:{id}"), SCOPE).unwrap()?;
        let state = snapshot::decode::<Session>(state.to_string().as_bytes()).unwrap();
        Some((state.status, state.stop.failed))
    };
    let until = async |id: &str| {
        let crashed = Some((Status::Crashed, true));
        for _ in 0..1_000 {
            if status(id) == crashed {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("{id}: {:?}", status(id));
    };
    until("s2").await;
    assert_eq!(status(S), None);
    give(&host, "request/begin", &begin()).await?;
    until(S).await;
    stop.send_replace(true);
    task.await?;
    host.shutdown().await?;
    Ok(())
}

/// H20, with the word of the Hub about the other session.
#[tokio::test]
async fn a_supervised_prompt_leaves_only_while_its_peer_takes_part() -> Result<()> {
    let dir = tempdir()?;
    let (hub, _rx) = hub(&[S, "worker"]);
    let host = shown(dir.path(), &hub).await?;
    give(&host, "request/begin", &begin()).await?;
    let context = DispatchContext {
        owner: "owner".into(),
        coordinator: S.into(),
        worker: "worker".into(),
        revision: 1,
        evidence: "e".into(),
        follow_up: false,
    };
    let ask = |cmid: &str| {
        let prompt = (format!("{PROMPT_PREFIX}{cmid}"), "look".to_owned());
        supervise(&host, SCOPE, &hub, prompt, context.clone())
    };
    hub.set_paused("worker", true);
    assert!(!ask("1").await?);
    hub.set_paused("worker", false);
    // The peer has an actor of its own, which nobody has read yet.
    hub.show_actor("worker", None);
    assert!(!ask("1").await?);
    let view = |queued, paused| crate::core::ActorView {
        queue: vec![None; queued],
        paused,
        ..Default::default()
    };
    for busy in [view(1, false), view(0, true)] {
        hub.show_actor("worker", Some(busy));
        assert!(!ask("1").await?);
    }
    assert_eq!(state(&host).sent, None);
    hub.show_actor("worker", Some(view(0, false)));
    assert!(ask("1").await?);
    let payload = host.ledger().read(|db| {
        let sql = "SELECT CAST(payload AS TEXT) FROM effects";
        Ok(db.query_row(sql, [], |row| row.get::<_, String>(0))?)
    })?;
    assert!(payload.contains("\"coordinator\":\"s1\""), "{payload}");
    // Nobody may ask twice for one, and a second one does not wait.
    assert!(ask("1").await.is_err());
    assert!(!ask("2").await?);
    assert!(state(&host).queue.is_empty());
    check(&host);
    host.shutdown().await?;
    Ok(())
}

/// After a start the Hub's readers know the queues before anybody decides.
#[tokio::test]
async fn a_new_process_shows_every_queue_before_it_decides() -> Result<()> {
    let dir = tempdir()?;
    let (first, _rx) = hub(&[S, "s2"]);
    let host = shown(dir.path(), &first).await?;
    for id in [S, "s2"] {
        give_to(&host, id, "request/begin", &begin()).await?;
    }
    for id in ["a", "b", "c"] {
        let op = format!("client/{id}");
        give(&host, &op, &submit(id, id, id)).await?;
    }
    host.shutdown().await?;
    drop(host);

    let (second, _rx) = hub(&[S, "s2", "s3"]);
    let host = shown(dir.path(), &second).await?;
    assert!(!second.session_has_pending_prompt_or_queue(S));
    reports(&host, &second).show_all()?;
    for id in [S, "s2"] {
        assert_eq!(second.actor_view(id), first.actor_view(id), "{id}");
        assert!(second.actor_view(id).is_some(), "{id}");
    }
    let info = second.session_info(S).unwrap();
    assert_eq!((info.queue_count, info.drafts_count), (2, 0));
    // The first one was on its way.
    assert!(second.session_has_in_flight_prompt(S));
    assert!(!second.session_has_pending_prompt_or_queue("s2"));
    assert!(!second.is_actor_session("s3"));
    host.shutdown().await?;
    Ok(())
}

/// What the worker did while no report reached the ledger.
#[derive(Clone, Copy, Debug)]
struct Missed {
    /// The Machine's word on the prompt, before the process ended.
    heard: Option<bool>,
    /// The agent showed the prompt.
    echoed: bool,
    /// The worker still runs its turn.
    runs: bool,
}

/// The process ends before the ledger takes its reports. The next one finds the
/// worker as it is: a missed end of a turn does not block the queue for ever, and
/// a prompt counts as arrived only if somebody has seen it.
#[tokio::test]
async fn reports_lost_with_the_process_are_made_up_for_after_the_start() -> Result<()> {
    let every = [Some(true), Some(false), None]
        .into_iter()
        .flat_map(|heard| {
            [(true, false), (false, false), (true, true), (false, true)].map(|(echoed, runs)| {
                Missed {
                    heard,
                    echoed,
                    runs,
                }
            })
        });
    for case in every {
        let Missed {
            heard,
            echoed,
            runs,
        } = case;
        let dir = tempdir()?;
        let (first, _rx) = hub_on(&[S], "local");
        let host = shown(dir.path(), &first).await?;
        give(&host, "request/begin", &begin()).await?;
        let epoch = sent(give(&host, "client/a", &submit("a", "a", "a")).await?).unwrap();
        give(&host, "client/b", &submit("b", "b", "b")).await?;
        let word = match heard {
            Some(true) => Some(Rule::Delivered {
                epoch,
                from_seq: None,
            }),
            Some(false) => Some(Rule::Unconfirmed { epoch }),
            // The lane still decides, and nothing else may.
            None => None,
        };
        if let Some(word) = word {
            give(&host, "worker/1", &command(word, None)).await?;
        }
        let busy = Rule::StatusChanged {
            to: Status::Busy,
            reason: crate::matrix_session_rules::stop::Reason::Other,
            by_restart: false,
        };
        give(&host, "worker/2", &command(busy, None)).await?;
        host.shutdown().await?;
        drop(host);

        let (second, _rx) = hub_on(&[S], "local");
        let origin = crate::prompt_origin::DeliveryOrigin::Owner;
        second.record_prompt_dispatch(S, "a".into(), origin.clone(), origin, 1);
        if echoed {
            let update = json!({
                "sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "a"},
            });
            second.push_tagged(S, crate::core::Event::Update { update }, Some("a".into()));
        }
        if runs {
            second.adopt_worker_pending_prompt(S);
            second.note_turn_started(S, "t");
            second.set_status(S, Seen::Busy, None);
        }
        let host = shown(dir.path(), &second).await?;
        let told = reports(&host, &second);
        told.show_all()?;
        let (stop, stopped) = watch::channel(false);
        let task = tokio::spawn(told.run(stopped));
        let router = RuntimeRouter::new();
        let sources = Sources {
            hub: &second,
            store: None,
            router: &router,
        };
        let mut evidence = Evidence::default();
        // Hears when the actor has taken every report before it. This one is for
        // no generation of the session, so it changes nothing itself.
        let taken = async || {
            let nobodys = ActorWay {
                generation: u64::MAX,
                epoch: 0,
                sought: Vec::new(),
                origin: crate::prompt_origin::DeliveryOrigin::Owner,
                stage: Stage::Unconfirmed,
                item: String::new(),
            };
            let heard = second.settle_actor_prompt(S, &nobodys, &nobodys.sought, false);
            let patience = std::time::Duration::from_secs(60);
            tokio::time::timeout(patience, heard)
                .await
                .expect("the reports are never taken")
                .expect("nobody takes the reports");
        };
        // A Machine that has not said everything yet decides nothing.
        let before = state(&host);
        assert!(!evidence.settle(&sources, |_| false).await);
        taken().await;
        assert_eq!(state(&host), before, "{case:?}");
        let look = async |evidence: &mut Evidence| {
            for _ in 0..10 {
                evidence.settle(&sources, |_| true).await;
                taken().await;
            }
        };
        look(&mut evidence).await;
        if runs {
            let seen = state(&host);
            // The agent has shown an accepted one, so its text goes before its turn ends.
            let gone = echoed && heard == Some(true);
            let sent = before.sent.clone().filter(|_| !gone);
            assert_eq!(seen.sent, sent, "{case:?}: its turn runs");
            assert_eq!(stored(&host, "a").is_none(), gone, "{case:?}");
            assert!(!seen.flight.free(), "{case:?}: its turn runs");
            assert_eq!(seen.queue.len(), 1, "{case:?}: the next one waits");
            assert_eq!(seen.status, Status::Busy);
            second.end_turn(S, Some("t"), true);
            second.set_status(S, Seen::Running, None);
            look(&mut evidence).await;
        }
        let seen = state(&host);
        let name = |stage: &str| ("a".to_owned(), stage.to_owned());
        match heard {
            None => {
                let stage = seen.sent.as_ref().map(|sent| sent.stage);
                assert_eq!(stage, Some(Stage::Leaving));
                assert_eq!(seen.drafts.len(), 0, "{case:?}");
            }
            // The end of its turn does not say that the agent had it.
            Some(_) if echoed => {
                assert_eq!(stages(&host)[0], name("ended"), "{case:?}");
                assert!(seen.drafts.is_empty(), "{case:?}");
            }
            Some(_) => {
                assert_eq!(stages(&host)[0], name("parked"), "{case:?}");
                assert_eq!(seen.drafts.len(), 1, "{case:?}");
            }
        }
        assert_eq!(seen.status, Status::Running, "{case:?}");
        if heard.is_some() {
            // The queue is not blocked, and "a" is not what leaves.
            let left = seen.sent.is_some() || {
                let retry = Rule::Drain {
                    by: Drain::Retry,
                    row: None,
                    revive: true,
                };
                sent(give(&host, "drain/1", &command(retry, None)).await?).is_some()
            };
            assert!(left, "{case:?}: the queue is blocked: {seen:?}");
            let now = state(&host).sent.unwrap();
            assert_eq!(now.item.cmid.as_deref(), Some("b"), "{case:?}");
        }
        check(&host);
        stop.send_replace(true);
        task.await?;
        host.shutdown().await?;
    }
    Ok(())
}

/// The Hub keeps nothing about a session that is gone for good, and its last
/// reports do not wait for ever.
#[tokio::test]
async fn a_deleted_session_leaves_nothing_behind() -> Result<()> {
    let dir = tempdir()?;
    let (hub, _rx) = hub(&[S, "s2"]);
    let host = shown(dir.path(), &hub).await?;
    for id in [S, "s2"] {
        give_to(&host, id, "request/begin", &begin()).await?;
        hub.set_status(id, Seen::Busy, None);
    }
    let heard = reports(&host, &hub);
    hub.set_status(S, Seen::Running, None);
    assert!(hub.is_actor_session(S));
    // Only the way of a deletion that brings it back first deletes its rows.
    assert!(!hub.delete_session(S) && hub.is_actor_session(S));
    assert!(hub.detach_session(S));
    assert_eq!(hub.actor_sessions(), ["s2"]);
    let (_stop, stopped) = watch::channel(false);
    let task = tokio::spawn(heard.run(stopped));
    // Its actor still ends a turn.
    give(&host, "client/a", &submit("a", "a", "a")).await?;
    assert!(!hub.is_actor_session(S) && hub.actor_view(S).is_none());
    assert_eq!(hub.actor_sessions(), ["s2"]);
    task.abort();
    let _ = task.await;
    host.shutdown().await?;
    Ok(())
}

/// Until the main Store says that the session has moved, a restart may give it
/// back to the Hub, and a prompt that has left would leave again.
#[tokio::test]
async fn an_actor_takes_no_command_before_its_move_is_over() -> Result<()> {
    let dir = tempdir()?;
    let (hub, _rx) = hub(&[S]);
    let host = shown(dir.path(), &hub).await?;
    give(&host, "request/begin", &begin()).await?;
    let before = state(&host);
    for mark in [
        SessionMark::Moving,
        SessionMark::Unavailable("held".to_owned()),
    ] {
        hub.mark_session(S, mark);
        assert!(give(&host, "wake", &wakeup()).await.is_err());
        assert_eq!(state(&host), before);
    }
    hub.unmark_session(S);
    assert!(give(&host, "wake", &wakeup()).await.is_err());
    hub.mark_session(S, SessionMark::Moved);
    assert!(sent(give(&host, "wake", &wakeup()).await?).is_some());
    host.shutdown().await?;
    Ok(())
}

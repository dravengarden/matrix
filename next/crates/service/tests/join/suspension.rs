//! A stalled turn cannot keep the rest of a suspended account working.
use super::*;

const IDLE: &str = "n-idle";
const COLD: &str = "n-cold";

#[tasks::test]
#[ignore = "staged Pack"]
async fn suspension_isolates_a_stalled_turn_and_blocks_prepared_work() -> Result<()> {
    let (lab, link, peer, c, turn) = prompt().await?;
    let service = &lab.service;
    peer.deliver(&link, c, &started(1, &turn), 5).unwrap();
    for id in [IDLE, COLD] {
        link.bind(session(id, None)).unwrap();
        call(service,json!({"tag":"create","session":id,"provider":"fixture","operation":"one","first":"keep me"})).await?;
    }
    unknown(service.reserve(IDLE)?.unwrap().send(&link).await?);
    link.bind(session(IDLE, Some("idle-worker"))).unwrap();
    let mut idle = worker(0);
    idle["session_id"] = json!(IDLE);
    idle["launch"] = json!(session(IDLE, None).launch);
    idle["worker_epoch"] = json!("idle-worker");
    idle["last_runtime_seq"] = json!(0);
    peer.deliver(
        &link,
        c,
        &frame(json!({"type":"snapshot","worker":idle})),
        6,
    )
    .unwrap();
    let ready = frame(
        json!({"type":"worker_event","session_id":IDLE,"worker_epoch":"idle-worker","runtime_seq":1,"event":{"event":"status","state":"running"}}),
    );
    peer.deliver(&link, c, &ready, 7).unwrap();
    service.recover(8).await?;
    let write = service.reserve(IDLE)?.expect("ready prompt");
    let start = service.reserve(COLD)?.expect("new start");
    assert!(matches!(write.request().action, Action::Prompt(_)));
    assert!(matches!(start.request().action, Action::Start));
    let before = peer.commands().len();
    drop(link);
    let adapter = account::adapter(lab.db.clone(), service.clone(), lab.store.clone());
    let authority = adapter.authority();
    let link = Link::new("node".into(), adapter, lab.store.clone());
    idle["last_runtime_seq"] = json!(1);
    let mut active = worker(1);
    active["current_turn_id"] = json!(turn);
    let c = open(&link, &peer, "resume", vec![active.clone(), idle]);
    authority
        .signal(
            "fixture",
            account_authority::Signal {
                name: "suspended".into(),
                group: None,
                login: None,
                for_ms: None,
            },
        )
        .unwrap();

    // Both previews predate the hold and must fail before any durable claim.
    for preview in [write, start] {
        let id = preview.request().attempt.attempt_id.clone();
        assert!(
            matches!(preview.send(&link).await?,Outcome::NotWritten(n) if n.proof.starts_with("waiting-"))
        );
        assert!(lab.db.attempt(&id)?.is_none());
    }
    assert_eq!(peer.commands().len(), before);
    let (stop, rx) = tokio::sync::watch::channel(false);
    let observe = async {
        within(
            std::time::Duration::from_secs(10),
            "the other work goes on while this turn never ends",
            until(|| peer.commands().len() >= before + 2),
        )
        .await;
        stop.send(true).unwrap();
    };
    let (result, ()) = tokio::join!(service.dispatch_until(&link, rx), observe);
    result?;
    for reply in peer.replies() {
        peer.deliver(&link, c, &reply, 9).unwrap();
    }
    service.recover(10).await?;
    let commands = peer.commands();
    let controls = &commands[before..];
    assert_eq!(controls.len(), 2);
    assert!(controls.iter().any(|x| x["command"] == "cancel_turn"
        && x["session_id"] == SESSION
        && x["target"]["worker_epoch"] == "w"
        && x["target"]["turn_id"] == turn));
    assert!(controls.iter().any(|x| x["command"] == "hibernate_session"
        && x["session_id"] == IDLE
        && x["expected_worker_epoch"] == "idle-worker"));
    assert!(lab.state().sessions[IDLE].start.is_none());
    assert!(lab.state().sessions[SESSION].start.is_some());
    assert!(service.reserve(SESSION)?.is_none());
    let h = history(service).await?;
    let issue = &h["summary"]["issue"];
    assert_eq!(issue["state"], "held");
    assert!(
        issue["reason"].as_str().unwrap().contains("cancel"),
        "{issue}"
    );
    drop(authority);
    drop(link);
    let lab = lab.reopen();
    let link = lab.line();
    let c = open(&link, &peer, "reopen", vec![active]);
    lab.service.recover(11).await?;
    assert!(lab.service.reserve(SESSION)?.is_none());
    assert_eq!(history(&lab.service).await?["summary"]["issue"], *issue);
    peer.deliver(&link, c, &ended(2, &turn), 12).unwrap();
    lab.service.recover(13).await?;
    unknown(
        lab.service
            .reserve(SESSION)?
            .expect("hibernate after the delayed end")
            .send(&link)
            .await?,
    );
    for reply in peer.replies() {
        peer.deliver(&link, c, &reply, 14).unwrap();
    }
    lab.service.recover(15).await?;
    let commands = peer.commands();
    assert_eq!(commands.len(), before + 3);
    assert_eq!(commands[before + 2]["command"], "hibernate_session");
    assert_eq!(commands[before + 2]["expected_worker_epoch"], "w");
    assert!(lab.state().sessions[SESSION].start.is_none());
    for id in [IDLE, COLD] {
        let page = call(&lab.service, json!({"tag":"history","session":id})).await?;
        assert_eq!(page["items"][0]["text"], "keep me");
    }
    Ok(())
}

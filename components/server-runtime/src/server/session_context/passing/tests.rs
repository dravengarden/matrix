//! Sessions of the Hub hand over while their notices are in the ledger. The first
//! one, `s`, was with its actor and came back. All of them are fakes.
use std::{
    path::Path,
    sync::{Arc, atomic::AtomicBool, atomic::Ordering},
};

use super::*;
use crate::{
    actor_runtime::tests::{
        Host,
        notices::{Decides, id, session as real, settle, tell},
    },
    matrix_session_rules::{session::Command as Rule, work::NoticeState},
    server::{
        peer_notices::in_ledger::tests::move_into, session_context::settlement::tests::Harness,
        session_trash::delete_now,
    },
    session_rows::{self, SessionTables},
    store::notices::ledger::{self as rows, Entry},
};

/// Deliver what the actors say to each other, as long as `on` says so.
fn deliver(host: &Arc<Host>, on: &Arc<AtomicBool>) -> tokio::task::JoinHandle<()> {
    let (host, on) = (Arc::clone(host), Arc::clone(on));
    tokio::spawn(async move {
        loop {
            if on.load(Ordering::Relaxed) {
                settle(&host).await.unwrap();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
}

fn row(host: &Host, session: &str, n: usize) -> Option<Entry> {
    let read = |db: &_| rows::one(db, session, &id(n));
    host.ledger().read(read).unwrap()
}

/// What the session itself knows of the notice.
fn state(host: &Host, session: &str, n: usize) -> Option<String> {
    let read = |db: &_| session_rows::notice(db, session, &id(n));
    host.ledger().read(read).unwrap().map(|row| row.state)
}

async fn give(host: &Arc<Host>, n: usize) {
    // The Store counts its own commands from zero.
    let commands = Decides(Arc::clone(host), (1_000 + n).into());
    commands.give("s", &tell(n, 0)).await.unwrap();
}

/// The session was asked and did not take the notice. That comes again later, and
/// [`settle`] would bring it forward.
async fn offered(host: &Host) {
    host.deliver_all().await.unwrap();
}

async fn told(state: &AppState, session: &str) -> Option<(Option<String>, u64)> {
    let all = state.store.as_ref().unwrap().told_handoffs().await.unwrap();
    let mut all = all.unwrap().into_iter();
    let one = all.find(|one| one.session == session)?;
    Some((one.by, one.revision))
}

/// The actor of `s` had one notice, which its agent got, and gave `s` back.
async fn with_actor(host: &Host) {
    let left = |epoch| Rule::Delivered {
        epoch,
        from_seq: None,
    };
    assert!(
        real::does(host, "leave", real::drain(), None)
            .await
            .unwrap()
    );
    let sent = real::held(host).sent.unwrap();
    let (epoch, cmid) = (sent.epoch, sent.item.cmid.unwrap_or(sent.item.id));
    let over = Rule::Over { epoch: Some(epoch) };
    let shown = Rule::Shown { cmid, origin: None };
    assert!(real::does(host, "sent", left(epoch), None).await.unwrap());
    assert!(real::does(host, "shown", shown, None).await.unwrap());
    assert!(real::does(host, "over", over, None).await.unwrap());
    settle(host).await.unwrap();
    host.ledger()
        .write(crate::actor_ledger::WriteClass::Control, |home| {
            home.core::<SessionTables, _>(|tx| session_rows::give_back(tx, "s"))
        })
        .unwrap();
}

async fn begin(ids: &[&str], dir: &Path) -> (Harness, Arc<Host>) {
    let test = Harness::new(ids).await;
    let store = test.state().store.clone().unwrap();
    assert!(store.notices_are_in_main());
    assert!(!must_drain(test.state(), &["s".to_owned()]));
    let host = move_into(&store, dir, real::begun(dir).await.unwrap()).await;
    assert!(!store.notices_are_in_main());
    give(&host, 1).await;
    settle(&host).await.unwrap();
    with_actor(&host).await;
    (test, host)
}

#[tokio::test]
async fn a_session_back_in_the_hub_passes_on_what_it_never_got() {
    let dir = tempfile::tempdir().unwrap();
    let (mut test, host) = begin(&["s", "next", "last"], dir.path()).await;
    let state_of_app = Arc::clone(test.state());
    let app = &state_of_app;
    let on = Arc::new(AtomicBool::new(true));
    let delivers = deliver(&host, &on);

    // It came while the Hub had the session, which takes none.
    give(&host, 2).await;
    offered(&host).await;
    assert_eq!(state(&host, "s", 2), None);
    test.pass().await;
    assert_eq!(told(app, "s").await, None, "nobody took over");

    test.accept("s", "next", None).await;
    test.settle_source("s").await;
    settle(&host).await.unwrap();
    assert_eq!(told(app, "s").await, Some((Some("next".into()), 1)));
    let passed = row(&host, "next", 2).unwrap();
    assert!(passed.kept.unwrap().text.contains("(s), which never saw"));
    assert_eq!(state(&host, "s", 2).as_deref(), Some("withdrawn"));
    // The agent has the other one.
    assert!(row(&host, "s", 1).is_some());
    assert_eq!(row(&host, "next", 1), None);

    // The same again, also after a restart, says nothing new.
    *app.session_maintenance.handoffs.told.lock().await = None;
    test.pass().await;
    test.pass().await;
    assert_eq!(told(app, "s").await, Some((Some("next".into()), 1)));

    // A person goes on in the old session, and changes his mind.
    app.hub.set_handoff_resumed("s", true);
    test.pass().await;
    assert_eq!(told(app, "s").await, Some((None, 2)));
    app.hub.set_handoff_resumed("s", false);
    *app.session_maintenance.handoffs.told.lock().await = None;
    assert!(follow(app, "s").await);
    assert_eq!(told(app, "s").await, Some((Some("next".into()), 3)));

    // The one in the middle is deleted at once, before anybody looked at its handoff.
    test.accept("next", "last", None).await;
    delete_now(app, "next").unwrap();
    for _ in 0..500 {
        if app.hub.session_info("next").is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(app.hub.session_info("next").is_none());
    assert_eq!(told(app, "s").await, Some((Some("last".into()), 4)));
    assert!(row(&host, "last", 2).is_some());
    assert_eq!(row(&host, "last", 1), None);

    // Nobody queues what was given away, wherever the session is.
    let class = crate::actor_ledger::WriteClass::Control;
    let taken = host.ledger().write(class, |home| {
        home.core::<SessionTables, _>(|tx| session_rows::take(tx, "s"))
    });
    taken.unwrap();
    give(&host, 2).await;
    settle(&host).await.unwrap();
    assert!(real::held(&host).queue.is_empty());
    let all = ["s", "next", "last"].map(|of| state(&host, of, 2));
    assert!(!all.iter().flatten().any(|state| state != "withdrawn"));
    delivers.abort();
    drop(state_of_app);
    test.finish().await;
}

#[tokio::test]
async fn a_purge_waits_for_what_is_on_its_way() {
    let dir = tempfile::tempdir().unwrap();
    let (test, host) = begin(&["s", "next"], dir.path()).await;
    let state_of_app = Arc::clone(test.state());
    let app = &state_of_app;
    give(&host, 2).await;
    offered(&host).await;
    test.accept("s", "next", None).await;
    let on = Arc::new(AtomicBool::new(false));
    let delivers = deliver(&host, &on);

    let mut frames = app.hub.subscribe();
    delete_now(app, "s").unwrap();
    let refused = async {
        loop {
            let frame = frames.recv().await.unwrap();
            let text = serde_json::to_string(frame.outbound()).unwrap();
            if text.contains("This session was not deleted") {
                return text;
            }
        }
    };
    let refused = tokio::time::timeout(PATIENCE * 3, refused).await.unwrap();
    assert!(refused.contains("still on its way"), "{refused}");
    assert!(app.hub.session_info("s").is_some());
    assert!(must_drain(app, &["s".to_owned()]));

    on.store(true, Ordering::Relaxed);
    delete_now(app, "s").unwrap();
    for _ in 0..500 {
        if app.hub.session_info("s").is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(app.hub.session_info("s").is_none());
    assert!(row(&host, "next", 2).is_some());
    assert_eq!(
        state(&host, "s", 2),
        NoticeState::Withdrawn.name().map(str::to_owned)
    );
    delivers.abort();
    drop(state_of_app);
    test.finish().await;
}

use super::*;
use crate::runtime_wire::{Frame, read_frame, write_frame};
use crate::server::{peer_notices::tests::{fixture, worker}, send_delivery::tests::connect_workers};
use std::time::Duration;
use tokio::net::UnixStream;

const ID: &str = "away";

fn busy() -> WorkerSnapshot {
    let mut w = worker(ID, "busy");
    w.current_turn_id = Some("turn".into());
    w.delivery_controls.version = 1;
    w.supports_current_turn = true;
    w.background_tasks = Some(0);
    w
}

async fn next(peer: &mut UnixStream) -> Option<CoreCommand> {
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if let Frame::CoreCommand { command } = read_frame(peer).await.unwrap().unwrap()
                && !matches!(command, CoreCommand::SetDesiredGeneration { .. })
            {
                return command;
            }
        }
    }).await.ok()
}

async fn report(peer: &mut UnixStream, worker: WorkerSnapshot) {
    write_frame(peer,&Frame::Snapshot {worker:Box::new(worker)}).await.unwrap();
}

async fn expect_sleep(peer: &mut UnixStream) {
    let cmd=next(peer).await;
    assert!(matches!(&cmd,Some(CoreCommand::HibernateSession {session_id,expected_worker_epoch:Some(epoch),..}) if session_id==ID && epoch=="test-epoch"),"{cmd:?}");
}

#[tokio::test]
async fn trash_while_away_stops_the_returning_worker() {
    let f = fixture().await;
    f.add(ID, "test-native", false).await;
    trash(&f.state, &owner(), &[], &[ID.into()]).await.unwrap();
    for _ in 0..2 {
        let (runtime, mut peer) = connect_workers(&f, vec![busy()]).await;
        let cmd=next(&mut peer).await;
        assert!(matches!(&cmd,Some(CoreCommand::CancelTurn {session_id,target,..}) if session_id==ID && target.worker_epoch=="test-epoch" && target.turn_id=="turn"),"{cmd:?}");
        report(&mut peer,busy()).await;
        let idle=live_pinned_worker_snapshot(ID,Some(0));
        report(&mut peer,idle.clone()).await;
        expect_sleep(&mut peer).await;
        report(&mut peer,idle).await;
        assert_eq!(next(&mut peer).await,None);
        assert!(delete_now(&f.state,ID).is_err());
        runtime.disconnect();
    }
}

#[tokio::test]
async fn permission_needs_a_confirmed_idle_report() {
    let f=fixture().await;
    f.add(ID,"test-native",false).await;
    trash(&f.state,&owner(),&[],&[ID.into()]).await.unwrap();
    let mut wait=busy();
    wait.state=crate::runtime_wire::WorkerState::Running;
    wait.pending_permissions.push("approval".into());
    let (_runtime,mut peer)=connect_workers(&f,vec![wait.clone()]).await;
    assert!(matches!(next(&mut peer).await,Some(CoreCommand::CancelTurn{..})));
    wait.current_turn_id=None;
    report(&mut peer,wait).await;
    assert_eq!(next(&mut peer).await,None);
    assert!(delete_now(&f.state,ID).unwrap_err().contains("permission"));
    report(&mut peer,live_pinned_worker_snapshot(ID,Some(0))).await;
    expect_sleep(&mut peer).await;
}

#[tokio::test]
async fn away_and_unconfirmed_workers_hold_permanent_deletion() {
    let f=fixture().await;
    f.add(ID,"test-native",false).await;
    trash(&f.state,&owner(),&[],&[ID.into()]).await.unwrap();
    assert!(delete_now(&f.state,ID).unwrap_err().contains("Machine"));
    retention_pass(&f.state,i64::MAX).await;
    assert!(f.state.hub.session_is_trashed(ID));
    let (_runtime,mut peer)=connect_workers(&f,vec![live_pinned_worker_snapshot(ID,Some(0))]).await;
    expect_sleep(&mut peer).await;
    assert!(delete_now(&f.state,ID).is_err());
    let mut ended=worker(ID,"exited");
    ended.exit_detail=Some("hibernated".into());
    report(&mut peer,ended).await;
    assert_eq!(next(&mut peer).await,None);
    delete_now(&f.state,ID).unwrap();
}

#[tokio::test]
async fn restore_before_the_idle_report_cancels_sleep() {
    let f=fixture().await;
    f.add(ID,"test-native",false).await;
    trash(&f.state,&owner(),&[],&[ID.into()]).await.unwrap();
    let (_runtime,mut peer)=connect_workers(&f,vec![busy()]).await;
    assert!(matches!(next(&mut peer).await,Some(CoreCommand::CancelTurn{..})));
    restore(&f.state,&owner(),&[],&[ID.into()]).unwrap();
    report(&mut peer,live_pinned_worker_snapshot(ID,Some(0))).await;
    assert_eq!(next(&mut peer).await,None);
}

#[tokio::test]
async fn held_and_untargetable_workers_receive_nothing() {
    let f=fixture().await;
    f.add(ID,"test-native",false).await;
    trash(&f.state,&owner(),&[],&[ID.into()]).await.unwrap();
    f.state.hub.publish_delivery_hold(ID,Some("restore".into()));
    let (_runtime,mut peer)=connect_workers(&f,vec![busy()]).await;
    report(&mut peer,live_pinned_worker_snapshot(ID,Some(0))).await;
    assert_eq!(next(&mut peer).await,None);
    f.state.hub.publish_delivery_hold(ID,None);
    report(&mut peer,worker(ID,"busy")).await;
    assert_eq!(next(&mut peer).await,None);
    assert!(delete_now(&f.state,ID).is_err());
}

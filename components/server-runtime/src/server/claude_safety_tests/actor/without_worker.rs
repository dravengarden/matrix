//! The same for a session with an actor: its Machine comes back without the worker
//! of a running turn.
use super::{
    evidence::look,
    lost_workers::{kept, working},
    *,
};
use crate::{
    acp::AgentCommand,
    matrix_session_rules::session::Kind,
    server::{
        claude_safety_tests::without_worker::{cancels, look as look_at, until},
        startup_tasks::absent_workers::AbsentWorkers,
    },
};

const LONG: Duration = Duration::from_secs(600);

async fn interrupted(actors: &Actors) {
    for _ in 0..500 {
        if state(&actors.host, "s").status == Status::Interrupted {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{:?}", state(&actors.host, "s"));
}

#[tokio::test]
async fn a_turn_without_a_worker_is_over_and_only_a_person_goes_on() {
    for claude in [true, false] {
        for stop in [false, true] {
            for late in [false, true] {
                let case = format!("claude {claude}, stop {stop}, late {late}");
                let directory = tempfile::tempdir().unwrap();
                let machine = Machine::default();
                let (mut actors, mut evidence) = working(directory.path(), &machine, claude).await;
                give(&actors.host, "s", "more", &submit("b")).await;
                machine.settled().await;
                actors.hub.disconnect();
                machine.part_worker("s");
                actors.hub.reconnect(&machine).await;
                if stop {
                    let supervisor = actors.hub.state().supervisor.clone();
                    supervisor.send("s", AgentCommand::Cancel).unwrap();
                } else {
                    let mut workers = AbsentWorkers::after(Duration::ZERO);
                    assert_eq!(look_at(&mut workers, &actors.hub, LONG), 1, "{case}");
                }
                interrupted(&actors).await;
                for _ in 0..100 {
                    look(&actors, &mut evidence).await;
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                assert_eq!(machine.settled().await.len(), 1, "{case}");
                assert_eq!(cancels(&machine), 0, "{case}");
                let draft = [(Kind::Recovery, Some("a".to_owned()))];
                assert_eq!(kept(&actors), draft, "{case}");
                assert_eq!(state(&actors.host, "s").queue.len(), 1, "{case}");
                if late {
                    machine.rejoin_worker("s");
                    until(&actors.hub, "s", crate::core::Status::Busy).await;
                    machine.echo("s", "a", "a");
                    machine.settled().await;
                    assert_eq!(cancels(&machine), usize::from(stop), "{case}");
                    assert_eq!(kept(&actors), [], "{case}");
                    machine.finish("s");
                } else {
                    let by = Origin::Owner;
                    let now = Rule::SendNow {
                        id: "b".to_owned(),
                        by,
                        command: None,
                    };
                    give(&actors.host, "s", "client/now", &decide(now, None)).await;
                }
                let left = machine.wait_for(2).await;
                assert!(
                    left,
                    "{case}: {:?}\n{}",
                    state(&actors.host, "s"),
                    actors.hub.explain().await
                );
                let sent = machine.settled().await;
                assert_eq!((sent.len(), sent[1].id.as_str()), (2, "b"), "{case}");
                actors.end(End::Release).await;
            }
        }
    }
}

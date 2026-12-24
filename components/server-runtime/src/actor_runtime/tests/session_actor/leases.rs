//! Leases in the ledger: what is stored, what a caller cannot claim, and the wake.
use super::*;
use crate::matrix_session_rules::work::{
    Answer, Command as Ask, LeaseState, Refusal as NoWork, Role, Work, WorkKind,
};

fn work(id: &str) -> Work {
    Work {
        kind: WorkKind::Call,
        id: id.into(),
    }
}

fn ask(command: Ask) -> Command {
    Command::Work {
        command,
        open: true,
        unread: false,
        context: Context::Open,
    }
}

fn grant(id: &str, role: Role, in_ms: i64) -> Command {
    ask(Ask::Lease {
        work: work(id),
        role,
        deadline_ms: now_ms() + in_ms,
    })
}

fn answer(reply: Option<Reply>) -> LeaseState {
    match reply {
        Some(Reply::Worked { answer: Some(said) }) => match said {
            Answer::Granted { .. } => LeaseState::Granted,
            Answer::Kept => LeaseState::Kept,
            Answer::CleaningUp => LeaseState::Cleanup,
            Answer::Ended => LeaseState::Ended,
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

fn row(host: &Host, id: &str) -> Option<String> {
    let read = |db: &_| rows::lease(db, S, "call", id);
    host.ledger().read(read).unwrap()
}

#[tokio::test]
async fn an_ended_lease_is_a_row_and_no_caller_can_open_it_again() -> Result<()> {
    let dir = tempdir()?;
    let host = begun(dir.path()).await?;
    let new = |id| grant(id, Role::Owner, 3_600_000);
    let work = || work("a");
    let steps = [
        ("lease", new("a"), LeaseState::Granted, "granted"),
        (
            "keep",
            ask(Ask::Keep { work: work() }),
            LeaseState::Kept,
            "kept",
        ),
        (
            "cleanup",
            ask(Ask::Cleanup { work: work() }),
            LeaseState::Cleanup,
            "cleanup",
        ),
        (
            "end",
            ask(Ask::End { work: work() }),
            LeaseState::Ended,
            "ended",
        ),
        ("again", new("a"), LeaseState::Ended, "ended"),
    ];
    for (op, command, expected, stored) in steps {
        let reply = give(&host, op, &command).await?;
        assert_eq!(answer(reply), expected, "{op}");
        assert_eq!(row(&host, "a").as_deref(), Some(stored), "{op}");
    }
    assert!(!state(&host).has_leases());
    assert_eq!(
        answer(give(&host, "new", &new("b")).await?),
        LeaseState::Granted
    );
    // A caller cannot say itself what the row says.
    let claim = Rule::Lease {
        work: work(),
        ask: crate::matrix_session_rules::session::LeaseAsk::Keep,
        stored: LeaseState::Granted,
    };
    assert!(give(&host, "claim", &command(claim, None)).await.is_err());
    drop(host);

    let host = sessions(dir.path()).await?;
    assert!(state(&host).has_work(), "a restart keeps the open one");
    assert_eq!(row(&host, "a").as_deref(), Some("ended"));
    Ok(())
}

#[tokio::test]
async fn a_refused_lease_leaves_no_row_and_can_be_asked_for_again() -> Result<()> {
    let dir = tempdir()?;
    let host = begun(dir.path()).await?;
    let reserve = Rule::Reserve {
        operation: "op".into(),
        changing: false,
        orchestrated: false,
        system: false,
        background: false,
    };
    give(&host, "reserve", &command(reserve, None)).await?;
    let ask = grant("a", Role::Owner, 3_600_000);
    let refused = give(&host, "lease", &ask).await.unwrap_err();
    let refused = refused.downcast::<Refused>()?;
    assert_eq!(refused.0, Refusal::Work(NoWork::Reserved));
    assert_eq!(row(&host, "a"), None);
    let release = Rule::Release {
        operation: "op".into(),
        to: crate::matrix_session_rules::session::Release::GiveUp,
    };
    give(&host, "release", &command(release, None)).await?;
    let reply = give(&host, "lease", &ask).await?;
    assert_eq!(answer(reply), LeaseState::Granted);
    Ok(())
}

/// The work was never recorded, and the Controller restarts before the deadline.
#[tokio::test]
async fn a_grant_that_nobody_kept_ends_by_its_wake_after_a_restart() -> Result<()> {
    let dir = tempdir()?;
    let host = begun(dir.path()).await?;
    for id in ["lost", "kept"] {
        let ask = grant(id, Role::Participant, 1_500);
        assert_eq!(
            answer(give(&host, &format!("lease/{id}"), &ask).await?),
            LeaseState::Granted
        );
    }
    let keep = ask(Ask::Keep { work: work("kept") });
    give(&host, "keep", &keep).await?;
    drop(host);

    let host = sessions(dir.path()).await?;
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let driver = tokio::spawn(host.clone().run_driver(stopped));
    let ended = async {
        while row(&host, "lost").as_deref() != Some("ended") {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(60), ended).await?;
    // Both wakes were due at the same time.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(row(&host, "kept").as_deref(), Some("kept"));
    assert_eq!(state(&host).leases.len(), 1);
    stop.send(true)?;
    driver.await?;
    Ok(())
}

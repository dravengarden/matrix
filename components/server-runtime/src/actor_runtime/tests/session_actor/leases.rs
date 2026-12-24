//! Leases in the ledger: what is stored, what a caller cannot claim, and the wake.
use super::*;
use crate::matrix_session_rules::{
    session::LeaseAsk,
    work::{LeaseState, Role, Work, WorkKind},
};

fn work(id: &str) -> Work {
    Work {
        kind: WorkKind::Call,
        id: id.into(),
    }
}

fn lease(id: &str, ask: LeaseAsk, stored: LeaseState) -> Command {
    let work = work(id);
    command(Rule::Lease { work, ask, stored }, None)
}

fn grant() -> LeaseAsk {
    LeaseAsk::Grant {
        role: Role::Owner,
        deadline_ms: now_ms() + 3_600_000,
    }
}

fn answer(reply: Option<Reply>) -> LeaseState {
    let Some(Reply::Done { events, .. }) = reply else {
        panic!("{reply:?}")
    };
    match events.as_slice() {
        [Event::Lease { state, .. }] => *state,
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
    let unknown = LeaseState::Unknown;
    let steps = [
        ("lease", grant(), LeaseState::Granted, "granted"),
        ("keep", LeaseAsk::Keep, LeaseState::Kept, "kept"),
        ("cleanup", LeaseAsk::Cleanup, LeaseState::Cleanup, "cleanup"),
        ("end", LeaseAsk::End, LeaseState::Ended, "ended"),
        // The caller says that there was no such work, but the row knows better.
        ("again", grant(), LeaseState::Ended, "ended"),
    ];
    for (op, ask, expected, stored) in steps {
        let reply = give(&host, op, &lease("a", ask, unknown)).await?;
        assert_eq!(answer(reply), expected, "{op}");
        assert_eq!(row(&host, "a").as_deref(), Some(stored), "{op}");
    }
    assert!(!state(&host).has_leases());
    // Nor can it say that new work has ended.
    let new = lease("b", grant(), LeaseState::Ended);
    assert_eq!(answer(give(&host, "new", &new).await?), LeaseState::Granted);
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
    let ask = lease("a", grant(), LeaseState::Unknown);
    let refused = give(&host, "lease", &ask).await.unwrap_err();
    assert!(refused.is::<Refused>(), "{refused:#}");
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
    let soon = LeaseAsk::Grant {
        role: Role::Participant,
        deadline_ms: now_ms() + 1_500,
    };
    for id in ["lost", "kept"] {
        let ask = lease(id, soon, LeaseState::Unknown);
        assert_eq!(
            answer(give(&host, &format!("lease/{id}"), &ask).await?),
            LeaseState::Granted
        );
    }
    let keep = lease("kept", LeaseAsk::Keep, LeaseState::Unknown);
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

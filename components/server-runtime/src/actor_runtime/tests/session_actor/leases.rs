//! Leases in the ledger: what is stored, what a caller cannot claim, and the wake.
use super::*;
use crate::{
    actor_ledger::{Message as Sent, Transition},
    matrix_session_rules::work::{
        Answer, Command as Ask, LeaseState, NoticeSource, Refusal as NoWork, Role, Work, WorkKind,
    },
    server::notice_actor::Message,
    store::notices::watches::{self, Reminders, Watch, WatchTables},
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

/// Deliver what the actor `from` sends to the session.
async fn hears(host: &Host, from: &str, command: Ask) -> Result<()> {
    let message = Message {
        operation: command.operation_id(S),
        command,
    };
    let (from, payload) = (from.to_owned(), serde_json::to_vec(&message)?);
    host.ledger().write(WriteClass::Control, move |home| {
        let revision = home
            .db()
            .query_row("SELECT revision FROM actors WHERE actor=?", [&from], |r| {
                r.get(0)
            })
            .unwrap_or(0);
        home.commit(&Transition {
            priority: TransitionPriority::Background,
            authority: AUTH,
            actor: &from,
            home_epoch: home.epoch()?,
            expected_revision: revision,
            op_id: &format!("{from}/{revision}"),
            request_digest: [0; 32],
            created_at_ms: now_ms(),
            state: b"{\"state\":null}",
            messages: &[Sent {
                recipient: ACTOR,
                payload: &payload,
            }],
            wakes: &[],
            effects: &[],
            objects: &[],
        })
    })?;
    assert_eq!(host.deliver_due().await?, 1);
    Ok(())
}

/// How many messages the session refused so far.
fn refused(host: &Host) -> i64 {
    host.scalar("SELECT count(*) FROM deliveries WHERE attempts>0")
}

/// Work speaks of itself only, and the notices of a session keep its watches.
#[tokio::test]
async fn only_the_work_itself_changes_its_lease() -> Result<()> {
    let dir = tempdir()?;
    let host = begun(dir.path()).await?;
    let of = |kind| Work {
        kind,
        id: "a".into(),
    };
    let stored = |kind: WorkKind| {
        let read = |db: &_| rows::lease(db, S, kind.name(), "a");
        host.ledger().read(read).unwrap()
    };
    let own = format!("notices:{S}");
    let mut wrong = 0;
    for (kind, right) in [
        (WorkKind::Call, "call:a"),
        (WorkKind::Command, "task:a"),
        (WorkKind::Workflow, "workflow:a"),
        (WorkKind::Watch, "notices:other"),
        // Only the Controller, or the notice that ends it.
        (WorkKind::Swarm, own.as_str()),
    ] {
        let begin = Ask::Lease {
            work: of(kind),
            role: Role::Owner,
            deadline_ms: now_ms() + 3_600_000,
        };
        let name = kind.name();
        give(&host, &format!("lease/{name}"), &ask(begin)).await?;
        let keep = ask(Ask::Keep { work: of(kind) });
        give(&host, &format!("keep/{name}"), &keep).await?;
        for from in [
            "swarm:a",
            "call:b",
            "call:a",
            "task:a",
            "workflow:a",
            "notices:other",
        ] {
            if from == right {
                continue;
            }
            for command in [Ask::Cleanup { work: of(kind) }, Ask::End { work: of(kind) }] {
                hears(&host, from, command).await?;
                wrong += 1;
                assert_eq!(refused(&host), wrong, "{from} {name}");
            }
        }
        assert_eq!(stored(kind).as_deref(), Some("kept"), "{name}");
        hears(&host, right, Ask::End { work: of(kind) }).await?;
        assert_eq!(stored(kind).as_deref(), Some("ended"), "{name}");
    }
    let tell = Ask::Tell {
        notice: "call-notice:n".into(),
        text: "text".into(),
        source: NoticeSource::ManagedCall,
        clear_generation: None,
        ends: None,
    };
    for from in ["swarm:a", "call:a", "notices:other"] {
        hears(&host, from, tell.clone()).await?;
        wrong += 1;
        assert_eq!(refused(&host), wrong, "{from}");
    }
    hears(&host, &own, tell).await?;
    assert_eq!(refused(&host), wrong);
    assert_eq!(
        state(&host).queue.len() + usize::from(state(&host).sent.is_some()),
        1
    );
    host.shutdown().await?;
    Ok(())
}

/// Two sessions hold the lease of a watch. The one whose notices keep the watch ends
/// both, also with a notice. Any other ends its own one at most. What it says beside that
/// is taken once and changes nothing, so it never comes again.
#[tokio::test]
async fn only_the_keeper_of_a_watch_ends_its_leases() -> Result<()> {
    let dir = tempdir()?;
    let host = begun(dir.path()).await?;
    host.ledger().install_core::<WatchTables>()?;
    let own = format!("notices:{S}");
    let stored = |id: &str| {
        let read = |db: &_| rows::lease(db, S, WorkKind::Watch.name(), id);
        host.ledger().read(read).unwrap()
    };
    for (n, (role, keeper, from, ends)) in [
        // The target of a watch.
        (Role::Participant, Some("keeper"), "notices:other", false),
        (Role::Participant, Some("keeper"), own.as_str(), false),
        (Role::Participant, Some("keeper"), "notices:keeper", true),
        // It gave the watch away, or takes the one that came back.
        (Role::Owner, Some("keeper"), "notices:other", false),
        (Role::Owner, Some("keeper"), own.as_str(), true),
        // Its row goes with the turn that says so.
        (Role::Participant, None, "notices:keeper", true),
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("watch-{n}");
        let watch = || Work {
            kind: WorkKind::Watch,
            id: id.clone(),
        };
        let begin = Ask::Lease {
            work: watch(),
            role,
            deadline_ms: now_ms() + 3_600_000,
        };
        give(&host, &format!("lease/{n}"), &ask(begin)).await?;
        if let Some(keeper) = keeper {
            let row = Watch {
                target: S.into(),
                prompt: id.clone(),
                owner: None,
                kind: "peer".into(),
                started_at_ms: 1,
                sender_born_ms: None,
                target_born_ms: None,
                work: id.clone(),
                offered: false,
                result: None,
                reminders: Reminders::default(),
            };
            host.ledger().write(WriteClass::Control, move |home| {
                home.core::<WatchTables, _>(|tx| watches::put(tx, keeper, &row))
            })?;
        }
        // What was on its way when the watch moved is still taken.
        hears(&host, from, Ask::Keep { work: watch() }).await?;
        assert_eq!(refused(&host), 0, "{n}");
        assert_eq!(stored(&id).as_deref(), Some("kept"), "{n}");
        hears(&host, from, Ask::End { work: watch() }).await?;
        assert_eq!(refused(&host), 0, "{n}");
        let after = if ends { "ended" } else { "kept" };
        assert_eq!(stored(&id).as_deref(), Some(after), "{n}");
    }
    // A notice that names such a lease still arrives.
    let tell = Ask::Tell {
        notice: "session-notice:n".into(),
        text: "text".into(),
        source: NoticeSource::SessionNotice,
        clear_generation: None,
        ends: Some(Work {
            kind: WorkKind::Watch,
            id: "watch-1".into(),
        }),
    };
    hears(&host, &own, tell).await?;
    assert_eq!(refused(&host), 0);
    assert_eq!(stored("watch-1").as_deref(), Some("kept"));
    let held = state(&host);
    assert_eq!(held.queue.len() + usize::from(held.sent.is_some()), 1);
    host.shutdown().await?;
    Ok(())
}

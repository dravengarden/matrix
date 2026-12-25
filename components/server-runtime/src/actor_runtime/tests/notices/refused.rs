//! What becomes of a word that an actor does not take.
use super::{session::begun, *};
use crate::{
    actor_ledger::{Message as Sent, Transition},
    server::session_actor,
    session_rows,
    store::completion_id_for_call,
};

/// Commit messages of an actor that has nothing else to say.
fn says(host: &Host, from: &str, to: &str, words: &[Value]) -> Result<()> {
    let revision = format!("SELECT coalesce(max(revision),0) FROM actors WHERE actor='{from}'");
    let revision = host.scalar(&revision);
    let state = host.actor_state(from, AUTH.owner_scope)?;
    let state = json!({"state": state}).to_string();
    let (from, to) = (from.to_owned(), to.to_owned());
    let words: Vec<_> = words.iter().map(|word| word.to_string()).collect();
    host.ledger().write(WriteClass::Control, move |home| {
        let messages: Vec<_> = (words.iter())
            .map(|word| Sent {
                recipient: &to,
                payload: word.as_bytes(),
            })
            .collect();
        home.commit(&Transition {
            priority: TransitionPriority::Background,
            authority: AUTH,
            actor: &from,
            home_epoch: home.epoch()?,
            expected_revision: revision,
            op_id: &format!("{from}/word"),
            request_digest: [0; 32],
            created_at_ms: now_ms(),
            state: state.as_bytes(),
            messages: &messages,
            wakes: &[],
            effects: &[],
            objects: &[],
        })
    })?;
    Ok(())
}

/// The end of the call `c1`, which lets go of the lease of the call `ends`.
fn over(ends: &str) -> Value {
    json!(Command::Tell {
        notice: completion_id_for_call("c1"),
        subject: "c1".into(),
        text: "done".into(),
        source: NoticeSource::ManagedCall,
        clear_generation: 0,
        ends: Some(Work {
            kind: WorkKind::Call,
            id: ends.into(),
        }),
    })
}

/// A call that ends other work is wrong for ever. It comes ten times within nine
/// minutes, and then waits for the operator. The next message does not wait for it.
#[tokio::test]
async fn work_that_ends_other_work_is_set_aside_and_blocks_nobody() -> Result<()> {
    let dir = tempdir()?;
    let host = home(dir.path()).await?;
    says(&host, "call:c1", ACTOR, &[over("c2"), over("c1")])?;
    let wrong = host.scalar("SELECT min(id) FROM deliveries");
    let one =
        |column: &str| host.scalar(&format!("SELECT {column} FROM deliveries WHERE id={wrong}"));
    let mut waits = Vec::new();
    loop {
        let before = now_ms();
        assert!(host.deliver_due().await? > 0);
        let (due, after) = (one("due_at_ms"), now_ms());
        assert_eq!(one("attempts"), i64::try_from(waits.len())? + 1);
        if one("parked") == 1 {
            break;
        }
        // To the whole second that lies between the two.
        let wait = 1_000 << waits.len();
        assert!((before + wait..=after + wait).contains(&due), "{wait}");
        waits.push(wait / 1_000);
        if waits.len() == 1 {
            // The other one passes it at once.
            assert!(host.deliver_due().await? > 0);
            let taken = "SELECT count(*) FROM core_notices_rows";
            assert_eq!(host.scalar(taken), 1);
        }
        settle_others(&host, wrong).await?;
        host.ledger().write(WriteClass::Control, move |home| {
            let now = "UPDATE deliveries SET due_at_ms=0 WHERE id=?";
            home.db().execute(now, [wrong])?;
            Ok(())
        })?;
    }
    assert_eq!(waits, [1, 2, 4, 8, 16, 32, 64, 128, 256]);
    let parked = host.parked_deliveries(10)?;
    assert_eq!((parked.len(), parked[0].attempts), (1, 10));
    let error = parked[0].error.as_deref();
    assert_eq!(error, Some("call:c1 speaks about other work"));
    // Nothing takes it up again, also not after a restart.
    host.shutdown().await?;
    drop(host);
    let host = home(dir.path()).await?;
    settle(&host).await?;
    assert_eq!(host.parked_deliveries(10)?, parked);
    assert_eq!(session(&host, SESSION).told.len(), 1);
    host.shutdown().await?;
    Ok(())
}

/// All that is due now. The one that failed is not.
async fn settle_others(host: &Host, wrong: i64) -> Result<()> {
    while host.deliver_due().await? > 0 {}
    let due = format!("SELECT count(*) FROM deliveries WHERE id={wrong}");
    assert_eq!(host.scalar(&due), 1);
    Ok(())
}

/// A session gave its watch away, and its word that the watch has ended reaches the
/// target only then. The other session still waits for the turn of the target.
#[tokio::test]
async fn a_late_end_of_a_watch_is_taken_once_and_leaves_the_lease() -> Result<()> {
    let dir = tempdir()?;
    let host = begun(dir.path()).await?;
    let work = watches::work("a", "s", "p");
    let lease = || {
        let read = |db: &_| session_rows::lease(db, "s", "watch", &work.id);
        host.ledger().read(read).unwrap()
    };
    let asks = [
        ToSession::Lease {
            work: work.clone(),
            role: crate::matrix_session_rules::work::Role::Participant,
            deadline_ms: now_ms() + 3_600_000,
        },
        ToSession::Keep { work: work.clone() },
    ];
    for (n, command) in asks.into_iter().enumerate() {
        let command = session_actor::Command::Work {
            command,
            open: true,
            unread: false,
            context: crate::matrix_session_rules::session::Context::Open,
        };
        let op = format!("session/s/w{n}");
        let turn = Turn {
            component: Some("session"),
            input: json!(command),
            ..request(host.ledger().epoch(), SESSION, &op, 0)
        };
        host.turn_reply(&turn, None).await?;
    }
    assert_eq!(lease().as_deref(), Some("kept"));
    let begins = Watches::Begin {
        target: "s".into(),
        prompt: "p".into(),
        work: work.id.clone(),
        owner: Some("owner".into()),
        kind: "submit".into(),
        sender_born_ms: Some(1),
        target_born_ms: Some(2),
        clear_generation: 0,
    };
    let moves = Watches::Move {
        target: "s".into(),
        prompt: "p".into(),
        to: "b".into(),
        born_ms: 3,
    };
    for (op, command) in [("begins", begins), ("moves", moves)] {
        give_to(&host, "notices:a", op, &Command::Watch(command)).await?;
        all_taken(&host).await?;
    }
    assert_eq!((count(&host), lease().as_deref()), (1, Some("kept")));
    let word = |command: ToSession| {
        json!(Message {
            operation: command.operation_id("s"),
            command,
        })
    };
    // Whatever it says next is heard as well.
    let other = watches::work("a", "s", "next");
    let next = ToSession::End {
        work: other.clone(),
    };
    let late = ToSession::End { work: work.clone() };
    says(&host, "notices:a", SESSION, &[word(late), word(next)])?;
    all_taken(&host).await?;
    assert_eq!(lease().as_deref(), Some("kept"));
    let read = |db: &_| session_rows::lease(db, "s", "watch", &other.id);
    assert_eq!(host.ledger().read(read)?.as_deref(), Some("ended"));
    // The session that has the watch ends the lease.
    let drops = Command::Watch(Watches::Drop {
        target: "s".into(),
        prompt: "p".into(),
    });
    give_to(&host, "notices:b", "drops", &drops).await?;
    all_taken(&host).await?;
    assert_eq!((count(&host), lease().as_deref()), (0, Some("ended")));
    assert!(host.parked_deliveries(10)?.is_empty());
    host.shutdown().await?;
    Ok(())
}

/// Every message is taken the first time.
async fn all_taken(host: &Host) -> Result<()> {
    while host.deliver_due().await? > 0 {
        let failed = "SELECT count(*) FROM deliveries WHERE attempts>0";
        assert_eq!(host.scalar(failed), 0);
    }
    Ok(())
}

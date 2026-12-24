//! Open commands and watches that a start took over from the main Store, compared
//! with what the main Store goes on to do.
use super::{
    tasks::{Pair, main_store, report, run_starts, say, tasks_home},
    *,
};
use crate::{
    ledger_format,
    machine_protocol::background_command::TerminalStatus,
    server::{background_commands::rules, task_actor::commands::Command as Task},
    store::{
        Store,
        background_commands::{AdmitBackgroundCommand, BackgroundCleanupState as Cleanup},
    },
};

pub(super) async fn import(store: &Store, host: &Host, dir: &Path) -> Result<()> {
    let floor = dir.join("floor.json");
    let text = json!({"schema": 1, "readerSchema": ledger_format::WORKFLOWS});
    std::fs::write(&floor, text.to_string())?;
    let hold = store.hold_notices()?;
    store
        .move_notices_for_test(&hold, dir, host.ledger(), &floor)
        .await?;
    for table in ["deliveries", "effects"] {
        let sql = format!("SELECT count(*) FROM {table}");
        assert_eq!(host.scalar(&sql), 0, "the import sends nothing");
    }
    Ok(())
}

/// How far the last Controller came with a command.
const LEFT: [&str; 4] = ["starting", "running", "stopping", "cleanup"];

async fn leave(store: &Store, id: &str, left: &str) -> Result<()> {
    let new = AdmitBackgroundCommand {
        command_id: id.into(),
        session_id: "s".into(),
        owner_user_id: "owner".into(),
        provider_account_id: String::new(),
        target_machine_id: "host-b".into(),
        operation_id: format!("op-{id}"),
        args_hash: "h".into(),
        expected_clear_generation: Some(0),
        command_preview: "run".into(),
        cwd: "/tmp".into(),
        deadline_ms: 50,
        now_ms: 1,
    };
    store.admit_background_command(new).await?;
    match left {
        "running" => {
            store.mark_background_command_running(id, 2, 9, 2).await?;
        }
        "stopping" => {
            store.mark_background_command_stopping(id, 2).await?;
        }
        "cleanup" => {
            let record = store.background_command_by_id(id).await?.unwrap();
            let mut end = rules::stopped(&record, "stopped".into(), 2);
            end.cleanup_state = Cleanup::Unconfirmed;
            (end.enqueue_notice, end.notice_text) = (false, None);
            store.settle_background_command(end).await?;
        }
        _ => {}
    }
    Ok(())
}

/// What the Machine or a caller says next.
fn says(what: usize, id: &str) -> Option<Task> {
    let machine = "host-b".to_owned();
    let ended = |clean| Task::Ended {
        machine: machine.clone(),
        report: Box::new(report(id, TerminalStatus::Completed, clean, 1)),
        tell: true,
    };
    Some(match what {
        0 => Task::Running {
            machine,
            started_at_ms: 3,
            deadline_ms: 10,
        },
        1 => ended(true),
        2 => ended(false),
        3 => Task::Missing { machine },
        4 => Task::Stopped {
            reason: "session cleared".into(),
        },
        5 => Task::Stop,
        6 => Task::Clean,
        _ => return None,
    })
}

/// Nothing is started again, wherever the last Controller stopped. Each answer of
/// the Machine then means what it means today, and the session is told once.
#[tokio::test]
async fn open_commands_end_as_they_do_today() -> Result<()> {
    let mut seen = BTreeSet::new();
    for left in LEFT {
        for first in 0..7 {
            // A caller cannot confirm the cleanup of a command that still runs.
            if first == 6 && left != "cleanup" {
                continue;
            }
            let case = format!("{left} {first}");
            let (old, new) = (tempdir()?, tempdir()?);
            let (main, moved) = (main_store(old.path()).await?, main_store(new.path()).await?);
            for store in [&main, &moved] {
                leave(store, "bg-1", left).await?;
            }
            let host = tasks_home(new.path()).await?;
            import(&moved, &host, new.path()).await?;
            let mut pair = Pair::new(main, host.clone());
            pair.knows("bg-1");

            // A caller of the last Controller may ask again. It sends nothing.
            say(&host, "again", "bg-1", Task::Start).await?;
            assert_eq!(host.scalar("SELECT count(*) FROM effects"), 0, "{case}");
            pair.compare(&case).await?;
            for what in [Some(first), Some(1), (left != "starting").then_some(6)] {
                let Some(task) = what.and_then(|what| says(what, "bg-1")) else {
                    continue;
                };
                pair.hear("bg-1", task).await?;
                seen.extend(pair.compare(&case).await?);
            }
            run_starts(&host, pair.machine.clone()).await?;
            pair.compare(&case).await?;
            drop(pair);
            host.shutdown().await?;
        }
    }
    assert!(seen.len() >= 5, "{seen:?}");
    Ok(())
}

/// A result that waited for others goes out once after the start, and a watch that
/// is still open keeps its own end.
#[tokio::test]
async fn open_watches_go_on() -> Result<()> {
    let dir = tempdir()?;
    let store = main_store(dir.path()).await?;
    let now = chrono::Utc::now().timestamp_millis();
    let ended =
        |n: usize| json!({"kind": "notice", "key": format!("t:p{n}"), "text": format!("<{n}>")});
    let last = [
        ("s", 0, None),
        ("s", 1, Some(ended(1))),
        ("s", 2, Some(ended(2))),
        ("s", 3, None),
        ("a", 4, Some(ended(4))),
    ];
    for (sender, n, terminal) in &last {
        let terminal = terminal
            .as_ref()
            .map_or("NULL".into(), |end| format!("'{end}'"));
        let sql = format!(
            "INSERT INTO peer_watches(sender,target,prompt,kind,started_at_ms,generation,
                 sender_created_at_ms,target_created_at_ms,terminal)
             VALUES ('{sender}','t','p{n}','submit',{now},'last',1,1,{terminal})"
        );
        store.execute_for_test(&sql).await?;
    }
    let host = home(dir.path()).await?;
    import(&store, &host, dir.path()).await?;
    assert_eq!(count(&host), 5);

    let resume = Command::Watch(Watches::Resume);
    for n in 0..2 {
        for sender in ["s", "a"] {
            let actor = format!("notices:{sender}");
            give_to(&host, &actor, &format!("resume/{sender}/{n}"), &resume).await?;
        }
        settle(&host).await?;
        assert_eq!(count(&host), 2, "the open ones");
        let (s, a) = (sessions(&host).told, session(&host, "session:a").told);
        assert_eq!((s.len(), a.len()), (1, 1));
        assert!(s[0].1.contains("<1>") && s[0].1.contains("<2>"));
        assert_eq!(a[0], ("session-notice:t:p4".into(), "<4>".into()));
    }
    let settled = Command::Watch(Watches::Settle {
        target: "t".into(),
        prompt: "p0".into(),
        text: "<0>".into(),
        may_wait: false,
    });
    for n in 0..2 {
        give(&host, &format!("settled/{n}"), &settled).await?;
        settle(&host).await?;
        let told = sessions(&host).told;
        assert_eq!(told.len(), 2);
        assert_eq!(told[1], ("session-notice:t:p0".into(), "<0>".into()));
    }
    // The last one ends a day after it began, without a word.
    age(&host, 23 * 60 * MINUTE).await?;
    assert_eq!(count(&host), 1);
    age(&host, 61 * MINUTE).await?;
    assert_eq!(count(&host), 0);
    assert_eq!(sessions(&host).told.len(), 2);
    let target = session(&host, "session:t");
    for (sender, n, _) in &last {
        let work = watches::work(sender, "t", &format!("p{n}")).id;
        assert!(target.ended.contains(&work), "p{n}");
        let sender = session(&host, &format!("session:{sender}"));
        assert!(sender.ended.contains(&work), "p{n}");
    }
    host.shutdown().await?;
    Ok(())
}

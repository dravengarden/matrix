use std::path::Path;

use rand::{Rng as _, SeedableRng as _, rngs::StdRng};

use super::*;
use crate::{
    actor_ledger::{HomeWriter, Ledger, RecoveryEvidence, Startup, WriteClass},
    store::{
        background_commands::{
            AdmitBackgroundCommand, AdmitBackgroundCommandOutcome as Outcome,
            BackgroundCleanupState as Cleanup, BackgroundCommandRecord as Record,
            BackgroundCommandState as State, SettleBackgroundCommand,
            rules::{Counts, admitted, over_limit},
        },
        fixtures::session,
        preferences::faults::failing_at,
        standalone_browsers::NewBrowser,
    },
};

async fn store(dir: &Path) -> Store {
    let url = format!("sqlite://{}?mode=rwc", dir.join("main.sqlite").display());
    let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    for id in ["a", "b", "c"] {
        store.insert_session(&session(id)).await.unwrap();
    }
    store
}

fn new(n: usize, session: &str, now_ms: i64) -> AdmitBackgroundCommand {
    AdmitBackgroundCommand {
        command_id: format!("bg-{n:03}"),
        session_id: session.into(),
        owner_user_id: "owner".into(),
        provider_account_id: String::new(),
        target_machine_id: "host-b".into(),
        operation_id: format!("o{n}"),
        args_hash: "h".into(),
        expected_clear_generation: None,
        command_preview: format!("é\0{}", "x".repeat(n * 40)),
        cwd: "/tmp".into(),
        deadline_ms: now_ms + 10,
        now_ms,
    }
}

fn end(rng: &mut StdRng, id: &str, now_ms: i64) -> SettleBackgroundCommand {
    let states = [
        State::Completed,
        State::Failed,
        State::Expired,
        State::Stopped,
        State::Interrupted,
    ];
    let cleanups = [Cleanup::Confirmed, Cleanup::Unconfirmed];
    SettleBackgroundCommand {
        command_id: id.into(),
        state: states[rng.gen_range(0..5)],
        cleanup_state: cleanups[rng.gen_range(0..2)],
        exit_code: rng.gen_bool(0.5).then_some(3),
        reason: rng.gen_bool(0.5).then(|| "r\0é".repeat(300)),
        output_preview: rng.gen_bool(0.5).then(|| "é".repeat(20_000)),
        output_total_bytes: rng.gen_range(-5..50),
        output_truncated: rng.gen_bool(0.5),
        finished_at_ms: now_ms - 1,
        now_ms,
        enqueue_notice: false,
        notice_text: None,
    }
}

/// Every step of a command, in any order, also with a clock that stands still.
#[tokio::test]
async fn the_rules_do_what_the_statements_do() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path()).await;
    let mut rng = StdRng::seed_from_u64(9);
    let mut all: Vec<Record> = Vec::new();
    let mut refusals = std::collections::BTreeSet::new();
    let mut now_ms = 1_000;
    for n in 0..900 {
        now_ms += rng.gen_range(0..3) * i64::from(rng.gen_bool(0.5));
        if n == 700 {
            // The hour of the many starts is over.
            now_ms += 3_600_000;
        }
        let open: Vec<_> = (0..all.len())
            .filter(|at| all[*at].state.is_active())
            .collect();
        let at = if !open.is_empty() && rng.gen_bool(0.4) {
            Some(open[rng.gen_range(0..open.len())])
        } else {
            (!all.is_empty()).then(|| rng.gen_range(all.len().saturating_sub(10)..all.len()))
        };
        let step = rng.gen_range(0..10);
        let Some(at) = at.filter(|_| step >= 3) else {
            let owner = "owner";
            let session = ["a", "a", "b", "c"][rng.gen_range(0..4)];
            let active = all.iter().filter(|one| one.state.is_active());
            let own = all.iter().filter(|one| one.session_id == session);
            let count = |found: usize| i64::try_from(found).unwrap();
            let counts = Counts {
                session_active: count(active.clone().filter(|o| o.session_id == session).count()),
                owner_active: count(active.filter(|o| o.owner_user_id == owner).count()),
                session_hour: count(
                    own.filter(|o| o.created_at_ms >= now_ms - 3_600_000)
                        .count(),
                ),
            };
            let new = new(n, session, now_ms);
            let main = store.admit_background_command(new.clone()).await.unwrap();
            match (main, over_limit(counts)) {
                (Outcome::Admitted(main), None) => {
                    all.push(admitted(new, 0));
                    assert_eq!(all.last(), Some(&main));
                }
                (Outcome::Refused { code, message }, Some(refusal)) => {
                    assert_eq!((code, message), refusal);
                    refusals.insert(code);
                }
                other => panic!("{n}: {other:?}"),
            }
            continue;
        };
        let record = &mut all[at];
        let id = record.command_id.clone();
        match step {
            3 => {
                let (started, deadline) = (now_ms - 1, now_ms + 7);
                let main = store
                    .mark_background_command_running(&id, started, deadline, now_ms)
                    .await;
                main.unwrap();
                record.run(started, deadline, now_ms);
            }
            4 => {
                let main = store.mark_background_command_stopping(&id, now_ms).await;
                main.unwrap();
                record.stop(now_ms);
            }
            5 => {
                let main = store.confirm_background_command_cleanup(&id, now_ms).await;
                main.unwrap();
                record.clean(now_ms);
            }
            _ => {
                let end = end(&mut rng, &id, now_ms);
                let ended = record.state.is_active();
                assert_eq!(record.settle(&end), ended);
                store.settle_background_command(end).await.unwrap();
            }
        }
        let main = store.background_command_by_id(&id).await.unwrap();
        assert_eq!(main.as_ref(), Some(&all[at]), "{n}");
    }
    let every = ["owner_capacity", "rate_limited", "session_capacity"];
    assert_eq!(refusals.into_iter().collect::<Vec<_>>(), every);
}

fn home(dir: &Path) -> Ledger {
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let evidence = RecoveryEvidence {
        deleted: &[],
        revoked: &[],
    };
    Ledger::start(HomeWriter::open(&home, 10, 1024, Startup::Live, evidence).unwrap())
}

/// Two commands that were both decided before either was stored.
#[test]
fn the_commit_counts_again() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = home(dir.path());
    ledger.install_core::<TaskTables>().unwrap();
    let begin = |n: usize, session: &str| {
        let entry = commands::Entry {
            record: admitted(new(n, session, 1), 0),
            asked: false,
            starting: false,
            unheard: None,
            told: false,
        };
        ledger.write(WriteClass::Control, move |home| {
            home.core::<TaskTables, _>(|tx| commands::begin(tx, &entry))
        })
    };
    for n in 0..4 {
        begin(n, "a").unwrap();
    }
    let refused = begin(4, "a").unwrap_err().to_string();
    assert_eq!(refused, "session_capacity");
    for n in 5..9 {
        begin(n, "b").unwrap();
    }
    let refused = begin(9, "c").unwrap_err().to_string();
    assert_eq!(refused, "owner_capacity");
}

#[tokio::test]
async fn open_tasks_move_as_they_are() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path()).await;
    let ledger = home(dir.path());
    let (path, floor) = (dir.path().join("home"), dir.path().join("floor"));
    let reader = ledger_format::WORK;
    std::fs::write(&floor, format!(r#"{{"schema":1,"readerSchema":{reader}}}"#)).unwrap();
    let mut rng = StdRng::seed_from_u64(1);
    let id = |n: usize| format!("bg-{n:03}");
    for n in 0..5 {
        let new = store.admit_background_command(new(n, ["a", "b"][n % 2], 1));
        new.await.unwrap();
    }
    // Nobody knows whether the first one was sent. The second one runs, and the
    // third one was asked to stop.
    for n in [1, 2] {
        let id = id(n);
        let runs = store.mark_background_command_running(&id, 2, 99, 2);
        runs.await.unwrap();
    }
    store
        .mark_background_command_stopping(&id(2), 3)
        .await
        .unwrap();
    // The last two are over, one of them with its cleanup open.
    for (n, cleanup) in [(3, Cleanup::Unconfirmed), (4, Cleanup::Confirmed)] {
        let mut end = end(&mut rng, &id(n), 5);
        end.cleanup_state = cleanup;
        (end.enqueue_notice, end.notice_text) = (true, Some("over".into()));
        store.settle_background_command(end).await.unwrap();
    }
    for (n, name) in ["brw-aaaaaa", "brw-bbbbbb"].into_iter().enumerate() {
        let browser = NewBrowser {
            browser_id: name.into(),
            label: name.into(),
            machine_id: "host-b".into(),
            instance_id: "i".into(),
            start_url: None,
            folder_id: None,
            position: 1,
        };
        let operation = format!("op-{n}");
        let new = store.create_standalone_browser("owner", (&operation, "hash"), &browser, 7);
        new.await.unwrap();
    }
    let reset = ("request", 0);
    let reset = store.begin_standalone_browser_reset("owner", "brw-aaaaaa", reset);
    reset.await.unwrap().unwrap();

    let main = TaskTables::read_main(&store).await.unwrap();
    let commands: Vec<_> = main
        .commands
        .iter()
        .map(|entry| (entry.record.state, entry.record.is_held(), entry.told))
        .collect();
    assert_eq!(commands[0], (State::Starting, true, false));
    assert_eq!(commands[1], (State::Running, true, false));
    assert_eq!(commands[2], (State::Stopping, true, false));
    assert_eq!((commands[3].1, commands[3].2), (true, true));
    assert_eq!((commands[4].1, commands[4].2), (false, true));
    // Whether a start was sent is not known. So it counts as asked.
    assert!(main.commands.iter().all(|one| one.asked && !one.starting));
    let pending: Vec<_> = main.browsers.iter().map(|(_, one)| one.pending()).collect();
    assert_eq!((pending, main.receipts.len()), (vec![true, false], 2));

    let told = "UPDATE background_command_notices SET state='consumed'";
    store.execute_for_test(told).await.unwrap();
    let hold = store.hold_notices().unwrap();
    store
        .prepare_call_outbox_for_test(&path, &ledger)
        .await
        .unwrap();
    let moves = || store.move_notices_for_test(&hold, &path, &ledger, &floor);
    for point in ["after the mark", "before the ledger commit"] {
        assert!(failing_at(point, moves()).await.is_err(), "{point}");
        assert!(ledger.read(TaskTables::read).unwrap().commands.is_empty());
    }
    for _ in 0..2 {
        moves().await.unwrap();
        assert_eq!(ledger.read(TaskTables::read).unwrap(), main);
        let to_ask = ledger.read(|db| commands::to_reconcile(db, "host-b"));
        assert_eq!(to_ask.unwrap().len(), 4, "the Machine is asked about each");
        let late = store.admit_background_command(new(9, "c", 9)).await;
        assert!(late.is_err());
        let late = store.settle_background_command(end(&mut rng, &id(1), 9));
        assert!(late.await.is_err());
        let late = store.record_standalone_profile_revision("owner", "brw-aaaaaa", 5);
        assert!(late.await.is_err());
    }
}

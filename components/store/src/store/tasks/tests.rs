use rand::{Rng as _, SeedableRng as _, rngs::StdRng};

use super::*;
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup, WriteClass},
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
async fn only_finished_tasks_move() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path()).await;
    let ledger = home(dir.path());
    let (path, floor) = (dir.path().join("home"), dir.path().join("floor"));
    let reads = |reader: u32| {
        let text = format!(r#"{{"schema":1,"readerSchema":{reader}}}"#);
        std::fs::write(&floor, text).unwrap();
    };
    let mut rng = StdRng::seed_from_u64(1);
    for n in 0..3 {
        store
            .admit_background_command(new(n, "a", 1))
            .await
            .unwrap();
        let mut end = end(&mut rng, &format!("bg-{n:03}"), 5);
        end.cleanup_state = Cleanup::Confirmed;
        (end.enqueue_notice, end.notice_text) = (n > 0, Some("over".into()));
        if n < 2 {
            store.settle_background_command(end).await.unwrap();
        }
    }
    let browser = NewBrowser {
        browser_id: "brw-abc123".into(),
        label: "one".into(),
        machine_id: "host-b".into(),
        instance_id: "i".into(),
        start_url: None,
        folder_id: None,
        position: 1,
    };
    store
        .create_standalone_browser("owner", ("op", "hash"), &browser, 7)
        .await
        .unwrap();
    let reset = ("request", 0);
    let reset = store.begin_standalone_browser_reset("owner", "brw-abc123", reset);
    reset.await.unwrap().unwrap();

    reads(ledger_format::TASKS);
    assert!(store.move_tasks(&path, &ledger, &floor).await.is_err());
    reads(ledger_format::TASKS - 1);
    let early = store.move_tasks_for_test(&path, &ledger, &floor).await;
    assert!(early.is_err());
    reads(ledger_format::TASKS);
    let open = store.move_tasks_for_test(&path, &ledger, &floor).await;
    assert!(format!("{:#}", open.unwrap_err()).contains("1 background commands"));
    let mut last = end(&mut rng, "bg-002", 5);
    last.cleanup_state = Cleanup::Unconfirmed;
    store.settle_background_command(last).await.unwrap();
    let open = store.move_tasks_for_test(&path, &ledger, &floor).await;
    assert!(format!("{:#}", open.unwrap_err()).contains("1 background commands"));
    let clean = store.confirm_background_command_cleanup("bg-002", 6).await;
    assert!(clean.unwrap(), "nothing is held up by a refused move");
    let open = store.move_tasks_for_test(&path, &ledger, &floor).await;
    assert!(format!("{:#}", open.unwrap_err()).contains("1 browsers"));
    let settled = store.settle_standalone_browser_reset("owner", "brw-abc123", "request", Some(1));
    settled.await.unwrap();

    let main = TaskTables::read_main(&store).await.unwrap();
    assert_eq!(main.commands.len(), 3);
    assert_eq!((main.browsers.len(), main.receipts.len()), (1, 1));
    let told: Vec<_> = main.commands.iter().map(|entry| entry.told).collect();
    assert_eq!(told, [false, true, false]);
    for point in ["after the mark", "before the ledger commit"] {
        let moved = failing_at(point, store.move_tasks_for_test(&path, &ledger, &floor));
        assert!(moved.await.is_err(), "{point}");
        let label = format!("after {point}");
        let update = crate::store::standalone_browsers::Update {
            label: Some(label.clone()),
            ..Default::default()
        };
        let row = store.standalone_browser("owner", "brw-abc123").await;
        let revision = row.unwrap().unwrap().revision;
        let changed = store.update_standalone_browser(
            "owner",
            (&label, "hash"),
            ("brw-abc123", revision),
            &update,
            8,
        );
        changed.await.unwrap();
    }
    let main = TaskTables::read_main(&store).await.unwrap();
    for _ in 0..2 {
        store
            .move_tasks_for_test(&path, &ledger, &floor)
            .await
            .unwrap();
        assert_eq!(ledger.read(TaskTables::read).unwrap(), main);
        let late = store.admit_background_command(new(9, "b", 9)).await;
        assert!(late.is_err());
        let late = store.settle_standalone_browser_reset("owner", "brw-abc123", "x", None);
        late.await.unwrap();
        let late = store.record_standalone_profile_revision("owner", "brw-abc123", 5);
        assert!(late.await.is_err());
    }
}

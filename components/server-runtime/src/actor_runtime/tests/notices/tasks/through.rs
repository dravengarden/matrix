//! The same calls to a Store that has its commands and browsers, and to one whose
//! rows have moved.
use super::*;
use super::{super::workflows::located, browsers};
use crate::store::{
    NoticeDeliveryState,
    standalone_browsers::{Mutated, NewBrowser, StandaloneBrowser as Browser, Update},
};

/// As many as one session may have.
const COMMANDS: usize = 4;
const BROWSERS: usize = 4;

/// Both Stores begin with this.
async fn begin(store: &Store) -> Result<()> {
    for n in 0..COMMANDS {
        let new = AdmitBackgroundCommand {
            command_id: format!("bg-{n}"),
            session_id: "s".into(),
            owner_user_id: "owner".into(),
            provider_account_id: String::new(),
            target_machine_id: "host-b".into(),
            operation_id: format!("op-{n}"),
            args_hash: "h".into(),
            expected_clear_generation: Some(0),
            command_preview: "run".into(),
            cwd: "/tmp".into(),
            deadline_ms: 50,
            now_ms: 1,
        };
        store.admit_background_command(new).await?;
        assert!(
            store
                .background_command_by_id(&format!("bg-{n}"))
                .await?
                .is_some()
        );
    }
    Ok(())
}

fn record(record: Record) -> String {
    format!("{:?}", without_clock(record))
}

fn mutated(answer: Mutated) -> String {
    let browser = |browser: Browser| format!("{:?}", browsers::without_clock(browser));
    match answer {
        Mutated::Done(value) => browser(serde_json::from_value(value).unwrap()),
        Mutated::Refused(code) => code.into(),
        Mutated::Conflict(one) => format!("conflict {}", browser(one)),
    }
}

/// What the host does with a command, and what the Store answers.
async fn command(store: &Store, rng: &mut StdRng, step: usize) -> Result<String> {
    // The last one is not known.
    let id = format!("bg-{}", rng.gen_range(0..=COMMANDS));
    let now = 1_000 + step as i64;
    let known = store.background_command_by_id(&id).await?;
    let kind = rng.gen_range(0..9);
    let statuses = [
        TerminalStatus::Completed,
        TerminalStatus::Failed,
        TerminalStatus::Stopped,
    ];
    let status = statuses[rng.gen_range(0..3)];
    let (clean, tell) = (rng.gen_bool(0.5), rng.gen_bool(0.7));
    let answer = match (kind, known) {
        (0..=1, _) => {
            let runs = store.mark_background_command_running(&id, 11, 99, now);
            format!("runs {}", runs.await?)
        }
        (2, _) => {
            let stops = store.mark_background_command_stopping(&id, now).await?;
            format!("stops {:?}", stops.map(record))
        }
        (3, _) => {
            let clean = store.confirm_background_command_cleanup(&id, now).await?;
            format!("clean {clean}")
        }
        (4, _) => {
            let reason = ["result_read", "stopped_by_caller"][usize::from(clean)];
            let notice = completion_id_for_bg_command(&id);
            // Nobody uses the answer.
            store
                .mark_call_notice_consumed("s", &notice, reason, None, now)
                .await?;
            "known".into()
        }
        (5, Some(known)) => {
            let end = rules::missing(&known, now);
            let ended = store.settle_background_command(end).await?;
            format!("missing {:?}", ended.map(record))
        }
        (_, Some(known)) => {
            let report = report(&id, status, clean, step);
            let end = rules::reported(&known, report, tell, now);
            let ended = store.settle_background_command(end).await?;
            format!("ended {:?}", ended.map(record))
        }
        (_, None) => "unknown".into(),
    };
    Ok(format!("{id} {answer}"))
}

/// What the owner and the Machine do with a browser.
async fn browser(store: &Store, rng: &mut StdRng, step: usize) -> Result<String> {
    let id = format!("brw-{:06}", rng.gen_range(0..BROWSERS));
    let owner = ["owner", "other"][usize::from(rng.gen_bool(0.05))];
    let known = store.standalone_browser(owner, &id).await?;
    let (kind, wrong) = (rng.gen_range(0..10), rng.gen_bool(0.1));
    let operation = format!("o{}", rng.gen_range(0..80));
    let hash = ["h", "other"][usize::from(rng.gen_bool(0.2))];
    let request = format!("r{}", rng.gen_range(0..2));
    let by = (operation.as_str(), hash);
    // The actor takes the time of the clock, and old receipts go by it.
    let now = chrono::Utc::now().timestamp_millis();
    let revision = known.as_ref().map_or(1, |browser| browser.revision) + u64::from(wrong);
    let answer = match kind {
        0..=2 => {
            let new = NewBrowser {
                browser_id: id.clone(),
                label: format!("b{step}"),
                machine_id: "host-b".into(),
                instance_id: "i".into(),
                start_url: (!wrong).then(|| "https://example.com/".into()),
                folder_id: None,
                position: 1,
            };
            // Two owners never have the same ID. A second one of the same owner is an
            // error, wherever the browsers are.
            let created = store.create_standalone_browser("owner", by, &new, now);
            created.await.map_or_else(|_| "taken".into(), mutated)
        }
        3 => {
            let update = Update {
                label: Some(format!("l{step}")),
                folder_id: wrong.then_some(None),
                position: None,
            };
            let to = (id.as_str(), revision);
            let changed = store.update_standalone_browser(owner, by, to, &update, now);
            mutated(changed.await?)
        }
        4 => {
            let to = (id.as_str(), revision);
            let deleting = store.begin_standalone_browser_delete(owner, by, to, now);
            mutated(deleting.await?)
        }
        5 => {
            let revoke = known.and_then(|browser| browser.revoke_operation_id);
            let revoke = revoke.filter(|_| !wrong).unwrap_or("wrong".into());
            let gone = store.finish_standalone_browser_delete(owner, &id, &revoke);
            format!("gone {}", gone.await?)
        }
        6 => {
            let reset = (request.as_str(), revision);
            let reset = store.begin_standalone_browser_reset(owner, &id, reset);
            format!("{:?}", reset.await?.map(browsers::without_clock))
        }
        7 => {
            let done = (!wrong).then_some(step as u64);
            store
                .settle_standalone_browser_reset(owner, &id, &request, done)
                .await?;
            "settled".into()
        }
        8 => {
            let revision = step as u64;
            store
                .record_standalone_profile_revision(owner, &id, revision)
                .await?;
            "profile".into()
        }
        _ => {
            let first = store.claim_standalone_start_navigation(owner, &id, now);
            format!("claimed {}", first.await?)
        }
    };
    Ok(format!("{id} {answer}"))
}

/// Everything that both Stores show. The answer of a session is only in the ledger, so
/// a notice that it has is the same as one that waits. The text of a notice is for the
/// session alone after the move, and the host does not read it any more.
async fn shown(store: &Store) -> Result<Vec<String>> {
    let mut all = Vec::new();
    for n in 0..COMMANDS {
        let id = format!("bg-{n}");
        all.push(record(store.background_command_by_id(&id).await?.unwrap()));
        let notice = completion_id_for_bg_command(&id);
        let notice = store.background_command_notice("s", &notice).await?;
        all.push(match notice {
            None => "no notice".into(),
            Some(one) if one.state == NoticeDeliveryState::Enqueued => "unsent".into(),
            Some(one) => format!("{:?} {:?}", one.state, one.reason),
        });
    }
    let browsers = store.standalone_browsers("owner").await?;
    let mut browsers: Vec<_> = browsers
        .into_iter()
        .map(|one| format!("{:?}", browsers::without_clock(one)))
        .collect();
    browsers.sort();
    all.extend(browsers);
    Ok(all)
}

/// Any order of calls before and after the move. The answers and the rows are the same,
/// the main Store gets no row, and nothing is started.
#[tokio::test]
async fn a_moved_store_answers_as_it_did() -> Result<()> {
    let mut kinds = BTreeSet::new();
    for seed in 0..12 {
        let (old, new, home) = (tempdir()?, tempdir()?, tempdir()?);
        let main = main_store(old.path()).await?;
        let mut other = main_store(new.path()).await?;
        for store in [&main, &other] {
            begin(store).await?;
        }
        let host = tasks_home(home.path()).await?;
        for step in 0..160 {
            if step == 20 {
                super::super::moved::import(&other, &host, home.path()).await?;
                drop(other);
                other = located(new.path(), home.path(), &host).await?;
            }
            let mut answers = Vec::new();
            for store in [&main, &other] {
                let mut rng = StdRng::seed_from_u64(seed * 1_000 + step as u64);
                answers.push(if rng.gen_bool(0.4) {
                    command(store, &mut rng, step).await?
                } else {
                    browser(store, &mut rng, step).await?
                });
            }
            assert_eq!(answers[1], answers[0], "seed {seed} step {step}");
            kinds.extend(answers[0].split(' ').nth(1).map(ToOwned::to_owned));
            arrive(&host).await?;
            let case = format!("seed {seed} step {step} {}", answers[0]);
            assert_eq!(shown(&other).await?, shown(&main).await?, "{case}");
        }
        assert_eq!(host.scalar("SELECT count(*) FROM effects"), 0);
        assert!(host.parked_deliveries(10)?.is_empty());
        host.shutdown().await?;
    }
    for kind in [
        "runs",
        "stops",
        "clean",
        "known",
        "missing",
        "ended",
        "unknown",
        "gone",
        "taken",
        "settled",
        "profile",
        "claimed",
        "conflict",
        "Err(\"browser_busy\")",
        "browser_deleting",
        "browser_not_found",
        "operation_reused",
    ] {
        assert!(kinds.contains(kind), "{kind}: {kinds:?}");
    }
    Ok(())
}

//! Sessions whose rows stay in the main Store while their notices are in the ledger,
//! compared with a main Store that has both.
use std::{collections::HashMap, time::Duration};

use anyhow::Context as _;
use futures::future::BoxFuture;
use tokio::sync::watch;

use super::{
    moved::import,
    tasks::{main_store, report, tasks_home},
    workflows::located,
    *,
};
use crate::{
    agent_model::{Event, Status},
    machine_protocol::background_command::TerminalStatus,
    model::Envelope,
    server::background_commands::rules,
    store::{
        Store,
        background_commands::{AdmitBackgroundCommand, completion_id_for_bg_command},
    },
};

const NOTICES: usize = 6;

fn notice(n: usize) -> String {
    completion_id_for_bg_command(&format!("bg-{n}"))
}

/// Their commands have ended, and nobody was told yet.
async fn begin(store: &Store) -> Result<()> {
    for n in 0..NOTICES {
        let id = format!("bg-{n}");
        let new = AdmitBackgroundCommand {
            command_id: id.clone(),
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
        let known = store.background_command_by_id(&id).await?;
        let known = known.context("not admitted")?;
        let report = report(&id, TerminalStatus::Completed, true, n);
        let end = rules::reported(&known, report, true, 2);
        store.settle_background_command(end).await?;
    }
    Ok(())
}

fn event(rng: &mut StdRng, seq: u64) -> Envelope {
    let prompt = || {
        let content = json!({"type": "text", "text": "x"});
        let update = json!({"sessionUpdate": "user_message_chunk", "content": content});
        Event::Update { update }
    };
    let end = |reason: &str| Event::TurnEnd {
        stop_reason: reason.into(),
        usage: None,
    };
    let stops = Event::Lifecycle {
        status: Status::Crashed,
        detail: None,
    };
    let told = Some(notice(rng.gen_range(0..NOTICES)));
    let (cmid, event) = match rng.gen_range(0..20) {
        0..=6 => (told, prompt()),
        7..=8 => (Some(format!("user-{seq}")), prompt()),
        9..=11 => (None, prompt()),
        12..=17 => (None, end("end_turn")),
        18 => (None, end("cancelled")),
        _ => (None, stops),
    };
    Envelope {
        session_id: "s".into(),
        seq,
        cmid,
        event,
    }
}

async fn shown(store: &Store) -> Result<Vec<String>> {
    let mut all = Vec::new();
    for n in 0..NOTICES {
        let one = store.background_command_notice("s", &notice(n)).await?;
        let one = one.context("no notice")?;
        all.push(format!(
            "{:?} {:?} {:?}",
            one.state, one.echo_seq, one.reason
        ));
    }
    Ok(all)
}

/// The rows of the main Store settle a notice in the ledger as they settled it before
/// the move, also when the Controller stopped before it could read them.
#[tokio::test]
async fn rows_of_the_main_store_settle_moved_notices() -> Result<()> {
    let mut seen = BTreeSet::new();
    for seed in 0..24 {
        let (old, new, home) = (tempdir()?, tempdir()?, tempdir()?);
        let main = main_store(old.path()).await?;
        let mut other = main_store(new.path()).await?;
        for store in [&main, &other] {
            begin(store).await?;
        }
        let host = tasks_home(home.path()).await?;
        let mut rng = StdRng::seed_from_u64(seed);
        let (mut seq, mut follows) = (0, None);
        for step in 0..14 {
            if step == 3 {
                import(&other, &host, home.path()).await?;
            }
            // Until the next start, nobody reads the new rows to the actor.
            let stops = follows.is_none() || rng.gen_bool(0.2);
            if step >= 3 && stops {
                if let Some((stop, running)) = follows.take() {
                    let stop: watch::Sender<bool> = stop;
                    let running: tokio::task::JoinHandle<()> = running;
                    stop.send_replace(true);
                    running.await?;
                }
                drop(other);
                other = located(new.path(), home.path(), &host).await?;
            }
            let events: Vec<_> = (0..rng.gen_range(1..5))
                .map(|n| event(&mut rng, seq + n))
                .collect();
            seq += events.len() as u64;
            let next = HashMap::from([("s".to_owned(), seq)]);
            for store in [&main, &other] {
                store.upsert_event_batch(&events, &next).await?;
            }
            if step >= 3 && follows.is_none() {
                let (stop, stopped) = watch::channel(false);
                let store = other.clone();
                let running = tokio::spawn(async move {
                    let stored = |_: String| Box::pin(async { Ok(()) }) as BoxFuture<'static, _>;
                    store.follow_moved_notices(stopped, &stored).await;
                });
                follows = Some((stop, running));
            }
            let expected = shown(&main).await?;
            for _ in 0..500 {
                if shown(&other).await? == expected {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(shown(&other).await?, expected, "seed {seed} step {step}");
            seen.extend(expected);
        }
        if let Some((stop, running)) = follows {
            stop.send_replace(true);
            running.await?;
        }
        for table in ["deliveries", "effects"] {
            let sql = format!("SELECT count(*) FROM {table}");
            assert_eq!(host.scalar(&sql), 0, "a row sends nothing");
        }
        host.shutdown().await?;
    }
    for state in ["Enqueued", "Accepted", "Consumed", "Unknown"] {
        assert!(seen.iter().any(|one| one.starts_with(state)), "{state}");
    }
    Ok(())
}

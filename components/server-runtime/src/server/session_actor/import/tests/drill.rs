//! Session and placement adapters for the offline Store rehearsal.
use super::{
    Arc, Desk, RemoteRuntime, Reports, RuntimeRouter, SCOPE, SessionActor, SessionTables, Store,
    TranscriptTables, hub_of, locate, mpsc, restore_hub_from_store, watch,
};
use crate::{
    actor_ledger::{DEFAULT_WAL_CAP_FRAMES, HomeWriter, Ledger},
    actor_runtime::{
        TurnAdmission,
        tests::{fixtures, start_admitted},
    },
    project_placement::{Places, Store as Placement},
    store::{
        DomainPlace,
        fixtures::drill::{Step, belongs, outcome},
        session_marks::LeftOut,
    },
};
use anyhow::Result;

fn writer(step: &Step) -> Result<HomeWriter> {
    HomeWriter::open_before_start(&step.home, DEFAULT_WAL_CAP_FRAMES)
}

fn placement(step: &Step) -> Result<&'static str> {
    let places = Places {
        directory: step.root.clone(),
        home: Some(step.home.clone()),
    };
    let store = Placement::open(places.locate()?, None)?;
    if matches!(store.place(), DomainPlace::Lost | DomainPlace::Unreadable) {
        return Ok("refused");
    }
    let ledger = Ledger::start(writer(step)?);
    store.connect(&places, &ledger)?;
    let before = serde_json::to_value(store.snapshot())?;
    match step.action.as_str() {
        "forward" if store.place() == DomainPlace::Home => return Ok("already"),
        "forward" => store.move_to_home_for_test(&places, &ledger, &step.floor)?,
        "back" => store.move_to_file(&places, &ledger)?,
        _ => {}
    }
    if before != serde_json::to_value(store.snapshot())? {
        return Ok("different");
    }
    Ok(match store.place() {
        DomainPlace::Home => "home",
        DomainPlace::Main => "main",
        _ => "refused",
    })
}

async fn desk(step: &Step, store: Store) -> Result<Desk> {
    locate(&store, &step.root).await;
    let (stop, stopped) = watch::channel(false);
    let (hub, writer_task) = hub_of(&store, stopped);
    let (tx, left) = mpsc::channel(8);
    hub.set_dispatch_tx(tx);
    let admission = TurnAdmission::new(
        "example.com",
        "https://example.com",
        vec![fixtures::owner_key()],
        Default::default(),
        |_| Ok(()),
    )?;
    let host = start_admitted(writer(step)?, admission).await?;
    let actor = SessionActor::new(host.cas().clone()).shown_in(hub.clone());
    let host = Arc::new(host.with_rust_actor(actor));
    host.ledger().install_core::<SessionTables>()?;
    host.ledger().install_core::<TranscriptTables>()?;
    restore_hub_from_store(&store, &hub).await?;
    let reports = Reports::new(host.clone(), SCOPE.to_owned(), hub.clone());
    reports.show_all()?;
    let awaited = hub.awaited_actors();
    hub.admit_left_out(
        awaited
            .iter()
            .filter(|(_, there)| *there)
            .map(|(id, _)| id.as_str()),
    );
    let desk = Desk {
        store,
        hub,
        host,
        router: RuntimeRouter::new(),
        left,
        stop,
        writer: writer_task,
        ops: 0,
        dir: tempfile::tempdir_in(&step.root)?,
        ledger_copy: Some(step.home.clone()),
    };
    desk.flushed().await;
    Ok(desk)
}

async fn forward(step: &Step, desk: &Desk) -> Result<&'static str> {
    let mut ids = vec![];
    let mut skipped = false;
    let left = desk.store.left_out_sessions().await?;
    for id in desk.store.session_ids().await? {
        if left.contains_key(&id)
            || !belongs(
                &desk.store.transcript_providers(&id).await?,
                &step.domain[9..],
            )
        {
            continue;
        }
        let stored = desk.main_of(&id).await;
        if !crate::session_import::refusals(&stored).is_empty()
            || !desk.hub.ensure_resident(&id, "rehearsal").await?
        {
            skipped = true;
            continue;
        }
        desk.hub.keep_output_in_ledger(&id);
        desk.hub.learn_durable_output(&id, []);
        let Some(info) = desk.hub.session_info(&id) else {
            skipped = true;
            continue;
        };
        if !desk.router.connected(&info.meta.machine_id) {
            desk.router.install(
                info.meta.machine_id.clone(),
                RemoteRuntime::for_test(desk.hub.clone(), vec![]),
            );
        }
        if desk.moves().to_actor(&id).await.is_err() {
            skipped = true;
            continue;
        }
        ids.push(id);
        step.remember(&ids)?;
    }
    Ok(match (ids.is_empty(), skipped) {
        (true, true) => "ineligible session",
        (true, false) => "empty",
        (false, true) => "partial",
        _ => "home",
    })
}

async fn sessions(step: &Step) -> Result<&'static str> {
    let url = format!(
        "sqlite://{}?mode=rw",
        step.root.join("main.sqlite").display()
    );
    let store = Store::connect(&url, step.root.join("artifacts")).await?;
    store.observe_origin(step.home.clone()).await?;
    store.runs_session_actors();
    store
        .settle_session_marks(Some(step.home.clone()), Some(&step.floor))
        .await?;
    if step.action == "verify" || step.action == "older" {
        let left = store.left_out_sessions().await?;
        let mut owners = std::collections::BTreeSet::new();
        for id in step.remembered()? {
            owners.insert(match left.get(&id) {
                Some(LeftOut::Unavailable(_)) => "refused",
                Some(LeftOut::Moved { .. }) => "home",
                None => "main",
            });
        }
        return Ok(if owners.len() == 1 {
            *owners.first().unwrap()
        } else {
            "partial"
        });
    }
    let desk = desk(step, store).await?;
    let result = if step.action == "forward" {
        forward(step, &desk).await?
    } else {
        for id in step.remembered()? {
            desk.moves().to_hub(&id).await?;
        }
        "main"
    };
    desk.flushed().await;
    Ok(result)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "only through components/store/tests/move-rehearsal/run.py"]
async fn step() -> Result<()> {
    let step = Step::take()?;
    let result = if step.domain == "placement" {
        placement(&step)
    } else {
        sessions(&step).await
    };
    step.done(result.unwrap_or_else(|e| outcome(&e)))
}

//! One data directory over several starts, with each domain in either place.
use std::path::Path;

use super::*;
use crate::{
    project_placement::Policy,
    server::{
        home_admission_http::startup::OpenedHomeAdmission,
        principal::tests::{open, state, store},
    },
    store::{
        RuntimeIncidentWrite,
        agent_api_operations::Admission,
        experiments::{ExperimentActorKind, ExperimentPolicyFloors, ExperimentSpec},
        fixtures::{leave_one_connection, session},
        reader_floor::AgentRevision,
        session_pinned_docs::PinnedDocInput,
    },
};

mod real_rows;
mod startup;

/// Those that a person can move there while the Controller runs. The deliveries have tests of their own
/// (`notifications_delivery_tests.rs`).
const DOMAINS: [Domain; 6] = [
    Domain::Placement,
    Domain::Receipts,
    Domain::Experiments,
    Domain::Catalog,
    Domain::PinnedDocuments,
    Domain::Incidents,
];
/// Those of them that a person can also move back.
const BACK: [Domain; 2] = [Domain::Placement, Domain::Catalog];
const REFUSED: &str = "rollback_release_unverified";

struct Server {
    store: Store,
    placement: project_placement::Store,
    domains: Arc<HomeDomains>,
    home: OpenedHomeAdmission,
}

fn args(dir: &Path) -> ServeArgs {
    let mut args = ServeArgs::test_plugin_check(dir);
    let config = dir.join("home.json");
    std::fs::write(&config, json!({"state_dir": state(dir)}).to_string()).unwrap();
    args.home_admission_config = Some(config);
    args.ledger_reader_floor = Some(dir.join("floor"));
    args
}

async fn locate(args: &ServeArgs, store: &Store) {
    use super::super::startup_restore::{locate_moved, locate_records};
    locate_moved(args, store).await.unwrap();
    locate_records(args, store).await.unwrap();
}

async fn connected(
    store: &Store,
    placement: &project_placement::Store,
    files: Files,
    home: &OpenedHomeAdmission,
) -> Arc<HomeDomains> {
    let deliveries = Arc::<Deliveries>::default();
    let home = &home.service;
    let domains = connect(
        Some(store),
        placement,
        files,
        &deliveries,
        home,
        Arc::default(),
    )
    .await;
    deliveries.connect(Some(store), Some(home)).await.unwrap();
    domains.unwrap()
}

/// The database with its log.
fn move_ledger(from: &Path, to: &Path) {
    for name in ["home.sqlite3-shm", "home.sqlite3-wal", "home.sqlite3"] {
        match std::fs::rename(from.join(name), to.join(name)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            moved => moved.unwrap(),
        }
    }
}

fn set_floor(dir: &Path, reader: u32) {
    let text = json!({"schema": 1, "readerSchema": reader}).to_string();
    std::fs::write(dir.join("floor"), text).unwrap();
}

impl Server {
    /// In the order of a real start. The answers before the Home is open are
    /// those of the last server.
    async fn start(dir: &Path) -> Self {
        let args = args(dir);
        let store = store(dir).await;
        locate(&args, &store).await;
        let (placement, files) = open_placement(&args).unwrap();
        let before = answers(&store, &placement).await;
        let home = open(dir).await;
        let domains = connected(&store, &placement, files, &home).await;
        assert_eq!(answers(&store, &placement).await, before);
        Self {
            store,
            placement,
            domains,
            home,
        }
    }

    /// Everything a request could ask.
    async fn answers(&self) -> Value {
        answers(&self.store, &self.placement).await
    }

    async fn stop(self) {
        let runtime = Arc::downgrade(&self.home.runtime().unwrap());
        drop(self);
        for _ in 0..4_000 {
            if runtime.strong_count() == 0 {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        panic!("something still uses the Home");
    }

    /// What a later release does, which writes all formats.
    async fn move_there(&self, domain: Domain) {
        let parts = &self.domains.parts;
        let home = parts.files.places.home.clone().unwrap();
        let floor = parts.files.floor.clone().unwrap();
        let (store, ledger) = (&parts.store, &parts.ledger);
        match domain {
            Domain::Placement => parts
                .placement(move |own| {
                    let places = &own.files.places;
                    own.placement
                        .move_to_home_for_test(places, &own.ledger, &floor)
                })
                .await
                .unwrap(),
            Domain::Usage => unreachable!("only at start"),
            Domain::Receipts => {
                let moved = store.move_receipts_for_test(&home, ledger, &floor).await;
                assert!(moved.unwrap().receipts > 0);
            }
            Domain::Experiments => store
                .move_experiments_for_test(&home, ledger, &floor)
                .await
                .unwrap(),
            Domain::Catalog => store
                .move_catalog_for_test(&home, ledger, &floor)
                .await
                .unwrap(),
            Domain::PinnedDocuments => store
                .move_pins_for_test(&home, ledger, &floor)
                .await
                .unwrap(),
            Domain::Incidents => store
                .move_incidents_for_test(&home, ledger, &floor)
                .await
                .unwrap(),
            Domain::Notifications => {
                let service = parts.home.upgrade().unwrap();
                let moving = store.move_notifications_for_test(ledger, &floor);
                let moved = parts.deliveries.move_there(store, &service, moving).await;
                moved.unwrap();
            }
            Domain::Library | Domain::SignIns | Domain::Work => {
                unreachable!("only a start moves them")
            }
        }
    }

    async fn places(&self) -> [DomainPlace; 6] {
        let mut places = [DomainPlace::Lost; 6];
        for (at, domain) in DOMAINS.into_iter().enumerate() {
            places[at] = self.domains.parts.place(domain).await.unwrap();
        }
        places
    }

    /// One more of each kind.
    async fn change(&self, number: usize) {
        let operation = format!("operation-{number}");
        let admitted = self
            .store
            .admit_agent_operation("owner", "one", &operation, "hash")
            .await
            .unwrap();
        assert!(matches!(admitted, Admission::New));
        self.store
            .finish_agent_operation("owner", "one", &operation, &json!({"answer": number}))
            .await
            .unwrap();
        let name = format!("agent {number}");
        self.store
            .create_agent("owner", &name, &definition(), None)
            .await
            .unwrap();
        self.store
            .create_experiment(
                "owner",
                &experiment(number),
                ExperimentPolicyFloors::default(),
                ExperimentActorKind::HumanUi,
                None,
                r#"{"kind":"human"}"#,
                None,
                "one more",
            )
            .await
            .unwrap();
        let text = format!("text {number}");
        let pin = pin(&text);
        self.store
            .create_or_update_pinned_doc("owner", "one", None, &pin, &text, 1)
            .await
            .unwrap();
        self.store
            .upsert_runtime_incident(&incident(number))
            .await
            .unwrap();
        let placement = self.placement.clone();
        spawn_blocking(move || {
            let revision = placement.snapshot().revision;
            placement.update(&revision, format!("m{number}"), Policy::default(), true)
        })
        .await
        .unwrap()
        .unwrap();
    }
}

fn definition() -> AgentRevision {
    serde_json::from_value(json!({
        "runtime": "codex", "backend_id": "codex.openai", "account_id": "a",
        "model": "m", "effort": "low", "override_policy": {}, "placement": {},
        "tools": [], "mcp_bindings": [], "skills": ["commit"], "budgets": {},
        "concurrency": 1, "roles": [], "unattended_eligible": false
    }))
    .unwrap()
}

fn experiment(number: usize) -> ExperimentSpec {
    let arm = |id: &str, role: &str| {
        json!({
            "id": id, "role": role, "weight_bps": 5000,
            "overrides": {"prompt": {"call_profile_id": id, "guidance_digest": "d"}}
        })
    };
    serde_json::from_value(json!({
        "schema": 1, "id": format!("experiment-{number}"), "name": "Moves",
        "layer": "prompt", "seed": "seed",
        "preregistration": {
            "primary_metric": "tokens_per_turn_ratio",
            "planned_cells": [{"provider": "codex", "model": "*"}]
        },
        "arms": [arm("control", "control"), arm("treatment", "treatment")],
        "targeting": {"providers": ["codex"]}
    }))
    .unwrap()
}

fn incident(number: usize) -> RuntimeIncidentWrite {
    RuntimeIncidentWrite {
        id: format!("incident-{number}"),
        occurred_at_ms: i64::try_from(number).unwrap(),
        source: "controller".into(),
        classification: "crash".into(),
        severity: "error".into(),
        state: "active".into(),
        summary: "it ended".into(),
        fingerprint: "f".into(),
        session_id: Some("one".into()),
        client_id: None,
        machine_id: None,
        trace_id: None,
        build: None,
        evidence_start_ms: 0,
        evidence_end_ms: 1,
        detail: json!({"number": number}),
    }
}

fn pin(title: &str) -> PinnedDocInput {
    serde_json::from_value(json!({
        "presented_by": "agent", "source_kind": "workspace_file", "title": title,
        "title_source": "agent", "request_feedback": true,
        "revision": {"revision_label": "Current"}
    }))
    .unwrap()
}

async fn answers(store: &Store, placement: &project_placement::Store) -> Value {
    let mut receipts = Vec::new();
    for number in 0..15 {
        let operation = format!("operation-{number}");
        let receipt = store
            .agent_operation_receipt("owner", "one", &operation)
            .await
            .unwrap();
        receipts.push(json!([receipt.is_some(), receipt.flatten()]));
    }
    let experiments = store.list_experiments("owner", None, None, 50, 0).await;
    let mut agents = Vec::new();
    for (id, agent) in store.agents("owner").await.unwrap() {
        let pins = store.agent_resources("owner", &id, 1).await.unwrap();
        agents.push(json!([id, agent.name, agent.definition, pins]));
    }
    let mut pins = Vec::new();
    let docs = store
        .list_session_pinned_docs("owner", "one")
        .await
        .unwrap();
    for doc in docs {
        let text = store
            .get_pinned_doc_snapshot("owner", &doc.snapshot_sha)
            .await;
        pins.push(json!([doc, text.unwrap().unwrap().content_bytes]));
    }
    json!({
        "pins": pins,
        "incidents": store.runtime_incidents(500).await.unwrap(),
        "agents": agents,
        "heads": store.resource_heads("owner").await.unwrap(),
        "receipts": receipts,
        "experiments": experiments.unwrap(),
        "placement": placement.snapshot(),
    })
}

/// Covers all that the ledger can have, also those that have only a provisional number.
/// With the number of the sign-ins the host would say that calls can have moved.
fn newest() -> u32 {
    // The work has no released format yet.
    let taken = |domain: &Domain| !matches!(domain, Domain::SignIns | Domain::Work);
    let domains = Domain::ALL.into_iter().filter(taken);
    domains.map(Domain::format).max().unwrap()
}

async fn seeded(dir: &Path) -> Server {
    set_floor(dir, newest());
    let first = store(dir).await;
    first
        .execute_sql_for_test(
            "INSERT INTO users(id, username, password_algo, password_hash)
             VALUES ('owner', 'owner', 'none', 'unavailable')",
        )
        .await
        .unwrap();
    let mut one = session("one");
    one.owner_user_id = Some("owner".into());
    first.insert_session(&one).await.unwrap();
    drop(first);
    let server = Server::start(dir).await;
    server.change(0).await;
    // A start gives the new owner the built-in Skills.
    server.stop().await;
    Server::start(dir).await
}

#[tokio::test(flavor = "multi_thread")]
async fn every_mix_of_places_is_served_over_restarts() {
    use DomainPlace::{Home, Main};
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let mut server = seeded(dir).await;
    let mut places = [Main; 6];
    for (at, domain) in DOMAINS.into_iter().enumerate() {
        server.move_there(domain).await;
        places[at] = Home;
        server.change(at + 1).await;
        let answers = server.answers().await;
        server.stop().await;
        server = Server::start(dir).await;
        assert_eq!(server.places().await, places);
        assert_eq!(server.answers().await, answers);
    }
    server.change(7).await;
    for (at, domain) in DOMAINS.into_iter().enumerate() {
        let answers = server.answers().await;
        // The way back needs neither a format in `WRITES` nor a floor.
        set_floor(dir, 0);
        for _ in 0..2 {
            let back = server.domains.move_to(domain, Target::Main).await.unwrap();
            if BACK.contains(&domain) {
                back.unwrap();
                places[at] = Main;
            } else {
                assert_eq!(back.unwrap_err().to_string(), NO_WAY_BACK);
            }
        }
        assert_eq!(server.answers().await, answers);
        server.stop().await;
        server = Server::start(dir).await;
        assert_eq!(server.places().await, places);
        assert_eq!(server.answers().await, answers);
        server.change(at + 8).await;
    }
    server.stop().await;
}

/// Work that needs a second connection while it holds one waits for itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_move_a_change_and_the_way_back_need_one_connection() {
    let dir = tempfile::tempdir().unwrap();
    let server = seeded(dir.path()).await;
    for (at, domain) in DOMAINS.into_iter().enumerate() {
        let taken = leave_one_connection(&server.store).await;
        server.move_there(domain).await;
        server.change(at + 1).await;
        let answers = server.answers().await;
        if BACK.contains(&domain) {
            let back = server.domains.move_to(domain, Target::Main).await;
            back.unwrap()
                .unwrap_or_else(|error| panic!("{domain:?}: {error:#}"));
        }
        assert_eq!(server.answers().await, answers, "{domain:?}");
        drop(taken);
    }
    // They have no way back.
    let taken = leave_one_connection(&server.store).await;
    server.move_there(Domain::Notifications).await;
    drop(taken);
    server.stop().await;
}

/// How often another connection has changed each of the two files.
fn changes(files: &[crate::actor_ledger::Connection; 2]) -> [i64; 2] {
    let version = "PRAGMA data_version";
    files
        .each_ref()
        .map(|file| file.query_row(version, [], |row| row.get(0)).unwrap())
}

/// A change waits for the ledger while a person asks for the way back. It is
/// refused at once, writes to neither place, and the change is then served.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_way_back_changes_nothing_while_the_domain_is_in_use() {
    use std::{sync::mpsc, time::Duration};
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let mut server = seeded(dir).await;
    for domain in DOMAINS.into_iter().filter(|domain| !BACK.contains(domain)) {
        // In the main Store there is nothing to do, and nothing to refuse.
        let stays = server.domains.move_to(domain, Target::Main).await;
        stays.unwrap().unwrap();
        server.move_there(domain).await;
    }
    for (at, domain) in DOMAINS.into_iter().enumerate() {
        if BACK.contains(&domain) {
            continue;
        }
        let files = [dir.join("main.sqlite"), state(dir).join("home.sqlite3")]
            .map(|file| crate::actor_ledger::Connection::open(file).unwrap());
        let (go, held) = mpsc::channel::<()>();
        let (entered, holding) = mpsc::channel();
        let ledger = server.domains.parts.ledger.clone();
        let holder = tokio::spawn(async move {
            let hold = move |_: &mut crate::actor_ledger::HomeWriter| {
                entered.send(())?;
                Ok(held.recv()?)
            };
            let class = crate::actor_ledger::WriteClass::Control;
            ledger.write_async(class, hold).await
        });
        let holding = spawn_blocking(move || holding.recv()).await;
        holding.unwrap().unwrap();
        let answers = server.answers().await;
        let before = changes(&files);
        let mut change = Box::pin(server.change(at + 1));
        let waits = tokio::time::timeout(Duration::from_millis(200), &mut change).await;
        assert!(waits.is_err(), "the change waits for the ledger");
        let asked = server.domains.move_to(domain, Target::Main);
        let asked = tokio::time::timeout(Duration::from_secs(5), asked).await;
        let refused = asked.expect("it waits for nothing").unwrap().unwrap_err();
        assert_eq!(refused.to_string(), NO_WAY_BACK, "{domain:?}");
        assert_eq!(changes(&files), before, "{domain:?}");
        go.send(()).unwrap();
        holder.await.unwrap().unwrap();
        change.await;
        let changed = server.answers().await;
        assert_ne!(changed, answers, "{domain:?}");
        server.stop().await;
        server = Server::start(dir).await;
        let place = server.domains.parts.place(domain).await.unwrap();
        assert_eq!(place, DomainPlace::Home, "{domain:?}");
        assert_eq!(server.answers().await, changed, "{domain:?}");
    }
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_what_this_release_writes_can_move() {
    let dir = tempfile::tempdir().unwrap();
    let server = seeded(dir.path()).await;
    let answers = server.answers().await;
    // Without the floor nothing moves, whatever this release writes.
    set_floor(dir.path(), ledger_format::PREFERENCES);
    for domain in DOMAINS {
        let moved = server.domains.move_to(domain, Target::Home).await.unwrap();
        assert_eq!(moved.unwrap_err().to_string(), REFUSED);
    }
    set_floor(dir.path(), newest());
    let status = server.domains.status().await.unwrap();
    assert_eq!(status["floor"], newest());
    for (domain, name) in Domain::ALL.into_iter().zip([
        "placement",
        "receipts",
        "experiments",
        "catalog",
        "pinned_documents",
        "incidents",
        "notifications",
    ]) {
        let may_move = ledger_format::WRITES.contains(&domain.format());
        assert_eq!(
            status["domains"][name],
            json!({"place": "main", "format": domain.format(), "may_move": may_move})
        );
        let moved = server.domains.move_to(domain, Target::Home).await.unwrap();
        if let Err(error) = &moved {
            assert_eq!(error.to_string(), REFUSED);
        }
        assert_eq!(moved.is_ok(), may_move, "{name}");
    }
    assert_eq!(server.answers().await, answers);
    // No release may move the sign-ins yet, whatever the host has recorded.
    let sign_ins = json!({"place": "main", "format": ledger_format::AUTH, "may_move": false});
    assert_eq!(status["domains"]["sign_ins"], sign_ins);
    let asked = server.domains.move_to(Domain::SignIns, Target::Home).await;
    assert_eq!(asked.unwrap().unwrap_err().to_string(), REFUSED);
    let shown = server.domains.status().await.unwrap();
    assert_eq!(shown["domains"]["sign_ins"], sign_ins, "nothing is asked");
    // The library is only asked for, and stays until the next start.
    let mut library = json!({
        "place": "main", "format": ledger_format::LIBRARY, "may_move": true, "orders_in_home": false,
    });
    assert_eq!(status["domains"]["library"], library);
    let asked = server.domains.move_to(Domain::Library, Target::Home).await;
    asked.unwrap().unwrap();
    let mut status = server.domains.status().await.unwrap();
    let shown = &mut status["domains"]["library"];
    let asked = shown.as_object_mut().unwrap().remove("asked").unwrap();
    assert_eq!(asked["step"], "waiting");
    assert_eq!(asked["to"], "home");
    assert_eq!(*shown, library);
    let back = server.domains.move_to(Domain::Library, Target::Main).await;
    back.unwrap().unwrap();
    let status = server.domains.status().await.unwrap();
    assert_eq!(status["domains"]["library"], library, "it is taken back");
    // Nor does this release take a request for the work.
    let work = json!({"place": "main", "format": ledger_format::WORK, "may_move": false});
    let asked = server.domains.move_to(Domain::Work, Target::Home).await;
    assert_eq!(asked.unwrap().unwrap_err().to_string(), REFUSED);
    let status = server.domains.status().await.unwrap();
    assert_eq!(status["domains"]["work"], work, "nothing is asked");
    // The way back does not need the floor.
    set_floor(dir.path(), ledger_format::PREFERENCES);
    for domain in BACK {
        let back = server.domains.move_to(domain, Target::Main).await;
        back.unwrap().unwrap();
        let moved = server.domains.move_to(domain, Target::Home).await.unwrap();
        assert_eq!(moved.unwrap_err().to_string(), REFUSED);
    }
    let asked = server.domains.move_to(Domain::Library, Target::Home).await;
    assert_eq!(asked.unwrap().unwrap_err().to_string(), REFUSED);
    library["may_move"] = false.into();
    let status = server.domains.status().await.unwrap();
    assert_eq!(status["domains"]["library"], library, "nothing is asked");
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_who_goes_away_does_not_cut_a_move() {
    let dir = tempfile::tempdir().unwrap();
    let server = seeded(dir.path()).await;
    for domain in BACK {
        server.move_there(domain).await;
        let answers = server.answers().await;
        {
            // Asked once, so that the move has begun, and then dropped.
            let mut call = Box::pin(server.domains.move_to(domain, Target::Main));
            assert!(futures::poll!(&mut call).is_pending());
            let second = server.domains.move_to(domain, Target::Main).await;
            assert_eq!(second.unwrap_err(), Busy);
        }
        drop(server.domains.moving.lock().await);
        let place = server.domains.parts.place(domain).await.unwrap();
        assert_eq!(place, DomainPlace::Main);
        assert_eq!(server.answers().await, answers);
    }
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ledger_that_cannot_be_read_for_a_moment_is_connected_once_it_can() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let server = seeded(dir).await;
    for domain in DOMAINS {
        server.move_there(domain).await;
    }
    let answers = server.answers().await;
    server.stop().await;

    let args = args(dir);
    // The log can stay behind with committed rows: a connection that only reads
    // does not fold it into the file when it closes last.
    let ledger = state(dir).join("home.sqlite3");
    let aside = dir.join("aside");
    std::fs::create_dir(&aside).unwrap();
    move_ledger(&state(dir), &aside);
    std::fs::write(&ledger, b"damaged".repeat(1_000)).unwrap();
    let store = store(dir).await;
    locate(&args, &store).await;
    let (placement, files) = open_placement(&args).unwrap();
    // Nothing is taken for new, and no Machine may do anything.
    assert!(placement.snapshot().unavailable);
    let receipt = store.agent_operation_receipt("owner", "one", "operation-0");
    assert!(
        receipt
            .await
            .unwrap_err()
            .is::<crate::store::LedgerUnavailable>()
    );
    std::fs::remove_file(&ledger).unwrap();
    move_ledger(&aside, &state(dir));

    let home = open(dir).await;
    let domains = connected(&store, &placement, files, &home).await;
    for domain in DOMAINS {
        // Asked for the place it already has, a move only looks again.
        for wait in [0, 1_100] {
            tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
            let _ = domains.move_to(domain, Target::Home).await.unwrap();
        }
        let place = domains.parts.place(domain).await.unwrap();
        assert_eq!(place, DomainPlace::Home, "{domain:?}");
    }
    let server = Server {
        store,
        placement,
        domains,
        home,
    };
    assert_eq!(server.answers().await, answers);
    server.stop().await;
}

/// A runtime of its own, so that it can end like the process does.
fn runtime() -> tokio::runtime::Runtime {
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    builder.worker_threads(2).enable_all().build().unwrap()
}

/// Wait until nothing of an ended server holds the ledger.
async fn released(dir: &Path) {
    let lease = std::fs::File::open(state(dir)).unwrap();
    for _ in 0..4_000 {
        if lease.try_lock().is_ok() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    panic!("something still holds the ledger");
}

/// Begin to move `domain`, and stop before the ledger has committed that. The
/// stop is cut at its deadline if `cut`, and the commit follows only then.
/// Returns the answers from before.
fn stop_during_a_move(dir: &Path, domain: Domain, target: Target, cut: bool) -> Value {
    use crate::{actor_ledger::WriteClass, server::stop_deadline};
    use std::{sync::mpsc, time::Duration};

    let runtime = runtime();
    let (go, held) = mpsc::channel::<()>();
    let (entered, holding) = mpsc::channel();
    let answers = runtime.block_on(async {
        let server = Arc::new(seeded(dir).await);
        if target == Target::Main {
            server.move_there(domain).await;
        }
        let answers = server.answers().await;
        let ledger = server.domains.parts.ledger.clone();
        tokio::spawn(async move {
            let hold = move |_: &mut crate::actor_ledger::HomeWriter| {
                entered.send(())?;
                Ok(held.recv()?)
            };
            ledger.write_async(WriteClass::Control, hold).await
        });
        spawn_blocking(move || holding.recv())
            .await
            .unwrap()
            .unwrap();
        let own = Arc::clone(&server);
        let moving = tokio::spawn(async move {
            match target {
                Target::Main => own.domains.move_to(domain, target).await.unwrap().unwrap(),
                Target::Home => own.move_there(domain).await,
            }
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!moving.is_finished());

        let (signal, _shutdown, stop) = stop_deadline::channel();
        signal.send(true).unwrap();
        if !cut {
            go.send(()).unwrap();
        }
        // The Home first, then the operator endpoint, which waits for its request.
        let serving = async {
            server.home.shutdown().await.unwrap();
            moving.await.unwrap();
        };
        let share = Duration::from_millis(if cut { 100 } else { 7_000 });
        let served = stop.within(share, "serving", serving).await;
        assert_eq!(served.is_none(), cut);
        answers
    });
    runtime.shutdown_background();
    // The ledger still does what it has accepted. Without the sender the write
    // that held it fails, and the move behind it goes on.
    drop(go);
    answers
}

#[test]
fn a_stop_during_a_move_is_settled_by_the_next_start() {
    for domain in DOMAINS {
        for target in [Target::Main, Target::Home] {
            if target == Target::Main && !BACK.contains(&domain) {
                continue;
            }
            for cut in [false, true] {
                let case = format!("{domain:?} to {target:?}, cut {cut}");
                let dir = tempfile::tempdir().unwrap();
                let dir = dir.path();
                let before = stop_during_a_move(dir, domain, target, cut);
                runtime().block_on(async {
                    released(dir).await;
                    let server = Server::start(dir).await;
                    let place = server.domains.parts.place(domain).await.unwrap();
                    let settled = [DomainPlace::Main, DomainPlace::Home].contains(&place);
                    assert!(settled, "{case}: {place:?}");
                    if !cut {
                        assert_eq!(place, target.place(), "{case}");
                    }
                    assert_eq!(server.answers().await, before, "{case}");
                    server.change(1).await;
                    // It can be repeated, and the place does not change again.
                    match target {
                        Target::Main => {
                            let back = server.domains.move_to(domain, target).await;
                            back.unwrap().unwrap();
                        }
                        Target::Home if place == DomainPlace::Main => {
                            server.move_there(domain).await;
                        }
                        Target::Home => {}
                    }
                    let answers = server.answers().await;
                    server.stop().await;
                    released(dir).await;
                    let server = Server::start(dir).await;
                    let place = server.domains.parts.place(domain).await.unwrap();
                    assert_eq!(place, target.place(), "{case}");
                    assert_eq!(server.answers().await, answers, "{case}");
                    server.stop().await;
                });
            }
        }
    }
}

//! The catalog in the ledger, served by the Store like the tables: the runs
//! that `sequence` recorded with the tables, crashes in between, and a ledger
//! that cannot be read.
use std::time::Instant;

use super::*;
use crate::{
    actor_ledger::{CoreTx, Ledger, WriteClass},
    server::{
        home_admission_http::startup::OpenedHomeAdmission,
        principal::tests::{open as open_home, rows as sql_rows},
    },
    store::{
        DomainPlace, LedgerUnavailable,
        agents::{home::rows::CatalogTables, sequence::ANSWERS},
    },
};

/// A private database with only the tables of the catalog.
const COPY: &str = "MATRIX_TEST_CATALOG_COPY";

/// As a start does it: look, open the Home, connect.
pub(in crate::server) async fn started(dir: &Path, store: &Store) -> OpenedHomeAdmission {
    store.locate_catalog(Some(state(dir))).await.unwrap();
    let home = open_home(dir).await;
    connect(store, &home).await;
    home
}

async fn connect(store: &Store, home: &OpenedHomeAdmission) {
    let ledger = home.service.ledger().await.unwrap();
    store
        .connect_catalog(&ledger, commands(&home.service))
        .await
        .unwrap();
}

pub(in crate::server) async fn move_to_home(dir: &Path, store: &Store, home: &OpenedHomeAdmission) {
    let ledger = home.service.ledger().await.unwrap();
    store
        .move_catalog_for_test(&state(dir), &ledger, &floor(dir, FORMAT))
        .await
        .unwrap();
    assert_eq!(store.catalog_domain_place().await, DomainPlace::Home);
}

async fn unmigrated(dir: &Path) -> Store {
    Store::connect(&main_store(dir), dir.join("artifacts"))
        .await
        .unwrap()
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

/// Put a file that is no database in the place of the ledger.
pub(in crate::server) fn damage(dir: &Path) {
    let aside = dir.join("aside");
    std::fs::create_dir(&aside).unwrap();
    move_ledger(&state(dir), &aside);
    let ledger = state(dir).join("home.sqlite3");
    std::fs::write(ledger, b"damaged".repeat(1_000)).unwrap();
}

pub(in crate::server) fn mend(dir: &Path) {
    move_ledger(&dir.join("aside"), &state(dir));
}

/// The copy in the main Store, and nothing owed.
async fn in_step(dir: &Path, store: &Store) {
    assert!(store.main_catalog().await.unwrap() == ledger_rows(dir));
    let owed = sql_rows(
        &state(dir).join("home.sqlite3"),
        "SELECT write FROM core_catalog_owed",
    );
    assert_eq!(owed, Vec::<Vec<String>>::new());
}

/// Every answer, refusal, stored row, policy snapshot and journal text is what
/// the tables gave when it was recorded.
#[tokio::test(flavor = "multi_thread")]
async fn the_recorded_answers_come_from_the_ledger_too() {
    let mut found = Vec::new();
    for (seed, capture, _) in ANSWERS {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let store = unmigrated(dir).await;
        short_id::seeded(seed, sequence::prepare(&store, capture))
            .await
            .unwrap();
        let home = started(dir, &store).await;
        move_to_home(dir, &store, &home).await;
        let lines = sequence::run(&store, seed).await.unwrap();
        in_step(dir, &store).await;
        if let Some(dir) = std::env::var_os("CATALOG_ANSWERS") {
            let name = Path::new(&dir).join(format!("{seed}-ledger.txt"));
            std::fs::write(name, lines.join("\n")).unwrap();
        }
        let digest = crate::digest::hex_sha256(lines.join("\n").as_bytes());
        found.push((seed, capture, digest));
    }
    let expected = ANSWERS.map(|(seed, capture, digest)| (seed, capture, digest.to_owned()));
    assert_eq!(found, expected);
}

/// A refused edit can still hold SQLite's writer while its connection
/// rolls back. The next route must wait before reading its candidates.
#[tokio::test(flavor = "multi_thread")]
async fn a_route_waits_for_the_previous_writer_to_roll_back() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let store = store(dir).await;
    sequence::seed(&store).await.unwrap();
    let home = started(dir, &store).await;
    let owner = OWNERS[0];
    for moved in [false, true] {
        if moved {
            move_to_home(dir, &store, &home).await;
        }
        let route = store.agent_route(owner, "old").await.unwrap().unwrap();
        let writer = Connection::open(dir.join("main.sqlite")).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let save = store.save_agent_route(owner, "old", &route);
        let rollback = async {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            writer.execute_batch("ROLLBACK").unwrap();
        };
        let (saved, ()) = tokio::join!(save, rollback);
        assert_eq!(saved.unwrap(), route.revision + 1);
        assert_eq!(
            store.route_revision(owner, "old").await.unwrap(),
            route.revision + 1
        );
    }
    in_step(dir, &store).await;
}

/// All rows and answers, before and after the move, a restart and the way back.
#[tokio::test(flavor = "multi_thread")]
async fn both_places_give_the_same_answers_over_restarts() {
    check_both_places_give_the_same_answers().await;
}

async fn check_both_places_give_the_same_answers() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let first = store(dir).await;
    sequence::seed(&first).await.unwrap();
    first.migrate().await.unwrap();
    let mut run = Sequence::new(77);
    run.run(&first, 120).await.unwrap();
    let home = started(dir, &first).await;
    let answers = async |store: &Store| {
        let mut lines = sequence::contents(store).await.unwrap();
        lines.extend(sequence::policies(store, &OWNERS).await.unwrap());
        lines.extend(sequence::rows(store).await.unwrap());
        lines
    };
    let before = answers(&first).await;
    move_to_home(dir, &first, &home).await;
    assert!(answers(&first).await == before);
    run.run(&first, 120).await.unwrap();
    // The rows that each start adds for owners and Agents of the last run.
    connect(&first, &home).await;
    let before = answers(&first).await;
    drop((first, home));

    let next = store(dir).await;
    let home = started(dir, &next).await;
    assert_eq!(next.catalog_domain_place().await, DomainPlace::Home);
    assert!(answers(&next).await == before);
    in_step(dir, &next).await;
    let ledger = home.service.ledger().await.unwrap();
    next.return_catalog(&ledger).await.unwrap();
    assert_eq!(next.catalog_domain_place().await, DomainPlace::Main);
    assert!(answers(&next).await == before);
    assert_eq!(ledger_rows(dir), Domain::default());
    run.run(&next, 40).await.unwrap();
    next.migrate().await.unwrap();
    let before = answers(&next).await;
    drop((next, home, ledger));

    let last = store(dir).await;
    let _home = started(dir, &last).await;
    assert_eq!(last.catalog_domain_place().await, DomainPlace::Main);
    assert!(answers(&last).await == before);
}

/// The ledger has the change and the main Store does not: the change stands,
/// and its copy, the journal and the folders follow, once.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_that_only_the_ledger_has_is_finished() {
    for restart in [false, true] {
        let finished = finish(restart, 100..104).await;
        println!("{} finished, {} with a journal", finished[0], finished[1]);
        assert!(finished[0] > 6 && finished[1] > 3, "{finished:?}");
    }
}

/// How many changes were cut off and finished, and how many had a journal.
async fn finish(restart: bool, seeds: std::ops::Range<u64>) -> [usize; 2] {
    let mut finished = [0; 2];
    for seed in seeds {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let mut store = unmigrated(dir).await;
        sequence::prepare(&store, true).await.unwrap();
        let mut home = started(dir, &store).await;
        move_to_home(dir, &store, &home).await;
        let mut run = Sequence::new(seed);
        run.run(&store, 60).await.unwrap();
        for _ in 0..60 {
            let journal = store.portolan_history().await.unwrap().len();
            let rows = ledger_rows(dir);
            let cut = failing_at("before the main commit", run.run(&store, 1)).await;
            let line = cut.unwrap().remove(0);
            if !line.contains("failed before the main commit") {
                continue;
            }
            assert!(ledger_rows(dir) != rows, "{line}");
            assert!(store.main_catalog().await.unwrap() == rows, "{line}");
            assert_eq!(store.portolan_history().await.unwrap().len(), journal);
            if restart {
                drop((store, home));
                store = super::store(dir).await;
                home = started(dir, &store).await;
            } else {
                // Any statement that needs the copy.
                let all = sequence::policies(&store, &OWNERS).await;
                all.unwrap();
            }
            in_step(dir, &store).await;
            let after = store.portolan_history().await.unwrap().len();
            finished[0] += 1;
            finished[1] += usize::from(after > journal);
            if restart && finished[0] > 6 {
                break;
            }
            if restart {
                store
                    .start_capture(|_| Ok(()), |_, value| value, None, false)
                    .await
                    .unwrap();
            }
        }
    }
    finished
}

/// The ledger's writer waits until this is sent something.
async fn hold(ledger: &Ledger) -> std::sync::mpsc::Sender<()> {
    let (release, wait) = std::sync::mpsc::channel();
    let (held, holds) = tokio::sync::oneshot::channel();
    let ledger = ledger.clone();
    tokio::spawn(async move {
        let work = move |_: &CoreTx<'_, CatalogTables>| {
            held.send(()).unwrap();
            wait.recv()?;
            Ok(())
        };
        ledger.core(WriteClass::Control, work).await.unwrap();
    });
    holds.await.unwrap();
    release
}

/// The caller goes away while its change is on the way to the ledger. Who
/// needs the copy next waits for that commit, and has it.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_whose_caller_has_gone_reaches_the_copy() {
    check_a_change_whose_caller_has_gone_reaches_the_copy().await;
}

async fn check_a_change_whose_caller_has_gone_reaches_the_copy() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let owner = OWNERS[0];
    let store = store(dir).await;
    sequence::seed(&store).await.unwrap();
    store.migrate().await.unwrap();
    let home = started(dir, &store).await;
    move_to_home(dir, &store, &home).await;
    let ledger = home.service.ledger().await.unwrap();
    let agent = store.agent(owner, "agt-old").await.unwrap().unwrap();
    let create = |name: &'static str| {
        let (store, definition) = (store.clone(), agent.definition.clone());
        tokio::spawn(async move { store.create_agent(owner, name, &definition, None).await })
    };
    let pause = || tokio::time::sleep(std::time::Duration::from_millis(500));

    let release = hold(&ledger).await;
    let before = ledger_rows(dir);
    let gone = create("gone");
    pause().await;
    gone.abort();
    assert!(gone.await.unwrap_err().is_cancelled());
    let reader = {
        let store = store.clone();
        tokio::spawn(async move {
            // A statement that joins the copy.
            sequence::policies(&store, &[owner]).await.unwrap();
            store.main_catalog().await.unwrap()
        })
    };
    let next = create("next");
    pause().await;
    // Nobody has answered from the copy that lacks it.
    assert!(!reader.is_finished(), "read without the change");
    assert!(!next.is_finished(), "changed without the change");
    assert!(ledger_rows(dir) == before);
    release.send(()).unwrap();
    let copy = reader.await.unwrap();
    assert!(copy != before);
    next.await.unwrap().unwrap();
    in_step(dir, &store).await;
    let names: Vec<_> = store.agents(owner).await.unwrap();
    for name in ["gone", "next"] {
        assert!(names.iter().any(|(_, agent)| agent.name == name), "{name}");
    }

    // The way back takes such a change along, or is refused.
    let release = hold(&ledger).await;
    let gone = create("late");
    pause().await;
    gone.abort();
    let back = {
        let (store, ledger) = (store.clone(), ledger.clone());
        tokio::spawn(async move { store.return_catalog(&ledger).await })
    };
    pause().await;
    assert!(!back.is_finished());
    release.send(()).unwrap();
    back.await.unwrap().unwrap();
    assert_eq!(ledger_rows(dir), Domain::default());
    let names: Vec<_> = store.agents(owner).await.unwrap();
    assert!(names.iter().any(|(_, agent)| agent.name == "late"));
}

/// A copy that somebody has changed is refused once, and then repaired.
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_that_differs_is_repaired_by_the_next_change() {
    check_a_copy_that_differs_is_repaired().await;
}

async fn check_a_copy_that_differs_is_repaired() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let owner = OWNERS[0];
    let store = store(dir).await;
    sequence::seed(&store).await.unwrap();
    store.migrate().await.unwrap();
    let home = started(dir, &store).await;
    move_to_home(dir, &store, &home).await;
    let agent = store.agent(owner, "agt-old").await.unwrap().unwrap();
    let rows = ledger_rows(dir);
    store
        .execute_for_test("UPDATE agents SET name='other' WHERE id='agt-old'")
        .await
        .unwrap();
    assert!(store.main_catalog().await.unwrap() != rows);
    let create = || store.create_agent(owner, "new", &agent.definition, None);
    let error = format!("{:#}", create().await.unwrap_err());
    assert!(error.contains("different catalogs"), "{error}");
    assert!(ledger_rows(dir) == rows);
    create().await.unwrap();
    in_step(dir, &store).await;
    assert_eq!(
        store.agent(owner, "agt-old").await.unwrap().unwrap().name,
        agent.name
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_catalog_that_cannot_be_read_is_an_error_for_everybody() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let owner = OWNERS[0];
    let first = store(dir).await;
    sequence::seed(&first).await.unwrap();
    first.migrate().await.unwrap();
    let home = started(dir, &first).await;
    move_to_home(dir, &first, &home).await;
    let agent = first.agent(owner, "agt-old").await.unwrap().unwrap();
    drop((first, home));

    let ask = async |store: &Store| {
        let floors = Vec::new();
        [
            store.agent(owner, "agt-old").await.map(drop),
            store.agent_route(owner, "coder").await.map(drop),
            store.pinned_profiles(owner, "agt-old", 1).await.map(drop),
            store.resource_heads(owner).await.map(drop),
            store
                .reserve_head_policy("session", owner, "agt-old", 1, &floors)
                .await,
            store
                .create_agent(owner, "new", &agent.definition, None)
                .await
                .map(drop),
        ]
    };
    // Without its Home the catalog is lost. The copy never answers for it.
    let lost = store(dir).await;
    for answer in ask(&lost).await {
        let text = format!("{:#}", answer.unwrap_err());
        assert!(text.contains("moved to the Home ledger"), "{text}");
    }
    lost.locate_catalog(None).await.unwrap();
    for answer in ask(&lost).await {
        assert!(format!("{:#}", answer.unwrap_err()).contains("lost"));
    }
    drop(lost);

    damage(dir);
    let store = store(dir).await;
    store.locate_catalog(Some(state(dir))).await.unwrap();
    assert_eq!(store.catalog_domain_place().await, DomainPlace::Unreadable);
    for answer in ask(&store).await {
        assert!(answer.unwrap_err().is::<LedgerUnavailable>());
    }
    mend(dir);
    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
    assert_eq!(store.agent(owner, "agt-old").await.unwrap(), Some(agent));
}

/// The same with the main Store in PostgreSQL.
mod postgres {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires isolated PostgreSQL"]
    async fn postgres_both_places_give_the_same_answers() {
        check_both_places_give_the_same_answers().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires isolated PostgreSQL"]
    async fn postgres_a_change_whose_caller_has_gone_reaches_the_copy() {
        check_a_change_whose_caller_has_gone_reaches_the_copy().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires isolated PostgreSQL"]
    async fn postgres_a_copy_that_differs_is_repaired() {
        check_a_copy_that_differs_is_repaired().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires isolated PostgreSQL"]
    async fn postgres_a_change_that_only_the_ledger_has_is_finished_at_the_next_use() {
        let finished = finish(false, 100..101).await;
        assert!(finished[0] > 3 && finished[1] > 1, "{finished:?}");
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires isolated PostgreSQL"]
    async fn postgres_a_change_that_only_the_ledger_has_is_finished_at_the_next_start() {
        let finished = finish(true, 100..101).await;
        assert!(finished[0] > 3 && finished[1] > 1, "{finished:?}");
    }
}

/// Prints counts, digests and times only. The rows are private, so no
/// assertion may show them.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a private copy of real rows"]
async fn real_rows_move_unchanged() {
    let copy = std::env::var(COPY).expect(COPY);
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let dir = dir.as_path();
    let first = unmigrated(dir).await;
    first.migrate().await.unwrap();
    {
        let db = Connection::open(dir.join("main.sqlite")).unwrap();
        db.execute("ATTACH ? AS real", [&copy]).unwrap();
        db.execute_batch("PRAGMA foreign_keys=ON; BEGIN").unwrap();
        for table in [
            "agents",
            "agent_revisions",
            "policy_profiles",
            "skills",
            "mcp_servers",
            "agent_policy_profiles",
            "agent_skills",
            "agent_mcp_servers",
            "routes",
            "agent_replacements",
        ] {
            let names = {
                let query = db.prepare(&format!("SELECT * FROM real.{table}")).unwrap();
                query.column_names().collect::<Vec<_>>().join(",")
            };
            let insert =
                format!("INSERT INTO main.{table}({names}) SELECT {names} FROM real.{table}");
            println!("{table} {}", db.execute(&insert, []).unwrap());
        }
        db.execute_batch("COMMIT").unwrap();
    }
    let owners: Vec<String> = sql_rows(
        &dir.join("main.sqlite"),
        "SELECT DISTINCT owner_user_id FROM agents ORDER BY 1",
    )
    .into_iter()
    .flatten()
    .collect();
    let owners: Vec<&str> = owners.iter().map(String::as_str).collect();
    let answers = async |store: &Store| {
        let mut lines = sequence::contents_of(store, &owners).await.unwrap();
        lines.extend(sequence::policies(store, &owners).await.unwrap());
        lines.extend(sequence::rows(store).await.unwrap());
        for owner in &owners {
            let ids: Vec<_> = store
                .card_agent_index(owner)
                .await
                .unwrap()
                .into_iter()
                .map(|(id, ..)| id)
                .collect();
            let count = store.card_agent_policy_count(owner, &ids).await.unwrap();
            lines.push(format!("{count}"));
            for row in store.card_agent_decisions(owner, &ids).await.unwrap() {
                lines.push(format!(
                    "{} {} {} {} {} {} {:?} {:?} {:?} {} {}",
                    row.id,
                    row.name,
                    row.archived,
                    row.runtime,
                    row.backend,
                    row.account,
                    row.preset,
                    row.model,
                    row.effort,
                    row.tools,
                    row.skills
                ));
            }
        }
        lines
    };
    let digest = |lines: &[String]| crate::digest::hex_sha256(lines.join("\n").as_bytes());
    let source = first.main_catalog().await.unwrap();
    let before = answers(&first).await;
    println!(
        "owners {} rows {} {} answers {} {}",
        owners.len(),
        source.len(),
        source.digest().unwrap(),
        before.len(),
        digest(&before)
    );
    let count = |text: &str| before.iter().filter(|line| line.contains(text)).count();
    let routes = ["coder", "reviewer", "old", "gone", "text", "none"]
        .map(|route| count(&format!(" {route} = error ")));
    println!(
        "refusals {}, of them unknown routes {}, policies {}",
        count(" error "),
        routes.iter().sum::<usize>(),
        count(" error ") - count(" = error ")
    );
    let home = started(dir, &first).await;
    let clock = Instant::now();
    move_to_home(dir, &first, &home).await;
    println!("moved in {:?}", clock.elapsed());
    let check = |step: &str, answers: &[String], main: &Domain| {
        assert!(ledger_rows(dir) == source, "{step}: the ledger differs");
        assert!(*main == source, "{step}: the old rows differ");
        assert!(answers == before, "{step}: the answers differ");
        println!("{step}: answers {} {}", answers.len(), digest(answers));
    };
    let clock = Instant::now();
    let now = answers(&first).await;
    println!("asked the ledger in {:?}", clock.elapsed());
    check("moved", &now, &first.main_catalog().await.unwrap());
    drop((first, home));

    let clock = Instant::now();
    let next = store(dir).await;
    println!("opened in {:?}", clock.elapsed());
    let clock = Instant::now();
    let home = started(dir, &next).await;
    println!("located and connected in {:?}", clock.elapsed());
    let now = answers(&next).await;
    check("restarted", &now, &next.main_catalog().await.unwrap());
    let ledger = home.service.ledger().await.unwrap();
    let clock = Instant::now();
    next.return_catalog(&ledger).await.unwrap();
    println!("moved back in {:?}", clock.elapsed());
    assert!(next.main_catalog().await.unwrap() == source);
    assert!(answers(&next).await == before);
    assert!(ledger_rows(dir) == Domain::default());
}

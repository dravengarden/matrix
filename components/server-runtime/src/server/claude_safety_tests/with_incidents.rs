//! The transcript of a session and the incidents are both in the ledger, and the
//! Controller ends between the commit of a row and its effects in the main Store.
//! The next one begins with the start of `serve`, which applies them before it
//! can write to the ledger.

use std::path::Path;

use super::hub::HubController;
use super::machine::Machine;
use super::moved_session::{MOVED, OTHER, PROVIDER, until};
use super::real_start::{gone, process, serve, shift, turn};
use super::{Controller as _, End};
use crate::actor_ledger::Connection;
use crate::ledger_format::{INCIDENTS, READER};
use crate::server::principal::tests::state;
use crate::store::DomainPlace;

/// The main Store takes neither the notification nor what comes after it.
const NO_NOTIFICATION: &str = "CREATE TRIGGER broken BEFORE INSERT ON notification_intents
    BEGIN SELECT RAISE(ABORT,'broken'); END";
/// It takes everything but the position, which moves last.
const NO_POSITION: &str = "CREATE TRIGGER broken BEFORE UPDATE OF next_seq ON sessions
    WHEN NEW.id='moved' BEGIN SELECT RAISE(ABORT,'broken'); END";

fn main(dir: &Path) -> Connection {
    Connection::open(dir.join("matrix.sqlite")).unwrap()
}

fn ledger(dir: &Path) -> Connection {
    Connection::open(state(dir).join("home.sqlite3")).unwrap()
}

fn list(db: &Connection, query: &str) -> Vec<String> {
    let mut query = db.prepare(query).unwrap();
    let rows = query.query_map([], |row| row.get(0)).unwrap();
    rows.map(Result::unwrap).collect()
}

/// The ID and state of each incident of the session.
fn incidents(db: &Connection, table: &str) -> Vec<String> {
    let all = format!("SELECT id || ' ' || state FROM {table} WHERE session_id='moved' ORDER BY 1");
    list(db, &all)
}

/// The incident that each row reports. The Hub can write several about one end
/// of a worker: that the turn was cut off, and what the Machine says of it.
fn reported(dir: &Path, lifecycle: &str) -> Vec<String> {
    let all = format!(
        "SELECT CASE event_kind WHEN 'turn_end' THEN 'turn-error:moved:' || seq || ' failed'
                ELSE 'lifecycle:moved:' || seq || ' {lifecycle}' END
         FROM core_transcript_rows WHERE session_id='moved'
           AND (json_extract(payload,'$.stop_reason') LIKE 'error: %'
             OR json_extract(payload,'$.status') IN ('crashed','interrupted'))
         ORDER BY 1"
    );
    list(&ledger(dir), &all)
}

/// What the owner is told of: not that a turn was cut off.
fn telling(dir: &Path) -> Vec<String> {
    let all = "SELECT 'incident:' || CASE event_kind WHEN 'turn_end' THEN 'turn-error'
                ELSE 'lifecycle' END || ':moved:' || seq
         FROM core_transcript_rows WHERE session_id='moved'
           AND (json_extract(payload,'$.stop_reason') LIKE 'error: %'
             OR json_extract(payload,'$.status')='crashed')
         ORDER BY 1";
    list(&ledger(dir), all)
}

fn in_ledger(dir: &Path) -> Vec<String> {
    incidents(&ledger(dir), "core_signal_incidents")
}

fn in_main(dir: &Path) -> Vec<String> {
    incidents(&main(dir), "runtime_incidents")
}

fn told(dir: &Path) -> Vec<String> {
    let told =
        "SELECT dedupe_key FROM notification_intents WHERE dedupe_key LIKE 'incident:%' ORDER BY 1";
    list(&main(dir), told)
}

fn is_applied(dir: &Path) -> bool {
    let next = |db: &Connection, query: &str| -> i64 {
        db.query_row(query, [MOVED], |row| row.get(0)).unwrap()
    };
    let applied = next(&main(dir), "SELECT next_seq FROM sessions WHERE id=?");
    let stored = "SELECT next_seq FROM core_transcript_sessions WHERE session_id=?";
    applied == next(&ledger(dir), stored)
}

async fn move_incidents(controller: &HubController, dir: &Path) -> anyhow::Result<()> {
    let floor = dir.join("incidents.json");
    let text = serde_json::json!({"schema": 1, "readerSchema": INCIDENTS}).to_string();
    std::fs::write(&floor, text).unwrap();
    let home = &controller.served.as_ref().unwrap().home;
    let ledger = home.service.ledger().await.unwrap();
    let store = controller.store();
    store
        .move_incidents_for_test(&state(dir), &ledger, &floor)
        .await
}

/// A start refuses a format without a reader. Give the ledger one of this release.
fn admit(dir: &Path) {
    let lower = "UPDATE ledger_use SET reader=min(reader,?)";
    assert_eq!(ledger(dir).execute(lower, [READER]).unwrap(), 1);
}

/// Both sessions have ended a turn.
fn seeded(dir: &Path, machine: &Machine) {
    process(async {
        let controller = HubController::start(dir, machine).await;
        for id in [MOVED, OTHER] {
            controller.add_session_of(PROVIDER, id).await;
        }
        turn(&controller, machine, "first").await;
        controller.end(End::Release).await;
    });
}

fn turn_ends(dir: &Path) -> usize {
    let all = "SELECT session_id FROM core_transcript_rows
        WHERE session_id='moved' AND event_kind='turn_end'";
    list(&ledger(dir), all).len()
}

/// The worker fails in a turn. The end of the turn is in the ledger, and nothing
/// of it gets through to the main Store any more. The end of the worker waits
/// for that, and its Machine still has it.
async fn fail(controller: &HubController, machine: &Machine, dir: &Path, broken: &str) {
    let before = machine.settled().await.len();
    controller.submit(MOVED, "fails", "fails").await;
    assert!(machine.wait_for(before + 1).await);
    let barrier = controller.hub().store_barrier().unwrap();
    assert!(barrier.await.unwrap().unwrap());
    let ends = turn_ends(dir);
    main(dir).execute_batch(broken).unwrap();
    machine.fail(MOVED, "the worker exited with signal: 6");
    until("the row is stored", async || turn_ends(dir) > ends).await;
    assert!(!is_applied(dir));
}

/// The Machine has sent the end of the worker again.
async fn repeated(machine: &Machine, dir: &Path) {
    let all = async || machine.unread(MOVED) == 0 && is_applied(dir);
    until("the last row is applied", all).await;
}

fn loses_nothing(broken: &str, transcript_first: bool) {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    seeded(dir, &machine);
    process(async {
        let controller = serve(dir, &machine, true).await;
        turn(&controller, &machine, "second").await;
        if transcript_first {
            shift(&controller, dir, "home").await;
        }
        move_incidents(&controller, dir).await.unwrap();
        if !transcript_first {
            shift(&controller, dir, "home").await;
        }
        fail(&controller, &machine, dir, broken).await;
        assert_eq!(in_ledger(dir).len(), 1, "with its row");
        assert_eq!(in_ledger(dir), reported(dir, "active"));
        if broken == NO_POSITION {
            until("the owner is told", async || told(dir).len() == 1).await;
        }
        controller.end(End::Crash).await;
    });
    gone(dir);
    assert!(!is_applied(dir));
    main(dir).execute_batch("DROP TRIGGER broken").unwrap();
    admit(dir);
    let sent = machine.delivered().len();
    process(async {
        let controller = serve(dir, &machine, true).await;
        let store = controller.store();
        assert_eq!(store.incidents_place().await, DomainPlace::Home);
        repeated(&machine, dir).await;
        assert_eq!(in_ledger(dir), reported(dir, "active"));
        assert!(in_ledger(dir).len() > 1);
        assert_eq!(store.incident_writes_lost(), 0);
        assert_eq!(told(dir), telling(dir), "each once");
        assert_eq!(machine.delivered().len(), sent, "nothing is sent");
        // The recovery comes with its row too.
        turn(&controller, &machine, "third").await;
        until("the recovery is stored", async || {
            in_ledger(dir) == reported(dir, "recovered")
        })
        .await;
        controller.end(End::Release).await;
    });
    assert_eq!(in_main(dir), Vec::<String>::new());
}

#[test]
fn a_crash_before_the_notification_loses_no_incident() {
    loses_nothing(NO_NOTIFICATION, true);
}

#[test]
fn a_crash_before_the_position_loses_no_incident() {
    loses_nothing(NO_POSITION, true);
}

#[test]
fn the_transcript_can_move_after_the_incidents() {
    loses_nothing(NO_POSITION, false);
}

/// The rows were stored without their incidents, which are not in the main Store
/// yet. A move now would lose them, and one after the next start does not.
#[test]
fn incidents_do_not_move_before_the_last_rows_are_applied() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    seeded(dir, &machine);
    process(async {
        let controller = serve(dir, &machine, true).await;
        turn(&controller, &machine, "second").await;
        shift(&controller, dir, "home").await;
        fail(&controller, &machine, dir, NO_NOTIFICATION).await;
        let refused = move_incidents(&controller, dir).await.unwrap_err();
        assert!(refused.to_string().contains(MOVED), "{refused:#}");
        let place = controller.store().incidents_place().await;
        assert_eq!(place, DomainPlace::Main);
        controller.end(End::Crash).await;
    });
    gone(dir);
    main(dir).execute_batch("DROP TRIGGER broken").unwrap();
    process(async {
        let controller = serve(dir, &machine, true).await;
        repeated(&machine, dir).await;
        assert_eq!(in_main(dir), reported(dir, "active"));
        move_incidents(&controller, dir).await.unwrap();
        assert_eq!(in_ledger(dir), reported(dir, "active"));
        controller.end(End::Release).await;
    });
}

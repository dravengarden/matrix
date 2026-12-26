//! The moves on a private copy of real rows. It prints counts and times only,
//! and no assertion may show a row.
use super::*;
use crate::actor_ledger::Connection;

/// A database with the tables below, from a script that reads the live one.
const ROWS: &str = "MATRIX_SMALL_DOMAINS_ROWS";

const TABLES: [(Domain, &[&str]); 5] = [
    (
        Domain::Experiments,
        &[
            "experiments",
            "experiment_revisions",
            "experiment_proposals",
            "experiment_audit_log",
            "experiment_decision_snapshots",
        ],
    ),
    (
        Domain::PinnedDocuments,
        &["session_doc_snapshots", "session_pinned_docs"],
    ),
    (Domain::Incidents, &["runtime_incidents"]),
    (
        Domain::Catalog,
        &[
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
        ],
    ),
    (
        Domain::Notifications,
        &["notification_intents", "notification_deliveries"],
    ),
];

/// Every row, sorted.
fn rows(db: &Connection, table: &str) -> Vec<String> {
    let mut query = db.prepare(&format!("SELECT * FROM {table}")).unwrap();
    let columns = query.column_count();
    let rows = query.query_map([], |row| {
        let mut text = String::new();
        for column in 0..columns {
            text += &format!("{:?}|", row.get_ref(column)?);
        }
        Ok(text)
    });
    let mut rows: Vec<String> = rows.unwrap().map(Result::unwrap).collect();
    rows.sort_unstable();
    rows
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a private copy of real rows"]
async fn real_rows_move_there_and_back_unchanged() {
    let copy = std::env::var(ROWS).expect(ROWS);
    let dir = Path::new(&copy).parent().unwrap().join("run");
    std::fs::create_dir(&dir).unwrap();
    let dir = dir.as_path();
    set_floor(dir, newest());
    drop(store(dir).await);
    let main = || Connection::open(dir.join("main.sqlite")).unwrap();
    let db = main();
    db.execute("ATTACH ? AS real", [&copy]).unwrap();
    db.execute_batch("PRAGMA foreign_keys=OFF; BEGIN").unwrap();
    let tables = TABLES.iter().flat_map(|(_, tables)| *tables);
    for table in ["sessions"].iter().chain(tables) {
        // Without the generated columns, which the copy has as ordinary ones.
        let named = "SELECT group_concat(name) FROM pragma_table_info(?, 'main')";
        let names: String = db.query_row(named, [table], |row| row.get(0)).unwrap();
        db.execute(&format!("DELETE FROM main.{table}"), [])
            .unwrap();
        let insert = format!("INSERT INTO main.{table}({names}) SELECT {names} FROM real.{table}");
        println!("trial {table} {} rows", db.execute(&insert, []).unwrap());
    }
    // A start asks for the frozen policy of these sessions, which is in a table
    // that the copy does not have. No session row is compared.
    let policies = "UPDATE main.sessions SET required_policy_schema=NULL";
    db.execute(policies, []).unwrap();
    db.execute_batch("COMMIT").unwrap();
    drop(db);

    // The first start adds the built-in Skills of this release.
    Server::start(dir).await.stop().await;
    for (domain, tables) in TABLES {
        let all = || -> Vec<_> { tables.iter().map(|table| rows(&main(), table)).collect() };
        let before = all();
        let server = Server::start(dir).await;
        let started = Instant::now();
        server.move_there(domain).await;
        println!("trial {domain:?} there {:.1?}", started.elapsed());
        server.stop().await;

        let started = Instant::now();
        let server = Server::start(dir).await;
        println!("trial start {:.1?}", started.elapsed());
        let place = server.domains.parts.place(domain).await.unwrap();
        assert_eq!(place, DomainPlace::Home);
        if domain == Domain::Notifications {
            let pending = "SELECT count(*) FROM core_notifications_deliveries";
            let ledger = Connection::open(state(dir).join("home.sqlite3")).unwrap();
            let count: i64 = ledger.query_row(pending, [], |row| row.get(0)).unwrap();
            println!("trial {count} pushes wait in the ledger");
        } else if BACK.contains(&domain) {
            let started = Instant::now();
            let back = server.domains.move_to(domain, Target::Main).await.unwrap();
            assert!(back.is_ok(), "{domain:?} did not come back");
            println!("trial {domain:?} back {:.1?}", started.elapsed());
        }
        server.stop().await;
        assert!(all() == before, "{domain:?} has other rows");
        println!("trial {domain:?} has the same rows as before");
    }
}

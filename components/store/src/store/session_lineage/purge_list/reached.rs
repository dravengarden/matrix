//! Which tables of a ledger have rows of sessions, and what reaches them after a purge.
//! A domain does not move while its rows would stay behind.
use anyhow::{Result, ensure};

use super::DOMAINS;
use crate::actor_ledger::Connection;

/// Besides the columns with `session` in their name.
const NAMES: [&str; 3] = ["parent", "child", "sender"];

const WORK: &str = "forget_work_of_purged_sessions";
const TRANSCRIPT: &str = "forget_purged_transcripts";
const LIBRARY: &str = "the library's own Forget";
const SESSION: &str = "session_rows::forget, in the commit that decides the purge";
const STATE: &str = "moved_purge::forget_state, in the same commit";
/// It proves that the key was used. Without it a late retry would create the session again,
/// and send its first prompt twice. It has an ID and digests, and nothing removes it.
const BIRTH: &str = "stays for ever, so that a creation key works only once";
// Stop receipts remain authoritative after a session purge. A later
// revocation check still needs the recorded stop and agent evidence.
const STOP: &str = "retained revocation evidence, as in the main Store";
const KEPT: &str = "stays, as in the main Store";

/// Tables of domains that are not in `DOMAINS`, and what removes their rows, or why they
/// may stay. A new domain belongs into `DOMAINS`, not here.
const OTHERS: &[(&str, &str)] = &[
    (
        "core_acknowledgements_seen",
        "forget_acknowledgements_of_purged_sessions",
    ),
    ("core_account_registry_provider_account_agent_stops", STOP),
    ("core_account_registry_provider_account_stops", STOP),
    ("core_birth_keys", BIRTH),
    ("core_by_session_places", "by_session::forget"),
    ("core_calls_approvals", WORK),
    ("core_calls_inputs", WORK),
    ("core_calls_occurrences", "taken by the next push"),
    ("core_calls_prompts", WORK),
    ("core_calls_records", WORK),
    ("core_calls_sources", WORK),
    ("core_library_document_tombstones", KEPT),
    ("core_library_documents", KEPT),
    ("core_library_folders", "the parent is a folder"),
    ("core_library_places", LIBRARY),
    ("core_library_transfers", "end by themselves"),
    ("core_library_trashed", LIBRARY),
    ("core_notices_rows", WORK),
    ("core_notifications_intents", "end by their age"),
    ("core_pins_documents", "forget_pins_of_purged_sessions"),
    ("core_purge_sessions", "the note of the purge"),
    ("core_receipts_left", KEPT),
    ("core_receipts_operations", KEPT),
    ("core_session_bindings", STATE),
    ("core_session_completions", STATE),
    ("core_session_details", STATE),
    ("core_session_natives", STATE),
    ("core_session_parts", STATE),
    ("core_session_workers", STATE),
    ("core_session_commands", SESSION),
    ("core_session_items", SESSION),
    ("core_session_leases", SESSION),
    ("core_session_notices", SESSION),
    ("core_session_owners", "session_rows::disown"),
    ("core_session_prompts", SESSION),
    ("core_session_transfers", SESSION),
    ("core_signal_incidents", KEPT),
    ("core_tasks_commands", WORK),
    ("core_transcript_forks", TRANSCRIPT),
    ("core_transcript_images", TRANSCRIPT),
    ("core_transcript_inbox", TRANSCRIPT),
    ("core_transcript_inbox_images", TRANSCRIPT),
    ("core_transcript_ops", TRANSCRIPT),
    ("core_transcript_positions", TRANSCRIPT),
    ("core_transcript_rows", TRANSCRIPT),
    ("core_transcript_sessions", TRANSCRIPT),
    ("core_transcript_skipped", TRANSCRIPT),
    ("core_watches_rows", WORK),
    (
        "core_widgets_clicks",
        "nothing writes it before its move brings the entry",
    ),
    (
        "core_widgets_documents",
        "nothing writes it before its move brings the entry",
    ),
    (
        "core_widgets_sessions",
        "nothing writes it before its move brings the entry",
    ),
    ("core_workflows_agents", WORK),
    ("core_workflows_runs", WORK),
];

fn names_session(column: &str) -> bool {
    column.contains("session") || NAMES.contains(&column)
}

fn is_listed(domain: &str) -> bool {
    DOMAINS.iter().any(|entry| entry.name == domain)
}

/// Before rows of sessions come into the ledger.
///
/// # Errors
/// When the domain is not in the list.
pub(in crate::store) fn listed(domain: &str) -> Result<()> {
    ensure!(
        is_listed(domain),
        "{domain} do not move: they have rows of sessions and are not in purge_list"
    );
    Ok(())
}

/// The same for a domain that moves as a whole, once its tables are there. Its own word is
/// not enough, so this also looks at the columns.
///
/// # Errors
/// When a purge would leave rows of it behind.
pub(in crate::store) fn reached(db: &Connection, domain: &str, with_session: bool) -> Result<()> {
    if is_listed(domain) {
        return Ok(());
    }
    if with_session {
        return listed(domain);
    }
    let mut query = db.prepare(
        "SELECT t.name,c.name FROM sqlite_schema t, pragma_table_info(t.name) c \
         WHERE t.type='table' AND substr(t.name,1,length(?1))=?1",
    )?;
    let columns = query.query_map([format!("core_{domain}_")], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    for column in columns {
        let (table, column) = column?;
        ensure!(
            !names_session(&column) || OTHERS.iter().any(|(other, _)| *other == table),
            "{domain} do not move: a purge does not reach {table}, see purge_list"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, fs, path::Path};

    use super::*;
    use crate::store::ledger_place::DomainPlace;

    /// The columns of a table, from the text after its `(`.
    fn columns(text: &str) -> Vec<String> {
        let (mut depth, mut start, mut all) = (0, true, Vec::new());
        for line in text.lines() {
            let line = line.split("--").next().unwrap_or_default();
            let mut word = String::new();
            for char in line.chars().chain([' ']) {
                if start && (char.is_ascii_alphanumeric() || char == '_') {
                    word.push(char);
                    continue;
                }
                if start && !word.is_empty() {
                    all.push(std::mem::take(&mut word));
                    start = false;
                }
                match char {
                    '(' => depth += 1,
                    ')' if depth == 0 => return all,
                    ')' => depth -= 1,
                    ',' if depth == 0 => start = true,
                    _ => {}
                }
            }
        }
        panic!("a table without an end: {text:.80}")
    }

    /// Every ledger table in the sources that names a session in a column.
    fn tables(path: &Path, found: &mut BTreeSet<String>) {
        for entry in fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap();
            if name.contains("test") {
                continue;
            }
            if path.is_dir() {
                tables(&path, found);
            } else if path
                .extension()
                .is_some_and(|end| end == "rs" || end == "sql")
            {
                let text = fs::read_to_string(&path).unwrap();
                let text = text.split("#[cfg(test)]\nmod tests {").next().unwrap();
                for table in text.split("CREATE TABLE ").skip(1) {
                    let table = table.trim_start_matches("IF NOT EXISTS ");
                    let Some((name, rest)) = table.split_once('(') else {
                        continue;
                    };
                    let name = name.trim();
                    let is_name =
                        |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
                    if name.starts_with("core_")
                        && name.chars().all(is_name)
                        && columns(rest).iter().any(|column| names_session(column))
                    {
                        found.insert(name.into());
                    }
                }
            }
        }
    }

    /// A new table is in the list, or somebody says here what removes its rows. One that
    /// has come into the list, or is gone, leaves `OTHERS`.
    #[test]
    fn a_purge_reaches_every_table_with_rows_of_sessions() {
        let mut found = BTreeSet::new();
        let crates = Path::new(env!("CARGO_MANIFEST_DIR"));
        for sources in ["src", "../server-runtime/src", "../../src"] {
            tables(&crates.join(sources), &mut found);
        }
        found.retain(|table| {
            let of = |name: &str| table.starts_with(&format!("core_{name}_"));
            !DOMAINS.iter().any(|entry| of(entry.name))
        });
        let others: BTreeSet<_> = OTHERS
            .iter()
            .map(|(table, _)| (*table).to_owned())
            .collect();
        assert_eq!(found, others);
    }

    #[test]
    fn registry_retains_only_its_two_stop_tables_with_session_columns() {
        use crate::{actor_ledger::CoreTables, store::provider_accounts::home::Tables};
        let db = Connection::open_in_memory().unwrap();
        for step in Tables::STEPS {
            db.execute_batch(step).unwrap();
        }
        reached(&db, Tables::NAME, false).unwrap();
        db.execute_batch("CREATE TABLE core_account_registry_extra(session_id TEXT)")
            .unwrap();
        assert!(reached(&db, Tables::NAME, false).is_err());
    }

    #[test]
    fn a_domain_that_the_purge_does_not_know_is_refused() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE core_new_rows(id TEXT, for_session TEXT);
             CREATE TABLE core_plain_rows(id TEXT);
             CREATE TABLE core_pins_documents(id TEXT, session TEXT);
             CREATE TABLE core_pins_more(id TEXT, sender TEXT);",
        )
        .unwrap();
        let error = reached(&db, "new", false).unwrap_err().to_string();
        assert!(error.contains("core_new_rows"), "{error}");
        reached(&db, "plain", false).unwrap();
        assert!(reached(&db, "plain", true).is_err());
        // A reason is for one table, not for its domain.
        let error = reached(&db, "pins", false).unwrap_err().to_string();
        assert!(error.contains("core_pins_more"), "{error}");
        reached(&db, "model", true).unwrap();
        assert!(listed("plain").is_err() && listed("notes").is_ok());
    }

    /// The move itself asks, before a row leaves the main Store.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_move_waits_until_the_purge_reaches_its_rows() {
        use crate::store::{
            Store,
            account_controls::{ledger::HoldTables, test_home},
        };

        let directory = tempfile::tempdir().unwrap();
        let dir = directory.path();
        let url = format!("sqlite://{}?mode=rwc", dir.join("main.sqlite").display());
        let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
        store.migrate().await.unwrap();
        let ledger = test_home::open(dir);
        ledger.install_core::<HoldTables>().unwrap();
        test_home::execute(dir, "CREATE TABLE core_holds_more(session_id TEXT)");
        let refused = test_home::move_out(&store, &ledger, dir).await;
        let error = format!("{:#}", refused.unwrap_err());
        assert!(error.contains("core_holds_more"), "{error}");
        assert_eq!(store.holds_place().await, DomainPlace::Main);
        test_home::execute(dir, "DROP TABLE core_holds_more");
        test_home::move_out(&store, &ledger, dir).await.unwrap();
        assert_eq!(store.holds_place().await, DomainPlace::Home);
    }
}

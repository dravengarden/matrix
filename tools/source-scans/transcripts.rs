//! Which Store modules still name `events` or `transcript_anchors` in SQL.
//!
//! The rows of a moved session are not there, so a new query of
//! these tables would answer from old rows. Use `Store::transcript` instead.
//! The list may only get shorter. What each entry needs is in
//! `specs/changes/chg-n24pzc-hub-sunset/transcript-reads.md`.

use std::collections::BTreeMap;
use std::path::Path;

/// These stay on the old tables on purpose.
const OWN: &[&str] = &[
    // The interface, and the import that reads the old rows.
    "store/transcripts.rs",
    "store/transcript_source.rs",
    // The way back, which writes them behind the mark.
    "store/transcripts/returns.rs",
];

/// How often each file names the tables. Lower a number, or remove the line,
/// together with the query.
const LEFT: &[(&str, usize)] = &[
    ("store.rs", 3),
    ("store/context_start.rs", 3),
    ("store/managed_calls.rs", 1),
    ("store/managed_calls/notice_delivery/projection.rs", 3),
    ("store/native_conversation_purges/queries.rs", 2),
    ("store/restore.rs", 8),
    ("store/session_agents/advance.rs", 1),
    ("store/session_lineage/explore.rs", 8),
    ("store/session_lineage/pg.rs", 5),
    ("store/session_lineage/sqlite.rs", 5),
    ("store/session_lineage/turns_and_receipts.rs", 10),
    ("store/session_metadata.rs", 1),
    ("store/session_widgets.rs", 4),
    ("store/sqlite.rs", 8),
    ("store/sqlite/session_metadata.rs", 2),
    ("store/sqlite/startup.rs", 8),
    ("store/sqlite/startup/index_reads.rs", 4),
    ("store/transcript_anchors.rs", 15),
    ("store/turn_cache_facts/queries.rs", 4),
];

#[path = "../../components/store/src/store/transcripts/direct_reads/query.rs"]
mod query;
use query::named;

fn scan(root: &Path, dir: &Path, found: &mut BTreeMap<String, usize>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.strip_prefix(root).unwrap().to_str().unwrap();
        // Tests may write and compare the old rows.
        if name.contains("tests") || name.contains("fixtures") {
            continue;
        }
        if path.is_dir() {
            scan(root, &path, found);
        } else if path.extension().is_some_and(|end| end == "rs") && !OWN.contains(&name) {
            let count = named(&std::fs::read_to_string(&path).unwrap());
            if count > 0 {
                found.insert(name.to_owned(), count);
            }
        }
    }
}

#[test]
fn no_new_query_reads_the_old_transcript_tables() {
    let root = super::store_src();
    let mut found = BTreeMap::new();
    scan(&root, &root, &mut found);
    // This file names the tables to find them.
    found.remove("store/transcripts/direct_reads.rs");
    let left: BTreeMap<String, usize> = LEFT
        .iter()
        .map(|(file, count)| ((*file).to_owned(), *count))
        .collect();
    let mut wrong = Vec::new();
    for file in found.keys().chain(left.keys()) {
        let (now, listed) = (found.get(file), left.get(file));
        if now != listed {
            let now = now.copied().unwrap_or(0);
            let listed = listed.copied().unwrap_or(0);
            wrong.push(format!("(\"{file}\", {now}), listed: {listed}"));
        }
    }
    wrong.dedup();
    assert!(
        wrong.is_empty(),
        "read transcripts through Store::transcript, and lower the list when a query is gone:\n{}",
        wrong.join("\n")
    );
}

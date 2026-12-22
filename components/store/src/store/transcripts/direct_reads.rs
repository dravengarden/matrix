//! Which Store modules still name `events` or `transcript_anchors` in SQL.
//!
//! The rows of a moved session are not there ([`super`]), so a new query of
//! these tables would answer from old rows. Use [`super::Transcript`] instead.
//! The list may only get shorter. What each entry needs is in
//! `specs/changes/chg-n24pzc-hub-sunset/transcript-reads.md`.

use std::collections::BTreeMap;
use std::path::Path;

/// These stay on the old tables on purpose.
const OWN: &[&str] = &[
    // The interface, and the import that reads the old rows.
    "store/transcripts.rs",
    "store/transcript_source.rs",
];

/// How often each file names the tables. Lower a number, or remove the line,
/// together with the query.
const LEFT: &[(&str, usize)] = &[
    ("store.rs", 13),
    ("store/agent_api_operations/peer_watches.rs", 4),
    ("store/agent_api_operations/prompt_evidence.rs", 4),
    ("store/card_reads.rs", 3),
    ("store/context_start.rs", 3),
    ("store/eval_sources/events.rs", 3),
    ("store/eval_sources/pre_delete.rs", 1),
    ("store/managed_calls.rs", 1),
    ("store/managed_calls/notice_delivery.rs", 2),
    ("store/managed_calls/notice_delivery/projection.rs", 3),
    ("store/managed_calls/notice_delivery/tables.rs", 8),
    ("store/managed_calls/wait_observation.rs", 2),
    ("store/native_conversation_purges/queries.rs", 6),
    ("store/native_conversation_purges/writers.rs", 2),
    ("store/prompt_dispatches.rs", 2),
    ("store/provider_accounts/legacy_cleanup.rs", 1),
    ("store/restore.rs", 10),
    ("store/session_agents/advance.rs", 1),
    ("store/session_lineage/explore.rs", 8),
    ("store/session_lineage/pg.rs", 5),
    ("store/session_lineage/sqlite.rs", 5),
    ("store/session_lineage/turns_and_receipts.rs", 10),
    ("store/session_metadata.rs", 1),
    ("store/session_pinned_docs/queries.rs", 2),
    ("store/session_widgets.rs", 4),
    ("store/session_widgets/interactions.rs", 4),
    ("store/sqlite.rs", 18),
    ("store/sqlite/session_metadata.rs", 2),
    ("store/sqlite/startup.rs", 12),
    ("store/transcript_anchors.rs", 15),
    ("store/turn_cache_facts/queries.rs", 13),
    ("store/workflows/agent_queries.rs", 2),
];

const TABLES: [&str; 2] = ["events", "transcript_anchors"];

/// How often SQL in `source` names one of the tables. It looks at words, so
/// line breaks and quotes between them do not matter.
fn named(source: &str) -> usize {
    let code = source
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"));
    let code = code.collect::<Vec<_>>().join("\n");
    let words: Vec<&str> = code
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty())
        .collect();
    let pairs = words.windows(2).filter(|pair| {
        let table = |word| TABLES.contains(&word);
        let before = matches!(pair[0], "FROM" | "JOIN" | "INTO" | "UPDATE" | "TABLE");
        // A table name that is put into a query later.
        (before && table(pair[1])) || (table(pair[0]) && matches!(pair[1], "AS" | "INDEXED"))
    });
    // `FROM events AS e` is one query, not two.
    let mut tables: Vec<*const u8> = pairs
        .map(|pair| pair[usize::from(TABLES.contains(&pair[1]))].as_ptr())
        .collect();
    tables.dedup();
    tables.len()
}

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
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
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

#[test]
fn a_query_is_found_however_it_is_written() {
    assert_eq!(named("\"SELECT 1 FROM events WHERE seq=1\""), 1);
    assert_eq!(
        named("\"SELECT 1 FROM \\\n   events e\", \"JOIN events\""),
        2
    );
    assert_eq!(named("\"INSERT INTO transcript_anchors(seq)\""), 1);
    assert_eq!(named("\"events AS e INDEXED BY some_idx\""), 1);
    assert_eq!(named("\"FROM events AS e\", \"UPDATE events SET\""), 2);
    assert_eq!(named("// SELECT 1 FROM events\nlet events = 1;"), 0);
    assert_eq!(
        named("\"FROM subagent_events e JOIN core_events events\""),
        0
    );
}

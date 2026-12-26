use std::path::Path;
/// A statement elsewhere would use the rows a move leaves behind.
#[test]
fn only_these_files_name_the_tables_of_the_pinned_documents() {
    fn scan(dir: &Path, root: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                scan(&path, root, found);
            } else if path.extension().is_some_and(|kind| kind == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                let sql = ["FROM ", "INTO ", "UPDATE ", "JOIN ", "ON "]
                    .iter()
                    .any(|word| {
                        ["session_pinned_docs", "session_doc_snapshots"]
                            .iter()
                            .any(|table| text.contains(&format!("{word}{table}")))
                    });
                if sql || text.contains("\"session_pinned_docs\"") {
                    let name = path.strip_prefix(root).unwrap().to_string_lossy();
                    found.push(name.into_owned());
                }
            }
        }
    }
    let components = &super::root().join("components");
    let mut found = Vec::new();
    scan(components, components, &mut found);
    found.sort();
    assert_eq!(
        found,
        [
            // A trial on a private copy.
            "server-runtime/src/server/home_domains/tests/real_rows.rs",
            // That a move leaves nothing new there.
            "server-runtime/src/server/principal/tests/pins.rs",
            // PostgreSQL to SQLite.
            // Names of the tables only. The move of a session leaves them alone.
            "store/src/store/session_export.rs",
            "store/src/store/session_pinned_docs/queries.rs",
            // This list.
            "store/src/store/session_pinned_docs/sequence.rs",
            "store/src/store/session_pinned_docs/tests.rs",
            "store/src/store/storage_contract_tests/schema.rs",
        ]
    );
}

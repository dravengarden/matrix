//! The usage that producers on the Machines report, and which Machine reads the
//! usage of an account. All SQL on these rows is here: they move to the Home
//! ledger together (`specs/changes/chg-n24pzc-hub-sunset`, "Moving accounts,
//! auth and Machines").

mod event;
mod execution;
pub mod history;
pub(super) mod home;
mod ingest;
mod postgres;
pub(super) mod sqlite;
mod totals;

#[cfg(test)]
pub(super) use event::validation_tests;

#[cfg(test)]
mod tests {
    use std::path::Path;

    const TABLES: [&str; 3] = [
        "provider_usage_events",
        "provider_usage_producers",
        // The name alone is also a method.
        "FROM usage_execution_machines",
    ];

    /// A statement elsewhere would use the rows a move leaves behind.
    #[test]
    fn only_these_files_name_the_usage_tables() {
        fn scan(dir: &Path, root: &Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    scan(&path, root, found);
                } else if path.extension().is_some_and(|kind| kind == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    if TABLES.iter().any(|table| text.contains(table)) {
                        let name = path.strip_prefix(root).unwrap().to_string_lossy();
                        found.push(name.into_owned());
                    }
                }
            }
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut found = Vec::new();
        for dir in ["src", "components"] {
            scan(&root.join(dir), &root, &mut found);
        }
        found.sort();
        assert_eq!(
            found,
            [
                // The diagnostic views of PostgreSQL join them with other tables.
                "components/store/src/store.rs",
                "components/store/src/store/copy.rs",
                // Names of the tables only. The move of a session leaves them alone.
                "components/store/src/store/session_export.rs",
                "components/store/src/store/usage.rs",
                "components/store/src/store/usage/execution.rs",
                "components/store/src/store/usage/history.rs",
                "components/store/src/store/usage/home.rs",
                "components/store/src/store/usage/ingest.rs",
                "components/store/src/store/usage/postgres.rs",
                "components/store/src/store/usage/sqlite.rs",
            ]
        );
    }
}

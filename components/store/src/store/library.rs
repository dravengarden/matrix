//! The sidebar's library: for now the two orders of the sidebar. They are in
//! the main Store, or in the Home ledger behind the `library` actor.
#[cfg(any(test, feature = "test-support"))]
use super::preferences::faults;
use super::{StorageBackend, Store, observed_sql as sql};

pub mod agent_folders;
pub mod agents;
pub mod documents;
pub mod fence;
pub mod folder_only;
pub mod folders;
pub mod import;
pub mod marks;
pub(in crate::store) mod moves;
mod place;
pub mod purge;
pub mod removal;
pub mod rows;
pub mod side;
pub mod switch;
pub mod trash;

pub use place::LibraryCommands;
pub(in crate::store) use place::Place;

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// A statement elsewhere would use the rows a move leaves behind.
    #[test]
    fn only_these_files_name_the_stored_orders() {
        fn scan(dir: &Path, root: &Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    scan(&path, root, found);
                } else if path.extension().is_some_and(|kind| kind == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    if text.contains("workspace_item_order")
                        || text.contains("sessions SET position")
                        || text.contains("ORDER BY position ASC NULLS")
                        || text.contains("ORDER BY position IS NULL")
                    {
                        let name = path.strip_prefix(root).unwrap().to_string_lossy();
                        found.push(name.into_owned());
                    }
                }
            }
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        scan(&root, &root, &mut found);
        found.sort();
        assert_eq!(
            found,
            [
                // The writer of the positions, for PostgreSQL and for SQLite.
                "store.rs",
                "store/copy.rs",
                "store/library.rs",
                "store/library/place.rs",
                // Both are sorted again by `arrange_sessions`.
                "store/restore.rs",
                "store/sqlite.rs",
                "store/sqlite/startup/index_reads.rs",
            ]
        );
    }
}

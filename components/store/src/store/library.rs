//! The sidebar's library: for now the two orders of the sidebar. They are in
//! the main Store, or in the Home ledger behind the `library` actor.
#[cfg(any(test, feature = "test-support"))]
use super::preferences::faults;
use super::{StorageBackend, Store, observed_sql as sql};

pub mod agent_folders;
pub mod agents;
pub mod documents;
pub mod erase;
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

    /// The files of this crate whose text is `wanted`.
    fn files(wanted: impl Fn(&str) -> bool) -> Vec<String> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut open = vec![root.clone()];
        let mut found = Vec::new();
        while let Some(dir) = open.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    open.push(path);
                } else if path.extension().is_some_and(|kind| kind == "rs")
                    && wanted(&std::fs::read_to_string(&path).unwrap())
                {
                    let name = path.strip_prefix(&root).unwrap().to_string_lossy();
                    found.push(name.into_owned());
                }
            }
        }
        found.sort();
        found
    }

    /// A statement elsewhere would use the rows a move leaves behind.
    #[test]
    fn only_these_files_name_the_stored_orders() {
        let found = files(|text| {
            text.contains("workspace_item_order")
                || text.contains("sessions SET position")
                || text.contains("ORDER BY position ASC NULLS")
                || text.contains("ORDER BY position IS NULL")
        });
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

    /// The same for folders, drafts and places. Whoever is added here first asks
    /// `library_home` or `library_writer` which side has the rows.
    #[test]
    fn only_these_files_use_the_stored_library() {
        const TABLES: [&str; 10] = [
            "session_folders",
            "draft_documents",
            "draft_document_owners",
            "draft_document_operations",
            "draft_document_history",
            "draft_document_trash_meta",
            "draft_document_tombstones",
            "draft_document_purged_ops",
            "draft_workspace_folder_imports",
            "folder_trash_only_receipts",
        ];
        let name = |word: &str| {
            let of_name = |one: char| one.is_ascii_alphanumeric() || one == '_';
            let start = word.find(of_name).unwrap_or(word.len());
            let word = &word[start..];
            word[..word.find(|one| !of_name(one)).unwrap_or(word.len())].to_owned()
        };
        let found = files(|text| {
            // Without the `\` that ends a line of a statement.
            let words: Vec<_> = text.split_whitespace().filter(|one| *one != "\\").collect();
            let table = words.windows(2).any(|two| {
                matches!(name(two[0]).as_str(), "FROM" | "JOIN" | "INTO" | "UPDATE")
                    && TABLES.contains(&name(two[1]).as_str())
            });
            table || text.contains("sessions SET folder_id")
        });
        assert_eq!(
            found,
            [
                // Folders and places, for PostgreSQL and for SQLite.
                "store.rs",
                "store/agents.rs",
                "store/agents/home/copy.rs",
                "store/agents/replacement.rs",
                "store/agents/sequence.rs",
                "store/agents/sequence/adoption.rs",
                // Behind `store/draft_documents/sides.rs`.
                "store/draft_documents.rs",
                "store/draft_documents/atomic_transfers.rs",
                "store/draft_documents/tests.rs",
                "store/draft_documents/trash.rs",
                "store/library.rs",
                // The move and the way back.
                "store/library/documents/copy.rs",
                "store/library/erase.rs",
                "store/library/fence.rs",
                "store/library/folders.rs",
                "store/library/import.rs",
                "store/session_trash.rs",
                "store/sqlite.rs",
                "store/storage_contract_tests.rs",
                "store/workspace_documents.rs",
            ]
        );
    }
}

#[path = "../../components/store/src/store/library/test_files.rs"]
mod test_files;
/// A statement elsewhere would use the rows a move leaves behind.
#[test]
fn only_these_files_name_the_stored_orders() {
    let found = test_files::files(&super::store_src(), |text| {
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

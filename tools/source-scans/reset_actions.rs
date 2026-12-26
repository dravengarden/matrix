/// The files that may name the tables of scheduled resets and their log. A move
/// of these rows has to change each of them.
const ALLOWED: [&str; 6] = [
    // The diagnostic views of PostgreSQL.
    "components/store/src/store.rs",
    "components/store/src/store/account_reset_schedules.rs",
    // The copy from PostgreSQL to SQLite.
    "components/store/src/store/copy.rs",
    "components/store/src/store/reset_actions.rs",
    "components/store/src/store/restored_resets.rs",
    // Tests of the migrations.
    "src/migration_policy.rs",
];

#[test]
fn only_these_files_name_the_reset_tables() {
    let tables = [
        "provider_account_reset_schedules",
        "scheduled_provider_actions",
        "provider_action_logs",
    ];
    assert_eq!(super::table_files::files_naming(&tables), ALLOWED);
}

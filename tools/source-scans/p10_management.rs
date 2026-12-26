/// A statement elsewhere would use the rows a move leaves behind.
#[test]
fn only_these_files_name_the_policy_and_grant_tables() {
    assert_eq!(
        super::table_files::files_naming(&[
            "p10_account_grants",
            "p10_admission_freezes",
            "p10_admission_records",
            "p10_management_profiles",
            "p10_profile_bindings",
            "p10_reservation_ledger",
            "passive_spend_ledger",
            "specialized_tool_grants",
            "specialized_tool_holds",
        ]),
        [
            "components/store/src/store/admission_ledger.rs",
            "components/store/src/store/admission_ledger/atomic.rs",
            // The copy from PostgreSQL to SQLite.
            "components/store/src/store/copy.rs",
            "components/store/src/store/p10_management/grants.rs",
            "components/store/src/store/p10_management/metrics.rs",
            "components/store/src/store/p10_management/profiles.rs",
            "components/store/src/store/quota_admission/rows.rs",
            // Names of the tables only. The move of a session leaves them alone.
            "components/store/src/store/session_export.rs",
            // Checks that returning Supply preserves every offering referenced by a Main tool grant.
            "components/store/src/store/supply/home/rows.rs",
            "components/store/src/store/supply/tool_grants.rs",
            // Compiled for tests only.
            "src/migration_policy.rs",
        ]
    );
}

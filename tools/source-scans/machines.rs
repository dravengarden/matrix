const ALLOWED: [&str; 28] = [
    // A fixture of tests.
    "components/server-runtime/src/server/agents/policy/parity.rs",
    // The copy from PostgreSQL to SQLite.
    "components/store/src/store/copy.rs",
    "components/store/src/store/machines.rs",
    "components/store/src/store/machines/ledger.rs",
    "components/store/src/store/machines/ledger/settle.rs",
    "components/store/src/store/machines/postgres.rs",
    "components/store/src/store/machines/sqlite.rs",
    // Locks the Machine and compares its epoch in the transaction of the journal.
    "components/store/src/store/plugin_operations.rs",
    // Writes the reserved local Machine with the session.
    "components/store/src/store/policy_profiles/fence.rs",
    // Accounts lock the Machine and check its key in their own transactions.
    // They change with the registry.
    "components/store/src/store/provider_accounts.rs",
    "components/store/src/store/provider_accounts/browser_pending_navigations.rs",
    "components/store/src/store/provider_accounts/browser_share_resets.rs",
    "components/store/src/store/provider_accounts/grants.rs",
    "components/store/src/store/provider_accounts/logins.rs",
    "components/store/src/store/provider_accounts/logins/dispatch.rs",
    "components/store/src/store/provider_accounts/logins/native_admission.rs",
    "components/store/src/store/provider_accounts/logins/native_binding.rs",
    "components/store/src/store/provider_accounts/logins/native_logout.rs",
    "components/store/src/store/provider_accounts/portable.rs",
    "components/store/src/store/provider_accounts/portable/sign_in.rs",
    "components/store/src/store/provider_accounts/revocation/account_removals.rs",
    "components/store/src/store/provider_accounts/revocation/browser_revocations.rs",
    "components/store/src/store/provider_accounts/revocation/login_stops.rs",
    "components/store/src/store/provider_accounts/revocation/remote_wipes.rs",
    "components/store/src/store/provider_accounts/revocation/stops.rs",
    // Joins a session with its Machine.
    "components/store/src/store/session_dimensions.rs",
    // Sets the clock of the local Machine in a prepared database of the tests.
    "components/store/src/store/sqlite.rs",
    // Compare the epoch in the transaction that takes the usage.
    "components/store/src/store/usage/sqlite.rs",
];

/// A statement elsewhere would use the rows a move leaves behind.
#[test]
fn only_these_files_name_the_machine_tables() {
    let tables = ["machines", "machine_enrollment_tokens"];
    assert_eq!(super::table_files::files_naming(&tables), ALLOWED);
}

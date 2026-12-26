const ALLOWED: [&str; 29] = [
    // Core passkeys, their own source.
    "components/store/src/core_passkeys.rs",
    // The move into a file of its own.
    "components/store/src/store/auth/file.rs",
    "components/store/src/store/auth/place.rs",
    "components/store/src/store/auth/postgres/clients.rs",
    "components/store/src/store/auth/postgres/devices.rs",
    "components/store/src/store/auth/postgres/passkeys.rs",
    "components/store/src/store/auth/postgres/sessions.rs",
    "components/store/src/store/auth/postgres/tokens.rs",
    "components/store/src/store/auth/postgres/users.rs",
    "components/store/src/store/auth/sqlite/clients.rs",
    "components/store/src/store/auth/sqlite/devices.rs",
    "components/store/src/store/auth/sqlite/passkeys.rs",
    "components/store/src/store/auth/sqlite/sessions.rs",
    "components/store/src/store/auth/sqlite/tokens.rs",
    "components/store/src/store/auth/sqlite/users.rs",
    // Which pushes of an automation a browser takes, joined with its rows.
    "components/store/src/store/automations/push.rs",
    // Each the only source of its own tables.
    "components/store/src/store/browser_devices.rs",
    "components/store/src/store/cardea_operations.rs",
    "components/store/src/store/cardea_v4.rs",
    // The copy from PostgreSQL to SQLite.
    "components/store/src/store/copy.rs",
    "components/store/src/store/core_security.rs",
    // A passkey proof raises the sign-in in one transaction.
    "components/store/src/store/passkey_step_up.rs",
    // A confirmation reads the sign-in, and the mirror reads the browsers,
    // each in its own transaction.
    "components/store/src/store/portolan.rs",
    "components/store/src/store/push_subscriptions.rs",
    // Join a session with the name of its owner.
    "components/store/src/store/restore.rs",
    // Names of the tables only. The move of a session leaves them alone.
    "components/store/src/store/session_export.rs",
    "components/store/src/store/sqlite/startup/index_reads.rs",
    // Tests of the migrations.
    "src/migration_policy.rs",
    // Names of the tables only.
    "src/portolan/registry.rs",
];

/// A statement elsewhere would use the rows a move leaves behind.
#[test]
fn only_these_files_name_the_auth_tables() {
    let tables = [
        "users",
        "user_sessions",
        "user_api_tokens",
        "user_passkeys",
        "admin_passkeys",
        "user_devices",
        "user_device_refresh_tokens",
        "active_client_leases",
        "capacity_waiters",
        "oidc_logout_jtis",
        "auth_audit_events",
        "external_passkey_ceremonies",
        "core_security_authority",
        "browser_device_bindings",
        "cardea_operations",
        "cardea_operation_capacity",
        "cardea_v4_logins",
        "cardea_v4_proofs",
        "cardea_v4_intents",
        "web_push_subscriptions",
        "web_push_subscription_capabilities",
    ];
    assert_eq!(super::table_files::files_naming(&tables), ALLOWED);
}

//! P10-C management plane store module (`chg-m084ea`, `req-v2a106`, `req-v2a108`):
//! - Scoped non-owner Account Grants (`p10_account_grants`)
//! - Versioned Portolan B management profiles (`p10_management_profiles`)
//! - Immutable profile revision bindings (`p10_profile_bindings`)
//! - Owner-only budget & admission summary metrics over `p10_reservation_ledger`
//!   and `p10_admission_records`.

mod ceilings;
mod environments;
mod grants;
mod metrics;
mod profiles;
mod types;

pub use environments::{EnvironmentWriteRefusal, ProjectEnvironmentDocument, read_selection};
pub(super) use profiles::CURRENT_PROFILES;
pub use types::*;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod source_tests {
    /// A statement elsewhere would use the rows a move leaves behind.
    #[test]
    fn only_these_files_name_the_policy_and_grant_tables() {
        assert_eq!(
            crate::store::test_table_files::files_naming(&[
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
}

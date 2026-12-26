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

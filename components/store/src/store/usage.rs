//! The usage that producers on the Machines report, and which Machine reads the
//! usage of an account. All SQL on these rows is here: they move to the Home
//! ledger together (`specs/changes/chg-n24pzc-hub-sunset`, "Moving accounts,
//! auth and Machines").
//! `provider_usage_events` holds the reports and `provider_usage_producers`
//! identifies the reporting producers.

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

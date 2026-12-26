//! Repository inventories. Their inputs belong to the whole workspace.
use std::path::{Path, PathBuf};

pub(super) fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
}

fn store_src() -> PathBuf {
    root().join("components/store/src")
}

mod account_controls;
mod agents;
mod auth;
mod context_rollover;
mod holds;
mod hub_subagents;
mod journals;
mod library;
mod machines;
mod observed_sql;
mod p10_management;
mod portolan;
mod preferences;
mod readers_tests;
mod receipts;
mod reset_actions;
mod session_agents;
mod session_pinned_docs;
mod sqlite_observe;
mod table_files;
mod transcripts;
mod usage;

//! Dormant homes for session assignments and two kinds of evidence that survive
//! the session. Each moves separately. No registration or purge writer changes.
//!
//! Before assigning a release number to 1038:
//!
//! * Switch the purge proof INSERT, fork reservation and receipt UPDATEs
//!   on delete and clear in the same release as their readers. The guards
//!   refuse all of those Main writes after a move. Readers include
//!   `worktree_deletion` (including HISTORICAL), `retained_session_ids`,
//!   freeze floors, `transcript_candidates` and `transcript_head`.
//! * Record a ledger proof only after the Main DELETE commits. In doubt,
//!   `worktree_deletion` must return an error or `LiveOrUnsupported`.
//! * Soft deletion already marks a fork receipt deleted. A restored Main can
//!   lack the session during uninstall retention even when generations agree.
//!   After a move, including after return to Main, a receipt alone must never
//!   authorize cleanup. Require a noted purge or a matching placement proof.
//! * Give `fence_assignments` a ledger path for halt, `copy_definitions`
//!   and `restore_definitions`. Updating moved assignments in Main is
//!   refused and would block the return of experiment definitions.
mod assignments;
mod evidence;
#[cfg(test)]
mod tests;

pub(in crate::store) use assignments::Assignments;
pub(in crate::store) use evidence::{Proofs, Receipts};

// Provisional. No release writes this format.
const FORMAT: u32 = 1038;

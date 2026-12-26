//! Dormant homes for session assignments and two kinds of evidence that survive
//! the session. Each moves separately. No registration or purge writer changes.
mod assignments;
mod evidence;
#[cfg(test)]
mod tests;

pub(in crate::store) use assignments::Assignments;
pub(in crate::store) use evidence::{Proofs, Receipts};

// Provisional. No release writes this format.
const FORMAT: u32 = 1038;

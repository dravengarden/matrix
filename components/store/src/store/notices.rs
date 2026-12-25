//! Completion notices as rows of the Home ledger, for the actor
//! `notices:<session>`. The delivery itself belongs to the session: the actor
//! hands a notice over once, and settles its row by the session's answer and
//! the transcript. Nothing in production uses this yet.
mod asked;
mod conversation;
pub mod follow;
pub mod handoffs;
pub mod ledger;
pub mod moving;
pub mod new_work;
mod open;
#[cfg(any(test, feature = "test-support"))]
mod open_for_test;
mod place;
pub mod reads;
pub mod rules;
pub mod start;
pub mod watches;

pub use asked::{Asked, Step as AskedStep};
pub(in crate::store) use conversation::note_work_clear;

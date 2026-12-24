//! Completion notices as rows of the Home ledger, for the actor
//! `notices:<session>`. The delivery itself belongs to the session: the actor
//! hands a notice over once, and settles its row by the session's answer and
//! the transcript. Nothing in production uses this yet.
pub mod ledger;
mod moving;
pub mod rules;
pub mod start;
pub mod watches;

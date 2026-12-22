//! The transcript as a Core record: joined rows, the durable worker positions
//! and the decisions they raise, written by one writer in one commit.
//!
//! - [`position`]: which worker events are durable and may be acknowledged.
//! - [`record`]: what one commit holds, and the storage seam.
//! - [`writer`]: joins events into rows and decides when to commit.
//! - [`sqlite`]: the tables, as functions over the ledger's transaction.
//!
//! Live deltas go to clients at once and are never stored. A row is stored when
//! its block closes, or at a slow checkpoint while it stays open. After a
//! crash the worker replays from D, and the rows still marked open continue
//! ([`crate::persistence::blocks`]).
//!
//! Nothing in production uses this module yet. The home ledger
//! ([`crate::actor_ledger`]) will own the connection and implement
//! [`record::TranscriptRecord`] with the functions in [`sqlite`].

pub mod position;
pub mod record;
pub mod sqlite;
pub mod writer;

#[cfg(test)]
mod tests;

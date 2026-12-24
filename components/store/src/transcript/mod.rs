//! The transcript as a Core record: joined rows, the durable worker positions
//! and the decisions they raise, written by one writer in one commit.
//!
//! - [`position`]: which worker events are durable and may be acknowledged.
//! - [`projection`]: which events become rows, and what they say.
//! - [`record`]: what one commit holds, and the storage seam.
//! - [`writer`]: joins events into rows and decides when to commit.
//! - [`sqlite`]: the tables, in the home ledger.
//!
//! Live deltas go to clients at once and are never stored. A row is stored when
//! its block closes, or at a slow checkpoint while it stays open. After a
//! crash the worker replays from D, and the rows still marked open continue
//! ([`crate::persistence::blocks`]).
//!
//! The home ledger ([`crate::actor_ledger::Ledger`]) is the
//! [`record::TranscriptRecord`]. Its writer thread shares commits with actors,
//! so one transcript commit stays at about 1 MiB. Nothing in production uses this
//! module yet.

mod forks;
pub mod images;
pub mod import;
pub mod position;
pub mod projection;
mod purge;
pub mod record;
pub mod sqlite;
pub mod writer;

#[cfg(test)]
mod tests;

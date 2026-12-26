//! The decision rules of one Matrix session, without anything that runs them.
//!
//! A rule family is a [`Rules`] implementation: it takes the family's state, a
//! command and the caller's clock, and returns the new state, the events that
//! happened and the effects the caller must carry out, all as data. Nothing
//! here reads a clock, creates an ID, or reaches a store, a socket or a lock.
//!
//! Today the Controller's Hub calls these rules under its session lock and
//! writes its store as before. The same values are shaped to become a ledger
//! transition later: they serialize, [`snapshot`] versions and bounds them,
//! and text that can grow is held by reference or under a fixed limit.
//! See `README.md` for the families that have moved and those that remain.

pub mod advance;
pub mod attention;
pub mod background;
pub mod clear;
pub mod configuration;
pub mod context;
pub mod delivery_history;
pub mod epoch;
pub mod flight;
pub mod fork;
mod kernel;
pub mod lineage;
pub mod parent;
pub mod proof;
pub mod queue;
pub mod release;
pub mod reload;
pub mod request;
pub mod restart;
pub mod schedule;
pub mod session;
pub mod snapshot;
pub mod startup;
pub mod stop;
pub mod transcript;
pub mod transfer;
pub mod trash;
pub mod work;

pub use kernel::{Never, Now, Outcome, Rules, Status, settled};

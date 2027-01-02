//! Copies of the ledger on other hosts, page by page. `Feed` belongs to the
//! ledger that decides, `Copy` to one that only reads. Between them goes an
//! `Increment`: every page that changed after one position, as it is at a later
//! one. The feed keeps nothing about a copy. So any number of them may ask, may
//! be away for long, and may get the same increment twice.
//!
//! The position counts the commits. It begins at the time of the start, so it
//! also grows over a restart of the service.
mod feed;
mod node;
mod pages;
pub(crate) mod trail;

pub use feed::{Answer, Compared, Feed, Parts};
pub use node::{Another, Applied, Copy, Differs, Stage, lost};
pub use pages::Increment;

/// SQLite's own page size, which the ledger never changed.
pub(crate) const PAGE: usize = 4096;
/// SQLite keeps its file locks here. The page is never written and never read.
const LOCKED: u32 = (1 << 30) / PAGE as u32 + 1;
/// Pages whose checksums are compared as one.
const GROUP: usize = 64;
#[cfg(test)]
mod tests;

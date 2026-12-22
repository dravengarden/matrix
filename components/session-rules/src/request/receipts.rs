//! The commands that ended, for as long as a client may repeat them.
//!
//! The ledger is bounded by time and by refusing new commands, never by
//! dropping a receipt: a dropped one would turn a repeat into a second send.
//! It is too large for a session snapshot and keeps a record of its own.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::super::Now;

/// How long a client may repeat a request whose reply it lost. An older repeat
/// is refused without effect.
pub const REPLAY_HORIZON_MS: i64 = 24 * 60 * 60 * 1000;

/// How far ahead of the Controller a client's clock may run. A command stamped
/// further ahead is refused, so no repeat can outlive the receipts.
pub const CLOCK_SKEW_MS: i64 = 60 * 60 * 1000;

/// The longest command id a receipt records (client ids are about 40).
pub const MAX_COMMAND_BYTES: usize = 128;

/// Unexpired receipts one session may hold. Past this a new request is
/// refused, so the ledger stays one bounded store write.
pub const MAX_RECEIPTS: usize = 4096;

const RETENTION_MS: i64 = REPLAY_HORIZON_MS + CLOCK_SKEW_MS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Receipt {
    #[serde(rename = "cmid")]
    command: String,
    at_ms: i64,
}

impl Receipt {
    fn live(&self, now: Now) -> bool {
        now.unix_ms().saturating_sub(self.at_ms) <= RETENTION_MS
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Receipts {
    ended: VecDeque<Receipt>,
    /// Changed since it was last stored.
    unwritten: bool,
}

impl Receipts {
    #[must_use]
    pub fn restored(stored: Option<&Value>, now: Now) -> Self {
        let entries = stored.and_then(Value::as_array).into_iter().flatten();
        let ended = entries
            .filter_map(|entry| match entry {
                // Before receipts carried a time: keep them a full horizon.
                Value::String(command) if command.len() <= MAX_COMMAND_BYTES => Some(Receipt {
                    command: command.clone(),
                    at_ms: now.unix_ms(),
                }),
                Value::String(_) => None,
                entry => Some(Receipt {
                    command: entry.get("cmid")?.as_str()?.to_owned(),
                    at_ms: entry.get("at_ms")?.as_i64()?,
                }),
            })
            .collect();
        let mut receipts = Self {
            ended,
            unwritten: false,
        };
        receipts.expire(now);
        receipts
    }

    fn retain(&mut self, keep: impl FnMut(&Receipt) -> bool) {
        let before = self.ended.len();
        self.ended.retain(keep);
        self.unwritten |= before != self.ended.len();
    }

    pub fn expire(&mut self, now: Now) {
        self.retain(|receipt| receipt.live(now));
    }

    pub fn end(&mut self, command: String, now: Now) {
        self.reopen(&command);
        self.ended.push_back(Receipt {
            command,
            at_ms: now.unix_ms(),
        });
        self.unwritten = true;
        self.expire(now);
    }

    pub fn reopen(&mut self, command: &str) {
        self.retain(|receipt| receipt.command != command);
    }

    #[must_use]
    pub fn knows(&self, command: &str, now: Now) -> bool {
        (self.ended.iter()).any(|receipt| receipt.command == command && receipt.live(now))
    }

    /// Whether another request may be admitted. Expired receipts hold no
    /// place, so a full ledger frees itself.
    pub fn admit(&mut self, now: Now) -> bool {
        self.expire(now);
        self.ended.len() < MAX_RECEIPTS
    }

    /// The ledger to store, once it changed.
    pub fn take_unwritten(&mut self) -> Option<Value> {
        std::mem::take(&mut self.unwritten).then(|| serde_json::json!(self.ended))
    }
}

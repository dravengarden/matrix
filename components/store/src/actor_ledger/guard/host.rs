//! The host owns the format floor, key membership and digest algorithm.
//! These are build-time values, never options supplied by a caller.
use super::Policy;

pub(crate) const POLICY: Policy = Policy {
    guard_floor: crate::ledger_format::GUARD,
    required_reader: crate::ledger_format::required_reader,
    restricted: &["claude-code", "claude-deepseek", "matrix-pi-anthropic"],
    digest: crate::digest::hex_sha256,
};

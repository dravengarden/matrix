//! A second host of this service near the person. It is the same program with
//! another role. The main decides and runs everything; a node has a copy of its
//! ledger, answers reads from it and passes everything else on.
//!
//! The main knows of no node: each asks for what came after the state it has.
//! So any number of them may ask, and one that is slow or gone holds up nobody.
//!
//! `feed` is the main's side, `follow` keeps the copy, `passing` is the way to
//! the main, and `serve` decides which of both answers a request. `check` looks
//! whether both still say the same.
mod check;
pub(super) mod feed;
mod follow;
mod passing;
pub(super) mod serve;

use node_wire as wire;
use serde::Deserialize;
use std::path::PathBuf;

// What a node asks the main.
const NEXT: &str = "/v1/node/next";
const COMPARE: &str = "/v1/node/compare";
const PARTS: &str = "/v1/node/parts";
const CHECK: &str = "/v1/node/check";
const READ_AT: &str = "/v1/node/read";

/// What this process is for its service. Read once, at the start.
#[derive(Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
pub(super) enum Role {
    /// Without `nodes` it is a service as it always was.
    Main {
        #[serde(default)]
        nodes: bool,
    },
    Node(Main),
}

impl Default for Role {
    fn default() -> Self {
        Self::Main { nodes: false }
    }
}

/// Where a node finds the service that decides.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Main {
    /// Plain HTTP on this host: a line that is encrypted ends here.
    pub(super) main: String,
    /// A file with what `credentials FILE issue node NAME` printed.
    pub(super) credential: PathBuf,
    /// Compares its answers with those of the main one after the other, as
    /// after an installation, and not one in a minute.
    #[serde(default)]
    pub(super) shadow: bool,
}

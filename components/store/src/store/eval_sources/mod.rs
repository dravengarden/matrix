//! Bounded reads of the Controller's durable projector sources.
//!
//! What a domain keeps is read by a method in the module of that domain, so
//! that a move has to say where Evals gets it. Here is only what makes facts of
//! it. `events.rs` and `pre_delete.rs` read the transcript and follow it.

use crate::store::{Store, observed_sql as sql};

use super::super::{EvalLedger, read_ledger};

macro_rules! read_source {
    ($store:expr, $( $source:ident, )? |$pool:ident, $postgres:ident| $body:expr) => {
        match &$store.backend {
            $crate::store::StorageBackend::Postgres(backend) => {
                let $pool = &backend.pool;
                let $postgres = true;
                $body
            }
            $crate::store::StorageBackend::Sqlite(backend) => {
                let $pool = &backend.pool;
                $(let $pool = { let _ = $pool; &backend.$source()? };)?
                let $postgres = false;
                $body
            }
        }
    };
}

pub(in crate::store) use read_source;

mod account_windows;
mod context;
mod events;
pub(crate) mod pre_delete;
pub(super) mod prices;
mod requests;

pub use context::component_versions;
pub use events::{EventProgress, mark_session_dirty};
pub use requests::{EvalProducer, EvalTimeKey};

#[cfg(test)]
mod boundary_tests;

pub(in crate::store) fn millis(column: &str, postgres: bool) -> String {
    if postgres {
        format!("round(extract(epoch FROM {column}) * 1000)::bigint")
    } else {
        format!("{column}_ms")
    }
}

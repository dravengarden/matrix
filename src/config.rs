//! The configuration framework (`components/config`) with the parts that need
//! other modules of this crate: sockets and databases of the namespace transition,
//! the signed Device report and experiment documents.
pub mod compat;
pub mod device_report;
#[cfg(feature = "full")]
mod experiments_spec;
#[cfg(feature = "full")]
pub use experiments_spec::parse_experiment_spec_document;

pub use crate::matrix_config::*;

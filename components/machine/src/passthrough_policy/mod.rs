//! Static admission and launch comparison for native passthrough (req-ab5308).
//! Callers supply trusted placement and Home state. This module performs no I/O
//! and never receives credentials or the contents of a runtime environment.

mod equivalence;
mod policy;
#[cfg(test)]
mod tests;

pub use equivalence::*;
pub use policy::*;

//! Host-local OTel evidence and bounded, read-only diagnostic queries.
//!
//! Storage and retrieval are ports. Neither admission nor a network connection
//! is a durability receipt. Business events, credentials and agent output are
//! never captured by the tracing bridge.

/// The standalone Code adapter also builds this module without Device config.
pub fn directory_override() -> Option<std::ffi::OsString> {
    std::env::var_os("MATRIX_LOGS_DIR").or_else(|| std::env::var_os("COWBOY_LOGS_DIR"))
}

mod analysis;
mod capture;
pub mod cli;
mod data;
mod reason;
mod source;
#[cfg(feature = "full")]
pub(crate) mod sqlite_metrics;
pub mod storage;
#[cfg(test)]
mod tests;
pub mod wait_cache;

pub(crate) const LOCAL_TRACE_SCOPE: &str = "cowboy.local_trace_scope.v1";

#[cfg(feature = "machine-host")]
pub use capture::append_standalone_failure;
#[cfg(feature = "machine-host")]
pub use capture::provider_usage;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub use capture::runtime_spans;
pub use capture::{Context, Guard, directory, init};
#[cfg(any(feature = "full", feature = "machine-host"))]
pub use capture::{forward_runtime, init_stderr};
pub use data::now_ms;
#[cfg(feature = "full")]
pub use data::{Entry, Metrics, Page, Query};
pub use reason::{agent_stderr, error_reason, failure_reason, text_reason};
#[cfg(feature = "full")]
pub use source::{Backend, Operation, Source, load_sources};
#[cfg(feature = "full")]
pub use storage::SqliteStore;

/// The existing JSONL writer and the indexed OTel store accept the same already
/// sanitized telemetry records. Remote delivery retains its independent queue.
#[cfg(feature = "full")]
pub trait EvidenceSink: Send {
    fn write(&mut self, records: &str, now_ms: i64) -> anyhow::Result<()>;
    fn maintain(&mut self, now_ms: i64) -> anyhow::Result<()>;
}

#[cfg(feature = "full")]
impl<T: EvidenceSink + ?Sized> EvidenceSink for Box<T> {
    fn write(&mut self, records: &str, now: i64) -> anyhow::Result<()> {
        (**self).write(records, now)
    }
    fn maintain(&mut self, now: i64) -> anyhow::Result<()> {
        (**self).maintain(now)
    }
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum LocalBackend {
    Sqlite,
    Jsonl,
    Both,
}

#[cfg(feature = "full")]
pub struct Fanout(pub Vec<Box<dyn EvidenceSink>>);
#[cfg(feature = "full")]
impl EvidenceSink for Fanout {
    fn write(&mut self, records: &str, now: i64) -> anyhow::Result<()> {
        let mut failure = None;
        for sink in &mut self.0 {
            if let Err(e) = sink.write(records, now) {
                failure = Some(e);
            }
        }
        failure.map_or(Ok(()), Err)
    }
    fn maintain(&mut self, now: i64) -> anyhow::Result<()> {
        let mut failure = None;
        for sink in &mut self.0 {
            if let Err(e) = sink.maintain(now) {
                failure = Some(e);
            }
        }
        failure.map_or(Ok(()), Err)
    }
}

//! Copies the conversations of the old server into an archive by reading what
//! its own clients read. It goes away together with the old server.
mod compare;
mod credential;
mod export;
mod files;
mod old;

pub use compare::{Report, Served, compare};
pub use credential::Credential;
pub use export::{Options, Outcome, export};
pub use old::Old;

/// The run ended early and can go on later. Nothing is lost.
#[derive(Debug)]
pub struct Stop(pub String);

impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Stop {}

fn stop<T>(reason: impl Into<String>) -> anyhow::Result<T> {
    Err(Stop(reason.into()).into())
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_millis() as u64)
}

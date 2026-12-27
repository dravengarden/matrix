//! Copies the conversations of the old server into an archive by reading what
//! its own clients read. It goes away together with the old server.
mod compare;
mod credential;
mod export;
mod files;
mod old;
mod refusals;

pub use compare::{Report, Served, compare};
pub use credential::Credential;
pub use export::{Options, Outcome, TRY_GAP, Texts, export};
pub use old::Old;
pub use refusals::MOST_REFUSED;

/// The run ended early and can go on later. Nothing is lost.
#[derive(Debug)]
pub struct Stop(pub String);

impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Stop {}

/// The server refused one thing, and maybe nothing else. Ends the run like
/// [`Stop`] unless the export can show that it is only this one.
#[derive(Debug)]
struct Refused(u16);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the server refused with {}", self.0)
    }
}
impl std::error::Error for Refused {}

/// The run ended early for a reason that can pass.
pub fn resumable(error: &anyhow::Error) -> bool {
    error.is::<Stop>() || error.is::<Refused>()
}

/// The parser's own message could quote a conversation, and errors are logged.
fn readable<T>(parsed: serde_json::Result<T>, what: &str) -> anyhow::Result<T> {
    parsed.map_err(|_| anyhow::anyhow!("the server's {what} has an unknown form"))
}

fn stop<T>(reason: impl Into<String>) -> anyhow::Result<T> {
    Err(Stop(reason.into()).into())
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_millis() as u64)
}

//! Read programs of agents, in the sandbox of `program-runner`. They need no
//! checkout and see no file. Only the Machine may ask, as for checks.
use anyhow::{Result, anyhow, ensure};
use program_runner::runs;
use serde::Deserialize;
use serde_json::Value;
use std::os::unix::net::UnixStream;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Step {
    Start {
        source: String,
        typescript: bool,
        timeout_ms: u64,
        sdk: String,
    },
    Poll {
        run: String,
    },
    Reply {
        run: String,
        call: u64,
        reply: Value,
    },
    Cancel {
        run: String,
    },
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Program { session: String, step: Step },
}

pub(crate) fn requested(line: &str) -> Option<(String, Step)> {
    let Request::Program { session, step } = serde_json::from_str(line).ok()?;
    Some((session, step))
}

pub(crate) fn handle(stream: &UnixStream, session: &str, step: Step) -> Result<Value> {
    // A local process with the same uid is not the Machine.
    let peer = rustix::net::sockopt::socket_peercred(stream)?;
    ensure!(
        Some(peer.pid) == rustix::process::getppid()
            && session.starts_with("n-")
            && session.len() > 2,
        "resident required"
    );
    match step {
        Step::Start {
            source,
            typescript,
            timeout_ms,
            sdk,
        } => runs::start(session, source, typescript, timeout_ms, sdk),
        Step::Poll { run } => runs::poll(session, &run),
        Step::Reply { run, call, reply } => runs::reply(session, &run, call, reply),
        Step::Cancel { run } => runs::cancel(session, &run),
    }
    .map_err(|error| anyhow!(error))
}

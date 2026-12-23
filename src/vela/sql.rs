//! Reads the store of Vela with `vela sql`, which takes no lock on it.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _};
use tokio::process::Command;
use tokio::sync::Semaphore;
use tokio::time::Instant;

const MAX_ROWS: usize = 100_000;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_ERROR: usize = 4 * 1024;
const MAX_MEMORY: usize = 512 * 1024 * 1024;
const MAX_THREADS: usize = 4;
/// Processes at the same time, for all users of the store.
const MAX_PROCESSES: usize = 3;
const MAX_LITERAL: usize = 256;
/// For the command to say itself that its time was up.
const GRACE: Duration = Duration::from_millis(250);

/// Clones share the limit on processes.
#[derive(Clone, Debug)]
pub struct Reader {
    program: PathBuf,
    data_dir: PathBuf,
    processes: Arc<Semaphore>,
}

/// How much of the answer is there. Without `Complete` no count is right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coverage {
    Complete,
    /// Only the limit on rows or bytes cut it.
    Truncated,
    OutOfTime,
    /// Vela skipped records.
    Partial,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Rows<T> {
    pub rows: Vec<T>,
    pub coverage: Coverage,
}

impl<T> Rows<T> {
    #[must_use]
    pub fn complete(&self) -> bool {
        self.coverage == Coverage::Complete
    }
}

/// There is no answer at all.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    OutOfTime,
    Unavailable(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OutOfTime => f.write_str("vela took too long"),
            Self::Unavailable(reason) => write!(f, "vela gave no answer: {reason}"),
        }
    }
}

impl std::error::Error for Error {}

/// What `vela stats` says of the stream of one service.
#[derive(Clone, Debug, Deserialize)]
pub struct StreamStats {
    pub policy: StreamPolicy,
    pub health: StreamHealth,
}

#[derive(Clone, Debug, Deserialize)]
pub struct StreamPolicy {
    pub retain_seconds: u64,
    pub rotate_seconds: u64,
    pub segment_bytes: u64,
    pub max_bytes: u64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct StreamHealth {
    pub hot_bytes: u64,
    pub cold_bytes: u64,
    pub segment_count: u64,
}

struct Output {
    status: std::process::ExitStatus,
    stdout: Vec<u8>,
}

impl Reader {
    #[must_use]
    pub fn new(program: PathBuf, data_dir: PathBuf) -> Self {
        Self {
            program,
            data_dir,
            processes: Arc::new(Semaphore::new(MAX_PROCESSES)),
        }
    }

    #[must_use]
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// Runs one `SELECT` in at most `wall`, and gives each row as an object. A
    /// computed column needs a name (`AS`), and [`quote`] is the only way for
    /// a value into the statement.
    pub async fn query<T>(&self, sql: &str, wall: Duration) -> Result<Rows<T>, Error>
    where
        T: DeserializeOwned + Send + 'static,
    {
        self.read(sql, wall, true).await
    }

    /// Like [`Self::query`], with the columns of a row by position.
    pub async fn query_arrays(&self, sql: &str, wall: Duration) -> Result<Rows<Vec<Value>>, Error> {
        self.read(sql, wall, false).await
    }

    async fn read<T>(&self, sql: &str, wall: Duration, objects: bool) -> Result<Rows<T>, Error>
    where
        T: DeserializeOwned + Send + 'static,
    {
        let output = self
            .run(sql, wall, |command, left| {
                // The statement has names of owners and is not for the process list.
                command.args(["sql", "--data-dir"]).arg(&self.data_dir);
                command.args(["--file", "-", "--json"]);
                if objects {
                    command.arg("--objects");
                }
                command.args(["--limit", &MAX_ROWS.to_string()]);
                command.args(["--max-bytes", &MAX_BYTES.to_string()]);
                command.args(["--max-memory-bytes", &MAX_MEMORY.to_string()]);
                command.args(["--max-threads", &MAX_THREADS.to_string()]);
                let own = left.saturating_sub(GRACE).as_millis().max(1);
                command.args(["--max-wall-ms", &own.to_string()]);
            })
            .await?;
        // Up to some megabytes, so not on the threads that serve requests.
        tokio::task::spawn_blocking(move || interpret(output.status.code(), &output.stdout))
            .await
            .map_err(|error| Error::Unavailable(error.to_string()))?
    }

    pub async fn stats(&self, service: &str, wall: Duration) -> Result<StreamStats, Error> {
        let output = self
            .run("", wall, |command, _| {
                command.args(["stats", "--json", "--dir"]);
                command.arg(self.data_dir.join("logs").join(service));
            })
            .await?;
        if !output.status.success() {
            return Err(Error::Unavailable(output.status.to_string()));
        }
        serde_json::from_slice(&output.stdout)
            .map_err(|error| Error::Unavailable(error.to_string()))
    }

    async fn run(
        &self,
        input: &str,
        wall: Duration,
        arguments: impl FnOnce(&mut Command, Duration),
    ) -> Result<Output, Error> {
        let deadline = Instant::now() + wall;
        let work = async {
            let _permit = self
                .processes
                .acquire()
                .await
                .map_err(|error| Error::Unavailable(error.to_string()))?;
            let mut command = Command::new(&self.program);
            arguments(
                &mut command,
                deadline.saturating_duration_since(Instant::now()),
            );
            finish(command, input)
                .await
                .map_err(|error| Error::Unavailable(error.to_string()))
        };
        tokio::time::timeout_at(deadline, work)
            .await
            .unwrap_or(Err(Error::OutOfTime))
    }
}

/// A value as a string literal of SQL. The dialect has no escapes but `''`. A
/// value that is long or has control characters is not one of ours.
pub fn quote(value: &str) -> Result<String, InvalidValue> {
    if value.len() > MAX_LITERAL || value.chars().any(char::is_control) {
        return Err(InvalidValue);
    }
    Ok(format!("'{}'", value.replace('\'', "''")))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidValue;

impl std::fmt::Display for InvalidValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("invalid value for a query")
    }
}

impl std::error::Error for InvalidValue {}

async fn finish(mut command: Command, input: &str) -> std::io::Result<Output> {
    let mut child = command
        // The settings of Matrix hold secrets that Vela has no use for.
        .env_clear()
        .envs(
            ["PATH", "TMPDIR"]
                .into_iter()
                .filter_map(|name| std::env::var_os(name).map(|value| (name, value))),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let write = async {
        if let Some(mut stdin) = stdin
            && let Err(error) = stdin.write_all(input.as_bytes()).await
        {
            // The status says why it did not want its input.
            tracing::debug!(%error, "vela closed its input");
        }
    };
    let ((), stdout, stderr) = tokio::join!(
        write,
        limited(stdout, 2 * MAX_BYTES),
        limited(stderr, MAX_ERROR)
    );
    let status = child.wait().await?;
    if !matches!(status.code(), Some(0 | 3)) {
        // It can have a part of the statement.
        let message = String::from_utf8_lossy(&stderr.unwrap_or_default()).into_owned();
        tracing::debug!(%status, message, "vela failed");
    }
    Ok(Output {
        status,
        stdout: stdout?,
    })
}

/// All that comes, or an error if that is more than `most`.
async fn limited(pipe: Option<impl AsyncRead + Unpin>, most: usize) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    if let Some(pipe) = pipe {
        pipe.take(most as u64 + 1).read_to_end(&mut bytes).await?;
    }
    if bytes.len() > most {
        return Err(std::io::Error::other("vela sent too long an answer"));
    }
    Ok(bytes)
}

/// The status and the text of the answer have to agree.
fn interpret<T: DeserializeOwned>(code: Option<i32>, stdout: &[u8]) -> Result<Rows<T>, Error> {
    #[derive(Deserialize)]
    struct Envelope<T> {
        coverage: String,
        truncated: bool,
        rows: Vec<T>,
        #[serde(default)]
        reasons: Vec<String>,
    }
    #[derive(Deserialize)]
    struct Refusal {
        reasons: Vec<String>,
    }
    if !matches!(code, Some(0 | 3)) {
        let reasons = serde_json::from_slice::<Refusal>(stdout)
            .map(|refusal| refusal.reasons.join("; "))
            .unwrap_or_default();
        return Err(Error::Unavailable(format!("status {code:?}, {reasons}")));
    }
    let answer: Envelope<T> =
        serde_json::from_slice(stdout).map_err(|error| Error::Unavailable(error.to_string()))?;
    let coverage = match (code, answer.coverage.as_str(), answer.truncated) {
        (Some(0), "complete", false) => Coverage::Complete,
        (Some(3), "complete", true) => Coverage::Truncated,
        _ if answer
            .reasons
            .iter()
            .any(|one| one == "compute_budget_exceeded") =>
        {
            Coverage::OutOfTime
        }
        _ => Coverage::Partial,
    };
    if coverage != Coverage::Complete {
        tracing::warn!(?coverage, reasons = ?answer.reasons, "vela answer is not complete");
    }
    Ok(Rows {
        rows: answer.rows,
        coverage,
    })
}

#[cfg(test)]
#[path = "sql/tests.rs"]
mod tests;

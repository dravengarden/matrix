//! Starting the native executor, inside a view when the session has one.
use super::*;

/// The program that becomes the executor; its arguments follow.
pub(super) fn command(
    contract: &LaunchContract,
    view: Option<&view::Prepared>,
    sandbox: Option<PathBuf>,
    cwd: &Path,
) -> Result<ProcessCommand> {
    let Some(view) = view else {
        return Ok(ProcessCommand::new(&contract.executor.command));
    };
    let mut command = ProcessCommand::new(sandbox.context("this Machine has no sandbox program")?);
    command
        .args(view.arguments(cwd))
        .arg(&contract.executor.command);
    Ok(command)
}

/// What the executor, or the sandbox before it, writes to its error output.
pub(super) struct Diagnostics {
    /// The sandbox's own complaint, the first thing written when it fails.
    sandbox: Arc<Mutex<String>>,
    pub(super) reader: tokio::task::JoinHandle<()>,
}

impl Diagnostics {
    pub(super) fn drain(mut native_errors: tokio::process::ChildStderr) -> Self {
        let sandbox = Arc::new(Mutex::new(String::new()));
        let reported = Arc::clone(&sandbox);
        let reader = tokio::spawn(async move {
            // Native stderr is unstructured and may contain command data. Drain it
            // without blocking the executor, retaining only bounded metadata.
            let mut buffer = [0_u8; 4096];
            let mut bytes = 0_u64;
            let mut interval = tokio::time::interval(Duration::from_secs(5));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    result = native_errors.read(&mut buffer) => match result {
                        Ok(0) | Err(_) => break,
                        Ok(count) => {
                            if bytes == 0
                                && let Some(text) = buffer[..count].strip_prefix(b"bwrap: ")
                            {
                                *reported.lock() = String::from_utf8_lossy(text)
                                    .lines()
                                    .next()
                                    .unwrap_or_default()
                                    .chars()
                                    .take(300)
                                    .collect();
                            }
                            bytes = bytes.saturating_add(count as u64);
                        }
                    },
                    _ = interval.tick(), if bytes > 0 => {
                        report_native_stderr(bytes);
                        bytes = 0;
                    }
                }
            }
            if bytes > 0 {
                report_native_stderr(bytes);
            }
        });
        Self { sandbox, reader }
    }

    /// Say why the sandbox refused, when it did.
    pub(super) async fn explain(&self, error: anyhow::Error) -> anyhow::Error {
        // It reports before it closes the executor's output.
        tokio::time::sleep(Duration::from_millis(50)).await;
        let reason = std::mem::take(&mut *self.sandbox.lock());
        if reason.is_empty() {
            error
        } else {
            error.context(format!("entering the file view: {reason}"))
        }
    }
}

/// Greet the executor and check that it is the admitted one in its place.
pub(super) async fn initialize(
    input: &mut tokio::process::ChildStdin,
    output: &mut BufReader<tokio::process::ChildStdout>,
    contract: &LaunchContract,
    physical_cwd: &Path,
) -> Result<Value> {
    tokio::time::timeout(Duration::from_secs(15), async {
        write_json(
            input,
            &json!({"id": 0, "method": "initialize", "params": {"clientName": CLIENT_NAME}}),
        )
        .await?;
        let reply = read_json(output).await?;
        ensure!(
            reply.get("id") == Some(&json!(0)) && reply.get("error").is_none(),
            "executor initialization refused"
        );
        let mut result = reply
            .get("result")
            .context("executor initialization missing")?
            .clone();
        ensure!(
            result
                .pointer("/environmentInfo/executorVersion")
                .and_then(Value::as_str)
                == Some(contract.executor.version.as_str()),
            "executor protocol version differs"
        );
        let actual_cwd = result
            .pointer("/environmentInfo/cwd")
            .and_then(Value::as_str)
            .and_then(|path| url::Url::parse(path).ok())
            .and_then(|path| path.to_file_path().ok());
        ensure!(
            actual_cwd.as_deref() == Some(physical_cwd),
            "executor working directory differs"
        );
        // A storage move may retain the admitted path as a directory symlink.
        // Verify the native physical cwd, then keep the binding's logical path
        // on the wire for existing Provider identities. Host::current_workspace
        // still fences changes to the directory reached through that alias.
        *result
            .pointer_mut("/environmentInfo/cwd")
            .context("executor cwd missing")? = json!(
            url::Url::from_file_path(&contract.binding.workspace.cwd)
                .map_err(|()| anyhow::anyhow!("invalid execution workspace URL"))?
                .as_str()
        );
        write_json(input, &json!({"method": "initialized", "params": {}})).await?;
        Ok::<_, anyhow::Error>(result)
    })
    .await
    .map_err(anyhow::Error::from)
    .flatten()
}

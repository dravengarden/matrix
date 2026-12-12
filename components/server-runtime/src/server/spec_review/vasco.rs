//! Only the pinned pure Vasco entrypoint sees the pre-read bundle. No session
//! cwd, environment, script import or Git command crosses this boundary.

use super::model::{Bundle, Evaluation};
use parking_lot::Mutex;
use serde::Deserialize;
use sha2::{Digest as _, Sha256};
use std::{collections::VecDeque, path::PathBuf, process::Stdio, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    process::Command,
    sync::{OnceCell, Semaphore},
};

const CACHE_ENTRIES: usize = 32;
const CACHE_BYTES: usize = 64 * 1024 * 1024;
const MAX_JSON_BYTES: usize = 32 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(15);

pub(in crate::server) struct Vasco {
    runtime: Option<Runtime>,
    version: OnceCell<String>,
    cache: Mutex<VecDeque<CacheEntry>>,
    admission: Semaphore,
}

#[derive(PartialEq, Eq)]
struct CacheKey {
    session: String,
    content_bundle_hash: String,
}

struct CacheEntry {
    key: CacheKey,
    evaluation: Arc<Evaluation>,
    // A conservative charge uses the complete evaluator output, including
    // file text discarded by the typed projection.
    bytes: usize,
}

impl Vasco {
    pub fn discover() -> Self {
        Self::new(Runtime::discover())
    }

    pub(in crate::server) fn new(runtime: Option<Runtime>) -> Self {
        Self {
            runtime,
            version: OnceCell::new(),
            cache: Mutex::new(VecDeque::new()),
            admission: Semaphore::new(1),
        }
    }

    pub async fn version(&self) -> Result<&str, &'static str> {
        self.version
            .get_or_try_init(|| async {
                let runtime = self.runtime.as_ref().ok_or("Vasco is not installed")?;
                let json = runtime
                    .run(&["version", "--format=json"], &[], false)
                    .await?;
                let version: Version = serde_json::from_slice(&json)
                    .map_err(|_| "Vasco version response is unavailable")?;
                // The Controller runs the host's `vasco` from PATH, whose revision follows
                // the host configuration rather than Matrix's flake pin. Accept the
                // pre-unversioned `spec-v1` name until every host runs current Vasco.
                if !version
                    .features
                    .iter()
                    .any(|feature| matches!(feature.as_str(), "spec" | "spec-v1"))
                {
                    return Err("Vasco does not advertise the spec feature");
                }
                Ok(version.version)
            })
            .await
            .map(String::as_str)
    }

    pub async fn evaluate(
        &self,
        session: &str,
        head: Option<&str>,
        bundle: &Bundle,
    ) -> Result<Arc<Evaluation>, &'static str> {
        self.version().await?;
        let json = serde_json::to_vec(bundle).map_err(|_| "Spec bundle cannot be encoded")?;
        if json.len() > MAX_JSON_BYTES {
            return Err("Spec bundle exceeds the evaluation byte cap");
        }
        let key = CacheKey {
            session: session.to_owned(),
            content_bundle_hash: bundle_hash(head, &json),
        };
        if let Some(hit) = self.lookup(&key) {
            return Ok(hit);
        }
        let _permit = self
            .admission
            .acquire()
            .await
            .map_err(|_| "Vasco evaluator unavailable")?;
        // Coalesce a poll and file opened concurrently for the same snapshot.
        if let Some(hit) = self.lookup(&key) {
            return Ok(hit);
        }
        let runtime = self.runtime.as_ref().ok_or("Vasco is not installed")?;
        let bytes = runtime
            .run(&["spec", "eval-bundle", "--stdin"], &json, true)
            .await?;
        let evaluation = Arc::new(
            serde_json::from_slice::<Evaluation>(&bytes)
                .map_err(|_| "Vasco spec bundle response is unavailable")?,
        );
        let mut cache = self.cache.lock();
        cache.push_back(CacheEntry {
            key,
            evaluation: Arc::clone(&evaluation),
            bytes: bytes.len(),
        });
        while cache.len() > CACHE_ENTRIES
            || cache.iter().map(|entry| entry.bytes).sum::<usize>() > CACHE_BYTES
        {
            cache.pop_front();
        }
        Ok(evaluation)
    }

    fn lookup(&self, key: &CacheKey) -> Option<Arc<Evaluation>> {
        let mut cache = self.cache.lock();
        let index = cache.iter().position(|entry| &entry.key == key)?;
        let entry = cache.remove(index)?;
        let hit = Arc::clone(&entry.evaluation);
        cache.push_back(entry);
        Some(hit)
    }
}

/// Identity of the exact, deterministically ordered pure evaluator input and
/// its HEAD observation. This is *not* Vasco's canonical approval digest.
pub(in crate::server) fn bundle_hash(head: Option<&str>, json: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(b"matrix-spec-bundle-v1\0");
    hash.update(head.unwrap_or_default().as_bytes());
    hash.update(b"\0");
    hash.update(json);
    format!("{:x}", hash.finalize())
}

#[derive(Deserialize)]
struct Version {
    version: String,
    #[serde(default)]
    features: Vec<String>,
}

pub(in crate::server) struct Runtime {
    program: PathBuf,
    script: Option<PathBuf>,
    cwd: PathBuf,
}

impl Runtime {
    fn discover() -> Option<Self> {
        let executable = std::env::current_exe().ok()?;
        let bin = executable.parent()?;
        // current_exe follows the Controller release's symlink. If the
        // aggregate release owns libexec, recover that package through the
        // original absolute argv[0], only if it names this same executable.
        let invoked_bin = std::env::args_os()
            .next()
            .map(PathBuf::from)
            .filter(|path| {
                path.is_absolute() && path.canonicalize().ok().as_ref() == Some(&executable)
            })
            .and_then(|path| path.parent()?.canonicalize().ok());
        for dir in std::iter::once(bin).chain(invoked_bin.as_deref()) {
            if let Some(runtime) = Self::script_from(
                dir.join("cowboy-plugin-js"),
                dir.join("../libexec/vasco.js"),
            ) {
                return Some(runtime);
            }
        }
        // The pinned development shell exposes vasco's launcher on PATH.
        // Use its packaged script directly where present, so the Bun options
        // are identical to the deployed launch (not arguments to Vasco).
        let vasco = absolute_program("vasco")?;
        let script = vasco.parent()?.join("../share/vasco/vasco.js");
        if script.is_file() {
            let bun = absolute_program("bun")?;
            return Self::script_from(bun, script);
        }
        // A standalone native Vasco binary needs no Bun options; it still
        // runs with a closed environment and its own package directory.
        Some(Self {
            cwd: vasco.parent()?.to_path_buf(),
            program: vasco,
            script: None,
        })
    }

    pub(in crate::server) fn script_from(program: PathBuf, script: PathBuf) -> Option<Self> {
        let program = program.canonicalize().ok().filter(|path| path.is_file())?;
        let script = script.canonicalize().ok().filter(|path| path.is_file())?;
        Some(Self {
            cwd: script.parent()?.to_path_buf(),
            program,
            script: Some(script),
        })
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(&self.program);
        command.current_dir(&self.cwd).env_clear();
        if let Some(script) = &self.script {
            command
                .args([
                    "run",
                    "--no-install",
                    "--no-env-file",
                    "--no-macros",
                    "--no-addons",
                ])
                .arg(script);
        }
        command.args(args);
        command
    }

    async fn run(
        &self,
        args: &[&str],
        input: &[u8],
        allow_diagnostics: bool,
    ) -> Result<Vec<u8>, &'static str> {
        let mut child = self
            .command(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| "Vasco evaluator could not start")?;
        let mut stdin = child.stdin.take().ok_or("Vasco stdin unavailable")?;
        let stdout = child.stdout.take().ok_or("Vasco stdout unavailable")?;
        let collect = async {
            let write = async move {
                stdin
                    .write_all(input)
                    .await
                    .map_err(|_| "Vasco stdin failed")?;
                stdin.shutdown().await.map_err(|_| "Vasco stdin failed")
            };
            let read = async move {
                let mut bytes = Vec::new();
                stdout
                    .take((MAX_JSON_BYTES + 1) as u64)
                    .read_to_end(&mut bytes)
                    .await
                    .map_err(|_| "Vasco stdout failed")?;
                if bytes.len() > MAX_JSON_BYTES {
                    return Err("Vasco response exceeds the byte cap");
                }
                Ok(bytes)
            };
            let wait = async { child.wait().await.map_err(|_| "Vasco evaluator failed") };
            let (_, bytes, status) = tokio::try_join!(write, read, wait)?;
            // eval-bundle exits 1 on validation diagnostics, but deliberately
            // still supplies a typed index. Other failures are not evaluations.
            if !status.success() && !(allow_diagnostics && status.code() == Some(1)) {
                return Err("Vasco evaluator failed");
            }
            Ok(bytes)
        };
        tokio::time::timeout(TIMEOUT, collect)
            .await
            .map_err(|_| "Vasco evaluator timed out")?
    }
}

fn absolute_program(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find_map(|path| path.canonicalize().ok().filter(|path| path.is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn version_requires_the_spec_feature() {
        let bun = absolute_program("bun").expect("pinned Bun must be available");
        let temp = tempfile::tempdir().unwrap();
        let script = temp.path().join("vasco.js");
        let unsupported = Err("Vasco does not advertise the spec feature");
        for (json, expected) in [
            (
                r#"{"version":"1.0.0","features":["dsl","spec"]}"#,
                Ok("1.0.0"),
            ),
            (
                r#"{"version":"1.0.0","api_version":3,"features":["dsl-v1","spec-v1"]}"#,
                Ok("1.0.0"),
            ),
            (r#"{"version":"1.0.0","features":["spec-v2"]}"#, unsupported),
            (r#"{"version":"1.0.0","features":["dsl"]}"#, unsupported),
            (r#"{"version":"1.0.0"}"#, unsupported),
        ] {
            std::fs::write(
                &script,
                format!(
                    "if (process.argv.slice(2).join(' ') !== 'version --format=json') process.exit(99);\nconsole.log(JSON.stringify({json}));"
                ),
            )
            .unwrap();
            let runtime = Runtime::script_from(bun.clone(), script.clone()).unwrap();
            let vasco = Vasco::new(Some(runtime));
            assert_eq!(vasco.version().await, expected, "{json}");
        }
    }
}

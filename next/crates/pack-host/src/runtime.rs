//! Isolate config and inherited listener adapted from bluegreen_pool/live.rs
//! at 68e580ad7ad79c634f211474a3e522253b27a265. Only the host writes config.
use crate::{Limits, Pack, Sample, check_input, contract, wire};
use actor_contract::{EffectClass, Proposal};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::{
    fs,
    os::{
        fd::OwnedFd,
        unix::{fs::PermissionsExt, net::UnixListener},
    },
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tempfile::TempDir;
use tokio::{
    io::AsyncWriteExt,
    net::UnixStream,
    process::{Child, Command},
    time::timeout,
};

pub(crate) const MAX_BUNDLE: usize = 16 << 20;
const MAX_REPLAY: usize = 32;
const PREPARE: Duration = Duration::from_secs(15);

pub struct Runtime {
    workerd: PathBuf,
    setpriv: PathBuf,
    bash: PathBuf,
    targets: BTreeSet<String>,
    rights: BTreeMap<String, EffectClass>,
}

fn tool(name: &str) -> Result<PathBuf> {
    let paths = std::env::var_os("PATH").context("PATH missing")?;
    let path = std::env::split_paths(&paths)
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
        .with_context(|| format!("missing {name}"))?;
    Ok(path.canonicalize()?)
}

fn command(path: &Path) -> Command {
    let mut cmd = Command::new(path);
    cmd.env_clear()
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

impl Runtime {
    /// Check the pinned runtime before loading any Pack.
    pub async fn pinned() -> Result<Self> {
        let workerd = tool("workerd")?;
        let version = "workerd 2026-12-17";
        let result = timeout(
            Duration::from_secs(3),
            command(&workerd)
                .arg("--version")
                .stdout(Stdio::piped())
                .output(),
        )
        .await??;
        ensure!(
            result.status.success()
                && std::str::from_utf8(&result.stdout)?.lines().next() == Some(version),
            "expected {version}"
        );
        Ok(Self {
            workerd,
            setpriv: tool("setpriv")?,
            bash: tool("bash")?,
            targets: BTreeSet::new(),
            rights: BTreeMap::new(),
        })
    }

    /// Native grants apply unchanged to every candidate and rollback.
    #[must_use]
    pub fn with_rights(mut self, rights: BTreeMap<String, EffectClass>) -> Self {
        self.rights = rights;
        self
    }

    /// Native message destinations, separate from effect kinds.
    #[must_use]
    pub fn with_targets(mut self, targets: BTreeSet<String>) -> Self {
        self.targets = targets;
        self
    }

    pub(crate) fn restrict(&mut self, requested: &[String]) -> Result<()> {
        let mut effects = BTreeMap::new();
        let mut targets = BTreeSet::new();
        for right in requested {
            if let Some(actor) = right.strip_prefix("message:") {
                ensure!(self.targets.contains(actor), "ungranted right {right}");
                targets.insert(actor.to_owned());
            } else {
                let class = self
                    .rights
                    .remove(right)
                    .with_context(|| format!("ungranted right {right}"))?;
                effects.insert(right.clone(), class);
            }
        }
        self.rights = effects;
        self.targets = targets;
        Ok(())
    }

    fn decode(&self, bytes: &[u8]) -> Result<Proposal> {
        let answer = contract::proposal(bytes)?;
        for (i, message) in answer.messages.iter().enumerate() {
            ensure!(
                self.targets.contains(&message.actor),
                "Proposal.messages[{i}].actor: no grant for {}",
                message.actor
            );
        }
        for (i, effect) in answer.effects.iter().enumerate() {
            ensure!(
                self.rights.get(&effect.kind) == Some(&effect.class),
                "Proposal.effects[{i}].kind: no grant for {} with class {:?}",
                effect.kind,
                effect.class
            );
        }
        Ok(answer)
    }

    pub(crate) fn answer(&self, bytes: Vec<u8>) -> Result<Proposal> {
        self.decode(&bytes).map_err(|reason| {
            crate::Rejected {
                answer: bytes,
                reason,
            }
            .into()
        })
    }

    pub(crate) async fn prepare(
        &self,
        pack: &Pack,
        samples: &[Sample],
        limits: Limits,
    ) -> Result<Isolate> {
        ensure!(
            (1..=MAX_REPLAY).contains(&samples.len()),
            "expected 1..={MAX_REPLAY} replay cases"
        );
        timeout(PREPARE, async {
            let mut isolate = self.spawn(pack, limits.memory_mb).await?;
            let health = timeout(limits.deadline, isolate.exchange("/healthz", b"", 2))
                .await
                .context("health timeout")??;
            ensure!(health == b"ok", "unhealthy Pack");
            for sample in samples {
                check_input(&sample.input)?;
                ensure!(
                    sample.answer.len() <= limits.bytes,
                    "oversized recorded answer"
                );
                self.decode(&sample.answer)?;
                let actual = timeout(
                    limits.deadline,
                    isolate.exchange("/transition", &sample.input, limits.bytes),
                )
                .await
                .context("replay timeout")??;
                let matches = actual == sample.answer;
                self.answer(actual)?;
                ensure!(matches, "replay mismatch");
            }
            Ok(isolate)
        })
        .await
        .context("Pack preparation timeout")?
    }

    async fn spawn(&self, pack: &Pack, memory: u32) -> Result<Isolate> {
        let dir = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()?;
        let path = dir.path();
        let (entry, config) = files(pack, path, memory)?;
        fs::write(path.join("main.js"), entry)?;
        fs::write(path.join("isolate.capnp"), config)?;
        fs::write(path.join("pack.js"), &pack.source)?;
        let listener = UnixListener::bind(path.join("isolate.sock"))?;
        // Arm Linux parent death before checking the parent. The check
        // closes the fork-to-setpriv race. Exec preserves the PID and fd.
        let child = command(&self.setpriv)
            .args(["--pdeathsig", "KILL", "--"])
            .arg(&self.bash)
            .args([
                "-c",
                r#"[[ $PPID == "$1" ]] && shift && exec -c "$@""#,
                "pack",
            ])
            .arg(std::process::id().to_string())
            .arg(&self.workerd)
            .current_dir(path)
            .args(["serve", "--socket-fd=http=0", "isolate.capnp"])
            .stdin(Stdio::from(OwnedFd::from(listener)))
            .spawn()?;
        Ok(Isolate { child, dir })
    }
}

fn files(pack: &Pack, path: &Path, memory: u32) -> Result<(String, String)> {
    ensure!(pack.modules.len() <= 32, "too many modules");
    let mut remaining = MAX_BUNDLE
        .checked_sub(pack.source.len())
        .context("oversized source")?;
    let mut modules = String::new();
    let mut imports = String::new();
    let mut entries = String::new();
    for (i, (digest, bytes)) in pack.modules.iter().enumerate() {
        remaining = remaining
            .checked_sub(bytes.len())
            .context("oversized bundle")?;
        ensure!(
            *digest == format!("{:x}", Sha256::digest(bytes)),
            "Wasm digest mismatch"
        );
        let name = format!("{digest}.wasm");
        fs::write(path.join(&name), bytes)?;
        modules.push_str(&format!(r#", (name = "{name}", wasm = embed "{name}")"#));
        imports.push_str(&format!("import m{i} from './{name}';\n"));
        entries.push_str(&format!("['{digest}',m{i}],"));
    }
    let entry = format!(
        r#"{imports}
import * as pack from './pack.js';
export default {{
  async fetch(request) {{
    if (new URL(request.url).pathname === '/healthz') {{
      const ok = typeof pack.turn === 'function' &&
        (pack.health === undefined || pack.health() === true);
      return new Response(ok ? 'ok' : 'no');
    }}
    try {{
      const answer = pack.turn(await request.json(), new Map([{entries}]));
      return new Response(JSON.stringify(answer));
    }} catch (error) {{
      return new Response(String(error).slice(0, 1024), {{status: 422}});
    }}
  }}
}};"#
    );
    let config = format!(
        r#"using Workerd = import "/workerd/workerd.capnp";
const config :Workerd.Config = (
  services = [
    (name = "pack", worker = (
      modules = [(name = "main.js", esModule = embed "main.js"),
                 (name = "pack.js", esModule = embed "pack.js"){modules}],
      compatibilityDate = "2026-10-01",
      limits = (memoryMb = {memory}),
      globalOutbound = "none",
    )),
    (name = "none", network = (allow = [])),
  ],
  sockets = [(name = "http", http = (), service = "pack")],
);"#
    );
    Ok((entry, config))
}

pub(crate) struct Isolate {
    child: Child,
    dir: TempDir,
}

impl Isolate {
    pub async fn exchange(&mut self, path: &str, body: &[u8], limit: usize) -> Result<Vec<u8>> {
        Self::send(self.connect().await?, path, body, limit).await
    }

    pub async fn connect(&mut self) -> Result<UnixStream> {
        ensure!(self.child.try_wait()?.is_none(), "Pack exited");
        Ok(UnixStream::connect(self.dir.path().join("isolate.sock")).await?)
    }

    pub async fn send(
        mut stream: UnixStream,
        path: &str,
        body: &[u8],
        limit: usize,
    ) -> Result<Vec<u8>> {
        let verb = if body.is_empty() { "GET" } else { "POST" };
        let header = format!(
            "{verb} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(header.as_bytes()).await?;
        stream.write_all(body).await?;
        wire::response(stream, limit).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cause, Host};

    async fn host() -> Result<Host> {
        let pack=Pack{
            source: r#"export function turn(){return {state:"",log:[],messages:[],timers:[],effects:[]}}"#.into(),
            modules:BTreeMap::new()
        };
        let sample = Sample {
            input:
                br#"{"now_ms":0,"input_id":"a","state":"","input":{"tag":"message","payload":""}}"#
                    .to_vec(),
            answer: br#"{"state":"","log":[],"messages":[],"timers":[],"effects":[]}"#.to_vec(),
        };
        Host::start(Runtime::pinned().await?, Limits::default(), pack, &[sample]).await
    }

    #[tokio::test]
    async fn full_queue_and_failed_replay_leave_live_input_unseen() -> Result<()> {
        let mut h = host().await?;
        let all = h
            .admission
            .acquire_many(h.admission.available_permits() as u32)
            .await?;
        let input = h.samples[0].input.clone();
        let (cause, error) = h.turn(&input).await.unwrap_err();
        assert_eq!(cause, Cause::NotEvaluated);
        assert!(error.to_string().contains("queue full"));
        drop(all);
        h.idle.lock().unwrap().clear();
        h.samples[0].answer = b"{}".to_vec();
        let (cause, error) = h.turn(&input).await.unwrap_err();
        assert_eq!(cause, Cause::NotEvaluated);
        assert!(
            error.is::<crate::Rejected>() || error.to_string().contains("missing field"),
            "{error}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn worker_dies_with_host() -> Result<()> {
        let pid_file = Path::new("worker.pid");
        if std::env::var_os("PACK_HOST_TEST_CHILD").is_some() {
            let h = host().await?;
            let pid = h.idle.lock().unwrap()[0].child.id().unwrap();
            fs::write(pid_file, pid.to_string())?;
            std::future::pending::<()>().await;
        }
        let dir = tempfile::tempdir()?;
        let mut parent = Command::new(std::env::current_exe()?)
            .args(["--exact", "runtime::tests::worker_dies_with_host"])
            .current_dir(dir.path())
            .env("TMPDIR", dir.path())
            .env("PACK_HOST_TEST_CHILD", "1")
            .kill_on_drop(true)
            .spawn()?;
        let pid = timeout(Duration::from_secs(10), async {
            loop {
                ensure!(parent.try_wait()?.is_none(), "host exited early");
                if let Ok(text) = fs::read_to_string(dir.path().join(pid_file))
                    && let Ok(id) = text.parse::<u32>()
                {
                    return Ok::<_, anyhow::Error>(id);
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await??;
        let state = || {
            fs::read_to_string(format!("/proc/{pid}/stat"))
                .ok()
                .is_some_and(|s| !s.contains(") Z "))
        };
        assert!(state());
        parent.kill().await?;
        timeout(Duration::from_secs(2), async {
            while state() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .context("orphaned workerd")?;
        Ok(())
    }
}

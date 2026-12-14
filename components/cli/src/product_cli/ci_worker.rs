//! Pull one durable reservation at a time. Only the operator-configured
//! canonical source supplies code. The Controller never sends shell text.
use super::{Client, ConnectArgs};
use anyhow::{Context, Result, ensure};
use clap::Args;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    process::Command,
    time::{Instant, sleep, timeout, timeout_at},
};

#[derive(Args)]
pub struct WorkerArgs {
    #[command(flatten)]
    connect: ConnectArgs,
    #[arg(long)]
    host: String,
    #[arg(long)]
    worker_id: String,
    #[arg(long, default_value = "x86_64-linux")]
    arch: String,
    #[arg(long)]
    capability: Vec<String>,
    #[arg(long,default_value_t=2,value_parser=clap::value_parser!(u32).range(1..))]
    max_nix_jobs: u32,
    #[arg(long,default_value_t=4,value_parser=clap::value_parser!(u32).range(1..))]
    max_nix_cores: u32,
    #[arg(long)]
    canonical_root: PathBuf,
    #[arg(long)]
    peer_git_base: Option<String>,
    #[arg(long)]
    sandbox_root: PathBuf,
    #[arg(long, default_value = "argus")]
    argus_bin: PathBuf,
    #[arg(long,default_value_t=5,value_parser=clap::value_parser!(u64).range(1..))]
    poll_secs: u64,
    #[arg(long)]
    once: bool,
}

#[derive(Debug, Serialize)]
struct ArgusTelemetry {
    cpu_free_ratio: f64,
    mem_available_gib: f64,
    io_psi_avg10: f64,
    interactive_p99_ms: Option<f64>,
    observed_at_ms: i64,
}

fn parse_argus_status(json: &Value) -> Result<ArgusTelemetry> {
    ensure!(json["agent_running"] == true, "Argus agent stopped");
    let latest = &json["latest"];
    let ratio = |key: &str| {
        latest[key]
            .as_f64()
            .filter(|n| (0.0..=1.0).contains(n))
            .with_context(|| format!("invalid Argus ratio {key}"))
    };
    let mem = latest["mem.available_bytes"]
        .as_f64()
        .filter(|n| n.is_finite() && *n >= 0.)
        .context("invalid Argus memory")?;
    // The scheduler has a single PSI percentage field. Use Argus's 60s
    // full-stall ratio, or some-stall on hosts without full PSI.
    let psi = if latest.get("psi.io.full_avg60").is_some() {
        ratio("psi.io.full_avg60")?
    } else {
        ratio("psi.io.some_avg60")?
    };
    Ok(ArgusTelemetry {
        cpu_free_ratio: 1. - ratio("cpu.util_ratio")?,
        mem_available_gib: mem / 1073741824.,
        io_psi_avg10: psi * 100.,
        interactive_p99_ms: None,
        observed_at_ms: chrono::Utc::now().timestamp_millis(),
    })
}

async fn sample(bin: &Path) -> Result<ArgusTelemetry> {
    let output = timeout(
        Duration::from_secs(10),
        Command::new(bin).arg("status").kill_on_drop(true).output(),
    )
    .await??;
    ensure!(output.status.success(), "Argus status failed");
    parse_argus_status(&serde_json::from_slice(&output.stdout)?)
}

#[derive(Deserialize)]
struct Lease {
    job: Job,
    nix_cores: u32,
    lease_token: String,
}
#[derive(Deserialize)]
struct Job {
    job_id: String,
    repo: String,
    candidate_oid: String,
}

async fn post(client: &Client, path: &str, body: Value) -> Result<Value> {
    let reply = timeout(
        Duration::from_secs(15),
        client.expect(reqwest::Method::POST, path, Some(&body)),
    )
    .await??;
    Ok(serde_json::from_str(&reply)?)
}

pub async fn run(mut args: WorkerArgs) -> Result<()> {
    if let Some(base) = &args.peer_git_base {
        let url = url::Url::parse(base)?;
        ensure!(
            url.scheme() == "ssh"
                && url.host().is_some()
                && url.query().is_none()
                && url.fragment().is_none(),
            "expected SSH canonical URL"
        );
    }
    fs::create_dir_all(&args.sandbox_root)?;
    args.sandbox_root = args.sandbox_root.canonicalize()?;
    args.canonical_root = std::path::absolute(&args.canonical_root)?;
    let client = Client::new(&args.connect)?;
    post(&client,"/api/ci/workers/register",json!({"registration":{
        "worker_id":args.worker_id,"host_id":args.host,"arch":args.arch,"capabilities":args.capability,
        "max_nix_jobs":args.max_nix_jobs,"max_nix_cores":args.max_nix_cores,"runtime_only":false
    }})).await?;
    loop {
        let result = cycle(&client, &args).await;
        if args.once {
            return result;
        }
        if let Err(err) = result {
            eprintln!(
                "{}",
                json!({"warning":"ci_worker_cycle","error":err.to_string()})
            );
        }
        sleep(Duration::from_secs(args.poll_secs)).await;
    }
}

async fn cycle(client: &Client, args: &WorkerArgs) -> Result<()> {
    let telemetry = match sample(&args.argus_bin).await {
        Ok(t) => t,
        Err(err) => {
            eprintln!(
                "{}",
                json!({"warning":"argus_unavailable","error":err.to_string()})
            );
            return Ok(());
        }
    };
    let started = Instant::now();
    let response = post(
        client,
        "/api/ci/jobs/claim",
        json!({"worker_id":args.worker_id,"telemetry":telemetry}),
    )
    .await?;
    if response["claimed"] == false {
        return Ok(());
    }
    let lease: Lease = serde_json::from_value(response["lease"].clone())?;
    validate(&lease)?;
    let path = format!("/api/ci/jobs/{}", lease.job.job_id);
    let mut body = json!({"worker_id":args.worker_id,"lease_token":lease.lease_token});
    let result = {
        let work = execute(args, &lease);
        tokio::pin!(work);
        let mut since = started;
        loop {
            // Time from request dispatch, not response, to stop conservatively
            // before the Controller's 60s lease even with clocks out of sync.
            tokio::select! {
                result=&mut work=>break result,
                _=tokio::time::sleep_until(since+Duration::from_secs(25))=>{
                    let sent=Instant::now();
                    timeout_at(since+Duration::from_secs(55),post(client,&format!("{path}/renew"),body.clone())).await??;
                    since=sent;
                }
            }
        }
    };
    match &result {
        Ok((passed, digest)) => {
            body["passed"] = json!(passed);
            body["evidence_sha256"] = json!(digest);
            if !passed {
                body["reason_code"] = json!("GateFailed");
            }
        }
        Err(err) => {
            body["passed"] = json!(false);
            body["reason_code"] = json!("SourceUnavailable");
            body["evidence_sha256"] = json!(format!("{:x}", Sha256::digest(err.to_string())));
        }
    }
    post(client, &format!("{path}/complete"), body).await?;
    result.map(|_| ())
}

fn validate(lease: &Lease) -> Result<()> {
    for s in [&lease.job.job_id, &lease.job.repo] {
        ensure!(
            !s.is_empty()
                && s.len() <= 128
                && !matches!(s.as_str(), "." | "..")
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
            "invalid job or repo name"
        );
    }
    let oid = &lease.job.candidate_oid;
    ensure!(
        matches!(oid.len(), 40 | 64) && oid.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid candidate"
    );
    ensure!(lease.nix_cores > 0, "invalid core reservation");
    Ok(())
}

struct Sandbox(PathBuf);
impl Drop for Sandbox {
    fn drop(&mut self) {
        if let Err(err) = fs::remove_dir_all(&self.0) {
            eprintln!(
                "{}",
                json!({"warning":"sandbox_cleanup","error":err.to_string()})
            );
        }
    }
}

#[cfg(unix)]
struct ProcessGroup(rustix::process::Pid);
#[cfg(unix)]
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        let _ = rustix::process::kill_process_group(self.0, rustix::process::Signal::KILL);
    }
}

async fn command(cmd: &mut Command, dir: &Path, log: &File) -> Result<bool> {
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log.try_clone()?)
        .kill_on_drop(true)
        .spawn()?;
    #[cfg(unix)]
    let _group = child
        .id()
        .and_then(|pid| rustix::process::Pid::from_raw(pid as i32))
        .map(ProcessGroup);
    Ok(child.wait().await?.success())
}

async fn checkout(args: &WorkerArgs, job: &Job, dir: &Path, log: &File) -> Result<()> {
    let name = format!("{}.git", job.repo);
    let local = args.canonical_root.join(&name);
    let source = if local.try_exists()? {
        local.to_str().context("invalid canonical path")?.to_owned()
    } else {
        let base = args
            .peer_git_base
            .as_deref()
            .context("canonical repo missing")?;
        format!("{}/{name}", base.trim_end_matches('/'))
    };
    let format = if job.candidate_oid.len() == 64 {
        "--object-format=sha256"
    } else {
        "--object-format=sha1"
    };
    for argv in [
        vec!["init", "-q", format],
        vec!["fetch", "--no-tags", "--", &source, &job.candidate_oid],
        vec!["checkout", "--detach", &job.candidate_oid],
    ] {
        let mut git = Command::new("git");
        git.args(["-c", "safe.directory=*"])
            .args(&argv)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env(
                "GIT_SSH_COMMAND",
                "ssh -o BatchMode=yes -o StrictHostKeyChecking=yes",
            )
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE");
        ensure!(command(&mut git, dir, log).await?, "git {} failed", argv[0]);
    }
    Ok(())
}

fn verification_command(repo: &Path) -> Result<Command> {
    let file = ["justfile", "Justfile", ".justfile", ".Justfile"]
        .into_iter()
        .find(|name| repo.join(name).is_file())
        .context("missing repository justfile")?;
    let mut cmd = if repo.join("flake.nix").is_file() {
        let mut nix = Command::new("nix");
        nix.args(["develop", "--no-write-lock-file", "-c", "just"]);
        nix
    } else {
        Command::new("just")
    };
    cmd.args(["--justfile", file, "verify"]);
    Ok(cmd)
}

async fn execute(args: &WorkerArgs, lease: &Lease) -> Result<(bool, String)> {
    let root = args.sandbox_root.join(format!("job-{}", lease.job.job_id));
    fs::create_dir(&root)?;
    let _sandbox = Sandbox(root.clone());
    let repo = root.join("repo");
    let tmp = root.join("tmp");
    fs::create_dir(&repo)?;
    fs::create_dir(&tmp)?;
    let path = root.join("output.log");
    let log = File::create(&path)?;
    let mut output = File::open(&path)?;
    // Keep the evidence descriptor independent of paths in the checkout.
    #[cfg(unix)]
    fs::remove_file(&path)?;
    checkout(args, &lease.job, &repo, &log).await?;
    let mut verify = verification_command(&repo)?;
    // Host slots are already split by the scheduler, one Nix job per lease.
    let cores = lease.nix_cores.min(args.max_nix_cores);
    verify
        .env_clear()
        .env("PATH", std::env::var_os("PATH").context("missing PATH")?)
        .env("TMPDIR", &tmp)
        .env("HOME", &root)
        .env("NIX_CONFIG", format!("max-jobs = 1\ncores = {cores}\n"));
    for key in ["NIX_SSL_CERT_FILE", "SSL_CERT_FILE"] {
        if let Some(value) = std::env::var_os(key) {
            verify.env(key, value);
        }
    }
    let passed = command(&mut verify, &repo, &log).await?;
    let mut digest = Sha256::new();
    std::io::copy(&mut output, &mut digest)?;
    Ok((passed, format!("{:x}", digest.finalize())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn args() -> WorkerArgs {
        let parsed = crate::cli::Cli::try_parse_from([
            "matrix",
            "ci-worker",
            "--host",
            "hawk",
            "--worker-id",
            "w",
            "--capability",
            "git",
            "--capability",
            "nix",
            "--canonical-root",
            "canonical",
            "--sandbox-root",
            "sandbox",
            "--once",
        ])
        .unwrap();
        let crate::cli::Command::CiWorker(args) = parsed.command else {
            panic!()
        };
        *args
    }
    #[test]
    fn ci_worker_flags() {
        let a = args();
        assert_eq!(a.arch, "x86_64-linux");
        assert_eq!(a.capability, ["git", "nix"]);
        assert_eq!((a.max_nix_jobs, a.max_nix_cores, a.poll_secs), (2, 4, 5));
        assert!(a.once);
        assert_eq!(a.argus_bin, Path::new("argus"));
    }

    #[test]
    fn ci_worker_argus_status() {
        let mut sample = json!({"agent_running":true,"latest":{"cpu.util_ratio":0.226074,"mem.available_bytes":68222038016.0,"psi.io.full_avg60":0.093,"psi.io.some_avg60":0.1072}});
        let t = parse_argus_status(&sample).unwrap();
        assert!((t.cpu_free_ratio - 0.773926).abs() < 1e-8);
        assert!((t.io_psi_avg10 - 9.3).abs() < 1e-8);
        assert!((t.mem_available_gib - 68222038016. / 1073741824.).abs() < 1e-8);
        sample["agent_running"] = json!(false);
        assert!(parse_argus_status(&sample).is_err());
        sample["agent_running"] = json!(true);
        sample["latest"]
            .as_object_mut()
            .unwrap()
            .remove("psi.io.full_avg60");
        assert!((parse_argus_status(&sample).unwrap().io_psi_avg10 - 10.72).abs() < 1e-8);
        sample["latest"]["cpu.util_ratio"] = json!(1.1);
        assert!(parse_argus_status(&sample).is_err());
    }

    #[test]
    fn ci_worker_flake_uses_pinned_just() {
        let tmp = tempfile::tempdir().unwrap();
        for file in ["flake.nix", ".Justfile"] {
            fs::write(tmp.path().join(file), "").unwrap();
        }
        let cmd = verification_command(tmp.path()).unwrap();
        assert_eq!(cmd.as_std().get_program(), "nix");
        assert_eq!(
            cmd.as_std().get_args().collect::<Vec<_>>(),
            [
                "develop",
                "--no-write-lock-file",
                "-c",
                "just",
                "--justfile",
                ".Justfile",
                "verify"
            ]
        );
    }

    #[tokio::test]
    async fn ci_worker_detached_candidate_and_cleanup() {
        let tmp = tempfile::tempdir().unwrap();
        let mut args = args();
        args.canonical_root = tmp.path().into();
        args.sandbox_root = tmp.path().join("sandbox");
        fs::create_dir(&args.sandbox_root).unwrap();
        let git = |argv: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(tmp.path())
                .args([
                    "-c",
                    "user.name=test",
                    "-c",
                    "user.email=test@example.org",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(argv)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "-q"]);
        fs::write(
            tmp.path().join("justfile"),
            r#"verify:
    #!/usr/bin/env bash
    set -eu
    test "$TMPDIR" = "$(dirname "$PWD")/tmp"
    test -d "$TMPDIR"
    test "$NIX_CONFIG" = $'max-jobs = 1\ncores = 2\n'
    if git symbolic-ref -q HEAD; then exit 1; fi
    test ! -f fail
"#,
        )
        .unwrap();
        git(&["add", "justfile"]);
        git(&["commit", "-qm", "pass"]);
        let pass = git(&["rev-parse", "HEAD"]);
        fs::write(tmp.path().join("fail"), "").unwrap();
        git(&["add", "fail"]);
        git(&["commit", "-qam", "fail"]);
        let fail = git(&["rev-parse", "HEAD"]);
        git(&["clone", "--bare", ".", "demo.git"]);
        for (oid, expected) in [(pass, true), (fail, false)] {
            let lease = Lease {
                job: Job {
                    job_id: "j".into(),
                    repo: "demo".into(),
                    candidate_oid: oid,
                },
                nix_cores: 2,
                lease_token: "fixture".into(),
            };
            let (passed, digest) = execute(&args, &lease).await.unwrap();
            assert_eq!(passed, expected);
            assert_eq!(digest.len(), 64);
            assert_eq!(fs::read_dir(&args.sandbox_root).unwrap().count(), 0);
        }
    }
}

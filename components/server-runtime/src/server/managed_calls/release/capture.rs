//! No caller checkout, Git configuration, branch name or working tree.
use super::*;
use std::{process::Stdio, time::Duration};
use tokio::{io::AsyncReadExt, process::Command, sync::Semaphore};

const RULES: [&str; 2] = [
    "actors/upgrade-overview/rules.ts",
    "actors/upgrade-overview/plugins.ts",
];
const LIMIT: usize = 512 * 1024;
static CAPACITY: Semaphore = Semaphore::const_new(2);

async fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let mut child = Command::new("git")
        .current_dir(dir)
        .env_clear()
        .env(
            "PATH",
            std::env::var_os("PATH").context("missing tool path")?,
        )
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env(
            "GIT_ALLOW_PROTOCOL",
            if cfg!(test) { "https:file" } else { "https" },
        )
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "http.followRedirects=false",
        ])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let mut out = vec![];
    child
        .stdout
        .take()
        .context("no git output")?
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut out)
        .await?;
    ensure!(
        out.len() <= LIMIT && child.wait().await?.success(),
        "review input unavailable"
    );
    Ok(out)
}

async fn hash(dir: &Path, spec: &str) -> Result<String> {
    let bytes = git(dir, &["rev-parse", "--verify", spec]).await?;
    let id = std::str::from_utf8(&bytes)?.trim();
    ensure!(oid(id), "unexpected object id");
    Ok(id.to_owned())
}

pub(super) async fn fetch(p: &Policy, commit: &str) -> Result<(String, String)> {
    let _slot = CAPACITY.try_acquire()?;
    tokio::time::timeout(Duration::from_secs(60), capture(p, commit)).await?
}

async fn capture(p: &Policy, commit: &str) -> Result<(String, String)> {
    ensure!(oid(commit) && oid(&p.approved_base), "invalid revision");
    let tmp = tempfile::tempdir_in(ROOT)?;
    from_remote(tmp.path(), p, commit).await
}

pub(super) async fn from_remote(dir: &Path, p: &Policy, commit: &str) -> Result<(String, String)> {
    git(dir, &["init", "--bare", "-q"]).await?;
    git(dir, &["remote", "add", "origin", &p.remote]).await?;
    git(
        dir,
        &[
            "fetch",
            "-q",
            "--no-tags",
            "--filter=blob:none",
            "--no-recurse-submodules",
            "origin",
            "refs/heads/main",
        ],
    )
    .await?;
    ensure!(
        hash(dir, "FETCH_HEAD^{commit}").await? == commit,
        "main changed"
    );
    let base = &p.approved_base;
    git(dir, &["merge-base", "--is-ancestor", base, commit]).await?;
    let tree = hash(dir, &format!("{commit}^{{tree}}")).await?;
    let diff = git(
        dir,
        &[
            "diff-tree",
            "--raw",
            "-r",
            "-z",
            "--no-renames",
            base,
            commit,
        ],
    )
    .await?;
    let mut parts = diff.split(|b| *b == 0).take_while(|part| !part.is_empty());
    while let Some(raw) = parts.next() {
        let path = std::str::from_utf8(parts.next().context("missing changed path")?)?;
        ensure!(
            raw.starts_with(b":100644 100644 ") && raw.ends_with(b" M") && RULES.contains(&path),
            "outside reviewed view"
        );
    }
    let mut files = vec![];
    for path in RULES {
        let mut contents = vec![];
        for rev in [base.as_str(), commit] {
            let object = format!("{rev}:{path}");
            contents.push(String::from_utf8(
                git(dir, &["cat-file", "blob", &object]).await?,
            )?);
        }
        files.push(json!({"path":path,"approved":contents[0],"candidate":contents[1]}));
    }
    let document = json!({"base":base,"commit":commit,"tree":tree,"files":files}).to_string();
    ensure!(
        document.len() <= crate::managed_calls::history::MAX_DOCUMENT_BYTES,
        "review too large"
    );
    Ok((tree, document))
}

pub(super) async fn main_tip(remote: &str) -> Result<String> {
    let dir = tempfile::tempdir()?;
    let out = tokio::time::timeout(
        Duration::from_secs(12),
        git(
            dir.path(),
            &[
                "ls-remote",
                "--exit-code",
                "--refs",
                remote,
                "refs/heads/main",
            ],
        ),
    )
    .await??;
    let text = std::str::from_utf8(&out)?;
    let id = text
        .strip_suffix("\trefs/heads/main\n")
        .context("invalid remote response")?;
    ensure!(oid(id), "invalid remote tip");
    Ok(id.into())
}

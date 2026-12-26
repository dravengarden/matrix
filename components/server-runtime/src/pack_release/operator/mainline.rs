//! Never use a caller's checkout, tracking refs, configuration or credentials.
use super::*;
use std::process::Command;

pub(super) fn check(remote: &str, commit: &str) -> Result<()> {
    ensure!(
        remote.starts_with("https://")
            && !remote.contains(['@', '?', '#'])
            && !remote.contains(char::is_whitespace),
        "expected public HTTPS remote"
    );
    contains(remote, commit, "https")
}

fn contains(remote: &str, commit: &str, protocol: &str) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let git = |args: &[&str]| -> Result<()> {
        let mut cmd = Command::new("timeout");
        cmd.current_dir(dir.path())
            .env_clear()
            .env(
                "PATH",
                std::env::var_os("PATH").context("missing host tools")?,
            )
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ALLOW_PROTOCOL", protocol)
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .args([
                "-k",
                "2",
                "30",
                "git",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "http.followRedirects=false",
            ])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        ensure!(
            cmd.status()?.success(),
            "cannot confirm commit on remote main"
        );
        Ok(())
    };
    git(&["init", "--bare", "--quiet", "--template="])?;
    git(&[
        "fetch",
        "--filter=tree:0",
        "--no-tags",
        "--no-recurse-submodules",
        "--",
        remote,
        "refs/heads/main",
    ])?;
    git(&["merge-base", "--is-ancestor", commit, "FETCH_HEAD^{commit}"])
}

#[test]
fn view_release_checks_fresh_main_without_checkout() -> Result<()> {
    let repo = tempfile::tempdir()?;
    let git = |args: &[&str]| -> Result<String> {
        let output = Command::new("git")
            .current_dir(repo.path())
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgSign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .output()?;
        ensure!(output.status.success(), "fixture git failed");
        Ok(String::from_utf8(output.stdout)?.trim().into())
    };
    git(&["init", "-b", "main"])?;
    git(&["commit", "--allow-empty", "-m", "first"])?;
    let first = git(&["rev-parse", "HEAD"])?;
    git(&["commit", "--allow-empty", "-m", "second"])?;
    let second = git(&["rev-parse", "HEAD"])?;
    let remote = repo.path().to_str().unwrap();
    assert!(check(remote, &first).is_err());
    contains(remote, &first, "file")?;
    contains(remote, &second, "file")?;
    git(&["update-ref", "refs/heads/main", &first])?;
    assert!(contains(remote, &second, "file").is_err());
    git(&["update-ref", "-d", "refs/heads/main"])?;
    assert!(contains(remote, &first, "file").is_err());
    Ok(())
}

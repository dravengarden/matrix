//! An optional Service-wired HTTPS receiver. Never inherit user credentials,
//! prompts, proxy commands, hook paths or global/system Git configuration.
use super::*;
use std::process::Stdio;
use tokio::process::Command;
pub(super) fn destination(value: &str) -> Result<url::Url> {
    let url = url::Url::parse(value).context("invalid portolan destination")?;
    ensure!(
        url.scheme() == "https"
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "invalid portolan destination"
    );
    Ok(url)
}
impl Mirror {
    async fn push_once(&self, remote: &url::Url) -> Result<bool> {
        let Some((first, last, oid)) = self.store.next_portolan_push().await? else {
            return Ok(false);
        };
        ensure!(
            oid.len() == 40 && oid.bytes().all(|c| c.is_ascii_hexdigit()),
            "invalid push revision"
        );
        let repo = self.git.checked_root()?;
        let status = Command::new("git")
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ALLOW_PROTOCOL", "https")
            .current_dir(repo)
            .arg("--git-dir=.")
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.fsync=all",
                "-c",
                "http.followRedirects=false",
                "push",
                "--no-verify",
                "--",
                remote.as_str(),
                &format!("{oid}:refs/heads/main"),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .status()
            .await?;
        ensure!(status.success(), "remote refused portolan push");
        self.store.confirm_portolan_push(first, last, &oid).await?;
        Ok(true)
    }
    pub(super) async fn deliver(self, remote: url::Url, stop: watch::Receiver<bool>) {
        drive(stop, || self.push_once(&remote)).await;
    }
}
pub(super) async fn drive<F: Future<Output = Result<bool>>>(
    mut stop: watch::Receiver<bool>,
    mut attempt: impl FnMut() -> F,
) {
    loop {
        tokio::select! {
        biased;
        _=stop.changed()=>return,
        res=attempt()=>match res{
        Ok(true)=>continue,
        Ok(false)=>{},
        Err(cause)=>tracing::warn!(%cause,"portolan delivery pending"),
        }}
        tokio::select! {_=stop.changed()=>return,_=tokio::time::sleep(Duration::from_secs(30))=>{}}
    }
}

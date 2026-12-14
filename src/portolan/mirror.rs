//! Export scheduling and crash recovery. The DB is authoritative throughout.
mod defaults;
mod git;
pub mod operations;
mod push;
use super::compiler;
use crate::store::{Store, portolan::Revision};
use anyhow::{Context, Result, ensure};
use git::Git;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path, sync::Arc, time::Duration};
use tokio::sync::watch;

fn range_len(rows: &[Revision]) -> usize {
    let first = &rows[0];
    if first.privileged {
        return 1;
    }
    rows.iter()
        .take_while(|r| !r.privileged && r.actor == first.actor)
        .count()
}
fn due(rows: &[Revision]) -> i64 {
    let n = range_len(rows);
    if n < rows.len() || rows[0].privileged {
        return 0;
    }
    rows[0]
        .accepted_ms
        .saturating_add(900_000)
        .min(rows[n - 1].accepted_ms.saturating_add(300_000))
}
fn projection(row: &Revision) -> Result<(String, Vec<u8>)> {
    let doc: serde_json::Value = serde_json::from_str(&row.projection)?;
    let kind = doc["kind"].as_str().context("kind")?;
    let id = doc["id"].as_str().context("id")?;
    let (name, _) = compiler::files::layout(kind).context("unknown layout")?;
    let key = format!("{kind}/{id}/{name}");
    let files = BTreeMap::from([(key.clone(), row.projection.as_bytes().to_vec())]);
    compiler::validate(&files).map_err(|e| anyhow::anyhow!("invalid projection gate {}", e.0))?;
    Ok((key, row.projection.as_bytes().to_vec()))
}
fn extend(tree: &mut BTreeMap<String, String>, range: &[Revision]) -> Result<()> {
    for row in range {
        let (path, _) = projection(row)?;
        let key = format!("{:x}/{path}", Sha256::digest(row.owner_id.as_bytes()));
        tree.insert(key, row.projection.clone());
    }
    Ok(())
}
#[derive(Default)]
struct Cursor {
    tree: BTreeMap<String, String>,
    parent: Option<String>,
    offset: usize,
}
impl Cursor {
    fn verify(&mut self, git: &Git, rows: &[Revision]) -> Result<()> {
        ensure!(
            rows.iter()
                .enumerate()
                .all(|(i, r)| r.revision == i as i64 + 1),
            "journal gap"
        );
        while let Some(Some(hash)) = rows.get(self.offset).map(|r| r.commit_oid.as_deref()) {
            let pending = &rows[self.offset..];
            let n = pending
                .iter()
                .take_while(|r| r.commit_oid.as_deref() == Some(hash))
                .count();
            ensure!(n <= range_len(pending), "actor boundary mismatch");
            extend(&mut self.tree, &pending[..n])?;
            let actual = git.commit(&self.tree, &pending[..n], self.parent.as_deref(), false)?;
            ensure!(actual == hash, "history mismatch");
            self.parent = Some(actual);
            self.offset += n;
        }
        ensure!(
            rows[self.offset..].iter().all(|r| r.commit_oid.is_none()),
            "noncontiguous history"
        );
        Ok(())
    }
    fn publish(
        &mut self,
        git: &Git,
        rows: &[Revision],
        force: bool,
    ) -> Result<Option<(i64, i64, String)>> {
        let pending = &rows[self.offset..];
        let recovering = git.head()? != self.parent || git.locked();
        if pending.is_empty() {
            ensure!(!recovering, "unexpected HEAD or lock");
            return Ok(None);
        }
        let first = pending[0].revision;
        let n = if recovering {
            let end = git.pending_end(first)?.context("missing HEAD")?;
            ensure!(
                end >= first && end <= pending.last().unwrap().revision,
                "invalid range"
            );
            usize::try_from(end - first + 1)?
        } else {
            if !force && due(pending) > chrono::Utc::now().timestamp_millis() {
                return Ok(None);
            }
            range_len(pending)
        };
        ensure!(n <= range_len(pending), "crossed actor boundary");
        let range = &pending[..n];
        extend(&mut self.tree, range)?;
        let next = git.commit(&self.tree, range, self.parent.as_deref(), !recovering)?;
        git.publish(self.parent.as_deref(), &next)?;
        self.parent = Some(next.clone());
        self.offset += n;
        Ok(Some((first, range[n - 1].revision, next)))
    }
}

#[derive(Clone)]
pub struct Mirror {
    git: Arc<Git>,
    store: Store,
}
impl Mirror {
    async fn flush_locked(&self, force: bool) -> Result<Vec<Revision>> {
        let rows = Arc::new(self.store.portolan_history().await?);
        let mut cursor = Cursor::default();
        loop {
            let git = self.git.clone();
            let history = rows.clone();
            let (next, range) = tokio::task::spawn_blocking(move || -> Result<_> {
                // A cancelled async waiter cannot cancel kernel I/O. Serialize
                // the filesystem phase itself across cancellation and drain.
                let _serial = git
                    .serial
                    .lock()
                    .map_err(|cause| anyhow::anyhow!("mirror writer: {cause}"))?;
                if cursor.offset == 0 {
                    cursor.verify(&git, &history)?;
                }
                let range = cursor.publish(&git, &history, force)?;
                Ok((cursor, range))
            })
            .await??;
            cursor = next;
            let Some((first, last, oid)) = range else {
                break;
            };
            self.store.acknowledge_export(first, last, &oid).await?;
        }
        Ok(rows.as_ref().clone())
    }
    /// Materialize only caller-visible, validated files in a new private
    /// directory. No service repository or Git transport state is copied.
    pub async fn worktree(&self, owner: &str) -> Result<(i64, tempfile::TempDir)> {
        let (base, files) = self.checkout(owner).await?;
        let root = tempfile::tempdir()?;
        for (path, bytes) in files {
            let (kind, id, name) = compiler::files::split(&path)?;
            let dir = root.path().join(kind).join(id);
            std::fs::create_dir_all(&dir)?;
            std::fs::write(dir.join(name), bytes)?;
        }
        Ok((base, root))
    }
    pub async fn checkout(&self, owner: &str) -> Result<(i64, compiler::files::Files)> {
        let _barrier = self.store.config_barrier(false).await;
        let rows = self.flush_locked(true).await?;
        let mut files = BTreeMap::new();
        for row in rows.iter().filter(|r| r.owner_id == owner) {
            let (name, data) = projection(row)?;
            files.insert(name, data);
        }
        Ok((rows.len() as i64, files))
    }
    async fn scheduled(&self) -> Result<()> {
        let pending = self.store.portolan_pending().await?;
        if !pending.is_empty() && due(&pending) <= chrono::Utc::now().timestamp_millis() {
            self.tick(false).await?;
        }
        Ok(())
    }
    async fn tick(&self, stop: bool) -> Result<()> {
        let _barrier = self.store.config_barrier(stop).await;
        self.flush_locked(stop).await?;
        Ok(())
    }
    pub async fn start(
        root: &Path,
        remote: Option<&str>,
        store: Store,
        shutdown: watch::Receiver<bool>,
    ) -> Result<(Self, tokio::task::JoinHandle<Result<()>>)> {
        use std::os::unix::fs::MetadataExt;
        let meta = root.symlink_metadata()?;
        ensure!(
            meta.is_dir()
                && meta.mode() & 0o077 == 0
                && meta.uid() == rustix::process::geteuid().as_raw(),
            "private controller mount required"
        );
        let mountinfo = std::fs::read_to_string("/proc/self/mountinfo")?;
        ensure!(
            mountinfo
                .lines()
                .any(|line| line.split_whitespace().nth(4) == root.to_str()
                    && !line.contains(" shared:")
                    && !line.contains(" master:")),
            "dedicated private mount required"
        );
        // The private mount is supplied only to the Controller. Also close
        // same-uid /proc/<pid>/{root,fd} access before opening the directory.
        protect_descriptors()?;
        let mirror = Self {
            git: Arc::new(Git::open(root)?),
            store,
        };
        mirror.tick(false).await?;
        mirror.store.start_capture().await?;
        mirror.tick(false).await?;
        if let Some(remote) = remote {
            tokio::spawn(
                mirror
                    .clone()
                    .deliver(push::destination(remote)?, shutdown.clone()),
            );
        }
        Ok((mirror.clone(), tokio::spawn(mirror.run(shutdown))))
    }
    async fn run(self, mut shutdown: watch::Receiver<bool>) -> Result<()> {
        let mirror = self;
        loop {
            tokio::select! {
            biased;
            _=shutdown.changed()=>break,
            _=mirror.store.config_changed()=>{},
            _=tokio::time::sleep(Duration::from_secs(1))=>{}
            }
            tokio::select! {
            _=shutdown.changed()=>break,
            result=mirror.scheduled()=>if let Err(e)=result{tracing::error!(error=%e,"portolan lag");}
            }
        }
        tokio::time::timeout(Duration::from_secs(10), mirror.tick(true))
            .await
            .context("portolan shutdown timeout")?
    }
}
#[cfg(target_os = "linux")]
fn protect_descriptors() -> Result<()> {
    use rustix::process::{DumpableBehavior, set_dumpable_behavior};
    set_dumpable_behavior(DumpableBehavior::NotDumpable)?;
    Ok(())
}
#[cfg(not(target_os = "linux"))]
fn protect_descriptors() -> Result<()> {
    anyhow::bail!("portolan requires a private Linux mount namespace")
}
#[cfg(test)]
mod tests;

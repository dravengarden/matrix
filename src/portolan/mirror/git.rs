//! Bare loose-object Git database. No process, checkout filters, hooks,
//! credentials, repository configuration or alternates participate in writes.
use crate::store::portolan::Revision;
use anyhow::{Context, Result, ensure};
use flate2::{Compression, Decompress, FlushDecompress, Status, write::ZlibEncoder};
use ring::digest::{SHA1_FOR_LEGACY_USE_ONLY, digest};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
const HEAD: &str = "ref: refs/heads/main\n";
const MAIN: &str = "refs/heads/main";
// Separate filesystem errors from malformed bytes. A decoder reading
// directly from File reports both as io::Error, obscuring corruption.
fn verified_object(file: &File, limit: usize) -> Result<Vec<u8>> {
    let compressed_limit = limit.saturating_mul(2).saturating_add(1024);
    let mut compressed = Vec::new();
    file.take(compressed_limit as u64 + 1)
        .read_to_end(&mut compressed)?;
    ensure!(compressed.len() <= compressed_limit, "oversized Git object");
    let mut raw = vec![0; limit + 1];
    let mut decoder = Decompress::new(true);
    let status = decoder
        .decompress(&compressed, &mut raw, FlushDecompress::Finish)
        .context("corrupt Git object")?;
    ensure!(
        status == Status::StreamEnd
            && decoder.total_in() == compressed.len() as u64
            && decoder.total_out() <= limit as u64,
        "invalid Git object boundary"
    );
    raw.truncate(decoder.total_out() as usize);
    Ok(raw)
}
fn read_ref(path: &Path) -> Result<String> {
    String::from_utf8(fs::read(path)?).context("corrupt Git ref")
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn oid(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}
#[cfg(test)]
thread_local! {
    pub(super) static FAULT: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}
#[cfg(test)]
fn fail_once(path: &Path) -> Result<()> {
    if FAULT.get().is_some_and(|suffix| path.ends_with(suffix)) {
        FAULT.set(None);
        return Err(std::io::Error::from_raw_os_error(libc::ENOSPC).into());
    }
    Ok(())
}
fn sync(path: &Path) -> Result<()> {
    #[cfg(test)]
    fail_once(path)?;
    super::io::checkpoint()?;
    File::open(path)?.sync_all()?;
    Ok(())
}
fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    #[cfg(test)]
    fail_once(path)?;
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    #[cfg(test)]
    if FAULT.get() == Some("partial-object") && path.extension().is_some_and(|v| v == "tmp") {
        f.write_all(&bytes[..bytes.len() / 2])?;
        fail_once(Path::new("partial-object"))?;
    }
    f.write_all(bytes)?;
    super::io::checkpoint()?;
    f.sync_all()?;
    sync(path.parent().unwrap())
}
fn recover_temp(path: &Path) -> Result<()> {
    match path.symlink_metadata() {
        Ok(m) => {
            ensure!(
                m.is_file()
                    && m.nlink() == 1
                    && m.mode() & 0o777 == 0o600
                    && m.uid() == rustix::process::geteuid().as_raw(),
                "ambiguous temporary object"
            );
            fs::remove_file(path)?;
            sync(path.parent().unwrap())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}
fn check(root: &Path, dir: &Path) -> Result<()> {
    for e in fs::read_dir(dir)? {
        let path = e?.path();
        let meta = path.symlink_metadata()?;
        let rel = path
            .strip_prefix(root)?
            .to_str()
            .context("invalid mirror name")?;
        if meta.is_dir() {
            ensure!(
                matches!(rel, "objects" | "refs" | "refs/heads")
                    || rel
                        .strip_prefix("objects/")
                        .is_some_and(|s| s.len() == 2 && s.bytes().all(|b| b.is_ascii_hexdigit())),
                "unknown mirror directory"
            );
            check(root, &path)?;
        } else {
            ensure!(meta.is_file() && meta.nlink() == 1, "unsafe mirror entry");
            ensure!(
                matches!(rel, "HEAD" | MAIN | "refs/heads/portolan.lock")
                    || rel
                        .strip_prefix("objects/")
                        .is_some_and(
                            |s| s.as_bytes().get(2) == Some(&b'/') && oid(&s.replace('/', ""))
                        ),
                "unknown mirror file"
            );
        }
    }
    Ok(())
}
pub struct Git {
    root: PathBuf,
    _lock: File,
    pub(super) serial: std::sync::Mutex<()>,
}
impl Git {
    pub fn open(root: &Path) -> Result<Self> {
        ensure!(
            root.canonicalize()? == root,
            "pinned absolute directory required"
        );
        let lock = File::open(root)?;
        lock.try_lock().context("portolan locked")?;
        if fs::read_dir(root)?.next().is_none() {
            for name in ["refs", "refs/heads", "objects"] {
                fs::create_dir(root.join(name))?;
            }
            write(&root.join("HEAD"), HEAD.as_bytes())?;
            sync(&root.join("refs"))?;
        }
        sweep(root)?;
        check(root, root)?;
        ensure!(
            fs::read_to_string(root.join("HEAD"))? == HEAD,
            "unexpected HEAD"
        );
        Ok(Self {
            root: root.into(),
            _lock: lock,
            serial: std::sync::Mutex::new(()),
        })
    }
    pub(super) fn sweep(&self) -> Result<()> {
        sweep(&self.root)
    }
    pub fn head(&self) -> Result<Option<String>> {
        let path = self.root.join(MAIN);
        if !path.try_exists()? {
            return Ok(None);
        }
        let value = read_ref(&path)?;
        let value = value.strip_suffix('\n').context("corrupt ref")?;
        ensure!(oid(value), "invalid ref");
        Ok(Some(value.into()))
    }
    fn object(&self, kind: &str, data: &[u8], publish: bool) -> Result<Vec<u8>> {
        let mut raw = format!("{kind} {}\0", data.len()).into_bytes();
        raw.extend(data);
        let hash = digest(&SHA1_FOR_LEGACY_USE_ONLY, &raw).as_ref().to_vec();
        let key = hex(&hash);
        let dir = self.root.join("objects").join(&key[..2]);
        let path = dir.join(&key[2..]);
        if path.try_exists()? {
            let f = File::open(&path)?;
            let existing = verified_object(&f, raw.len())?;
            ensure!(raw == existing, "object mismatch");
            f.sync_all()?;
        } else {
            ensure!(publish, "missing committed object");
            if !dir.try_exists()? {
                fs::create_dir(&dir)?;
            }
            let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
            z.write_all(&raw)?;
            let temp = self.root.join(format!(".portolan-{key}.tmp"));
            recover_temp(&temp)?;
            let result = write(&temp, &z.finish()?).and_then(|()| {
                super::io::checkpoint()?;
                fs::rename(&temp, &path)?;
                Ok(())
            });
            if let Err(error) = result {
                recover_temp(&temp)?;
                return Err(error);
            }
            sync(&self.root)?;
        }
        sync(&dir)?;
        Ok(hash)
    }
    pub fn commit(
        &self,
        tree: &BTreeMap<String, String>,
        range: &[Revision],
        parent: Option<&str>,
        publish: bool,
    ) -> Result<String> {
        let first = &range[0];
        let last = range.last().unwrap();
        let mut root = Tree::default();
        for (path, value) in tree {
            let mut dir = &mut root;
            let (parents, file) = path.rsplit_once('/').context("invalid Git path")?;
            for part in parents.split('/') {
                dir = dir.dirs.entry(part).or_default();
            }
            dir.files.insert(file, value);
        }
        let tree = hex(&root.store(self, publish)?);
        let parent = parent.map(|p| format!("parent {p}\n")).unwrap_or_default();
        let who = format!(
            "Matrix <portolan@localhost> {} +0000",
            last.accepted_ms / 1000
        );
        ensure!(
            first.actor.len() == 64 && first.actor.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid attribution"
        );
        let msg = format!(
            "tree {tree}\n{parent}author {who}\ncommitter {who}\n\nUpdate Blueprints\n\nMatrix-Revisions: {}..{}\nMatrix-Actors: {}\n",
            first.revision, last.revision, first.actor
        );
        Ok(hex(&self.object("commit", msg.as_bytes(), publish)?))
    }
    pub fn publish(&self, previous: Option<&str>, next: &str) -> Result<()> {
        check(&self.root, &self.root)?;
        let head = self.head()?;
        ensure!(
            head.as_deref() == previous || head.as_deref() == Some(next),
            "history mismatch"
        );
        let lock = self.root.join("refs/heads/portolan.lock");
        let path = self.root.join(MAIN);
        let bytes = format!("{next}\n");
        if lock.try_exists()? {
            ensure!(
                fs::read(&lock)? == bytes.as_bytes() && head.as_deref() == previous,
                "ambiguous lock"
            );
            sync(&lock)?;
        } else if head.as_deref() != Some(next) {
            write(&lock, bytes.as_bytes())?;
        }
        sync(&self.root.join("objects"))?;
        if head.as_deref() != Some(next) {
            super::io::checkpoint()?;
            fs::rename(&lock, &path)?;
        }
        for name in [MAIN, "refs/heads", "refs", ""] {
            sync(&self.root.join(name))?;
        }
        Ok(())
    }
    pub fn locked(&self) -> bool {
        self.root.join("refs/heads/portolan.lock").exists()
    }
}
impl Git {
    pub fn pending_end(&self, first: i64) -> Result<Option<i64>> {
        let lock = self.root.join("refs/heads/portolan.lock");
        let hash = if lock.try_exists()? {
            let s = read_ref(&lock)?;
            let id = s.strip_suffix('\n').context("invalid lock")?;
            ensure!(oid(id), "ambiguous lock");
            id.into()
        } else if let Some(head) = self.head()? {
            head
        } else {
            return Ok(None);
        };
        let path = self.root.join("objects").join(&hash[..2]).join(&hash[2..]);
        let raw = verified_object(&File::open(path)?, 4096)?;
        let text = std::str::from_utf8(&raw)?;
        let prefix = format!("Matrix-Revisions: {first}..");
        let end = text
            .lines()
            .find_map(|s| s.strip_prefix(&prefix))
            .context("invalid range")?;
        Ok(Some(end.parse()?))
    }
}
impl Git {
    pub(super) fn checked_root(&self) -> Result<&Path> {
        check(&self.root, &self.root)?;
        Ok(&self.root)
    }
}

#[derive(Default)]
struct Tree<'a> {
    dirs: BTreeMap<&'a str, Tree<'a>>,
    files: BTreeMap<&'a str, &'a str>,
}
impl Tree<'_> {
    fn store(&self, git: &Git, publish: bool) -> Result<Vec<u8>> {
        let mut entries = BTreeMap::new();
        for (name, value) in &self.files {
            entries.insert(
                name.to_string(),
                ("100644", git.object("blob", value.as_bytes(), publish)?),
            );
        }
        for (name, dir) in &self.dirs {
            entries.insert(format!("{name}/"), ("40000", dir.store(git, publish)?));
        }
        let mut raw = Vec::new();
        for (name, (mode, hash)) in entries {
            raw.extend(format!("{mode} {}\0", name.trim_end_matches('/')).as_bytes());
            raw.extend(hash);
        }
        git.object("tree", &raw, publish)
    }
}

fn sweep(root: &Path) -> Result<()> {
    for item in fs::read_dir(root)? {
        let path = item?.path();
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_prefix(".portolan-"))
            .and_then(|n| n.strip_suffix(".tmp"))
            .is_some_and(oid)
        {
            recover_temp(&path)?;
        }
    }
    Ok(())
}

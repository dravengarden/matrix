//! New files are complete before they get their name. Mode 0600 throughout.
use crate::stop;
use anyhow::{Context, Result, ensure};
use archive::{Chunk, Stream, Sum, digest, object};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, DirBuilder, File},
    io::Write,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

pub struct Files {
    pub root: PathBuf,
    keep_free: u64,
    _lock: File,
}

fn folder(path: &Path) -> Result<()> {
    match DirBuilder::new().mode(0o700).create(path) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
            Err(e).context("an archive directory cannot be made")
        }
        _ => Ok(()),
    }
}

impl Files {
    /// Holds the archive for one export at a time.
    pub fn open(root: &Path, keep_free: u64) -> Result<Self> {
        folder(root)?;
        let root = root.canonicalize()?;
        ensure!(
            fs::metadata(&root)?.permissions().mode() & 0o077 == 0,
            "the archive directory is open to other users"
        );
        for name in ["objects", "work", "tmp"] {
            folder(&root.join(name))?;
        }
        let lock = File::create(root.join("work/lock"))?;
        lock.set_permissions(fs::Permissions::from_mode(0o600))?;
        ensure!(
            lock.try_lock().is_ok(),
            "another export writes this archive"
        );
        // Left by a run that was killed. Nobody else writes here.
        for old in fs::read_dir(root.join("tmp"))? {
            fs::remove_file(old?.path())?;
        }
        Ok(Self {
            root,
            keep_free,
            _lock: lock,
        })
    }

    pub fn room(&self) -> Result<()> {
        let disk = rustix::fs::statvfs(&self.root)?;
        if disk.f_bavail.saturating_mul(disk.f_frsize) < self.keep_free {
            return stop("the disk has too little free space");
        }
        Ok(())
    }

    fn place(&self, file: NamedTempFile, path: &Path) -> Result<()> {
        file.as_file().sync_all()?;
        let parent = path.parent().context("invalid archive path")?;
        folder(parent)?;
        file.persist(path)
            .map_err(|e| e.error)
            .context("an archive file cannot be placed")?;
        File::open(parent)?.sync_all()?;
        Ok(())
    }

    fn temporary(&self) -> Result<NamedTempFile> {
        Ok(NamedTempFile::new_in(self.root.join("tmp"))?)
    }

    pub fn put(&self, bytes: &[u8]) -> Result<String> {
        let name = digest(bytes);
        let path = object(&self.root, &name)?;
        let present = fs::symlink_metadata(&path).is_ok_and(|m| m.len() == bytes.len() as u64);
        if !present || digest(&fs::read(&path)?) != name {
            let mut file = self.temporary()?;
            file.write_all(bytes)?;
            self.place(file, &path)?;
        }
        Ok(name)
    }

    pub fn write(&self, name: &str, bytes: &[u8]) -> Result<()> {
        let mut file = self.temporary()?;
        file.write_all(bytes)?;
        self.place(file, &self.root.join(name))
    }
}

/// Collects one conversation, newest page first.
pub struct Collector<'a> {
    files: &'a Files,
    file: NamedTempFile,
    hash: Sha256,
    offset: u64,
    chunks: Vec<Chunk>,
    sum: Sum,
}

impl<'a> Collector<'a> {
    pub fn new(files: &'a Files) -> Result<Self> {
        Ok(Self {
            files,
            file: files.temporary()?,
            hash: Sha256::new(),
            offset: 0,
            chunks: Vec::new(),
            sum: Sum::default(),
        })
    }

    pub fn add(&mut self, events: &[Box<RawValue>]) -> Result<()> {
        let Some((first, last)) = self.sum.add(events)? else {
            return Ok(());
        };
        let bytes = serde_json::to_vec(events)?;
        self.file.write_all(&bytes)?;
        self.hash.update(&bytes);
        self.chunks.push(Chunk {
            first,
            last,
            count: events.len() as u64,
            offset: self.offset,
            length: bytes.len() as u64,
            digest: digest(&bytes),
        });
        self.offset += bytes.len() as u64;
        Ok(())
    }

    pub fn finish(mut self) -> Result<Stream> {
        let object = if self.chunks.is_empty() {
            None
        } else {
            let name = format!("{:x}", self.hash.finalize());
            let path = object(&self.files.root, &name)?;
            self.files.place(self.file, &path)?;
            Some(name)
        };
        self.chunks.reverse();
        let (count, digest) = self.sum.finish();
        Ok(Stream {
            count,
            digest,
            object,
            chunks: self.chunks,
        })
    }
}

/// The attachments that a text names, wherever it does so.
pub fn attachments(text: &str, found: &mut BTreeSet<String>) {
    const MARK: &str = "/api/artifacts/";
    let mut rest = text;
    while let Some(at) = rest.find(MARK) {
        rest = &rest[at + MARK.len()..];
        let Some((hash, tail)) = rest.split_once('.') else {
            return;
        };
        let kind: String = tail
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect();
        if hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
            && ["png", "jpg", "webp", "gif", "avif"].contains(&kind.as_str())
        {
            found.insert(format!("{hash}.{kind}"));
        }
    }
}

pub fn sizes(root: &Path, names: &BTreeSet<String>) -> Result<BTreeMap<String, u64>> {
    names
        .iter()
        .map(|name| {
            let size = fs::symlink_metadata(object(root, name)?)?.len();
            Ok((name.clone(), size))
        })
        .collect()
}

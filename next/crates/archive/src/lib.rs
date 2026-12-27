//! A read-only archive of conversations in one directory.
//!
//! Every file except the manifest is named by its SHA-256 and never changes, so
//! a reader keeps a consistent view while a later export adds files. The
//! manifest is replaced last. Nothing is opened by a name from a request.
mod format;
mod reader;

pub use format::*;
pub use reader::{Archive, Page, Part};

use anyhow::{Context, Result, ensure};
use rustix::fs::{Mode, OFlags, open};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn is_digest(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The place of an object. Refuses anything but a digest.
pub fn object(root: &Path, digest: &str) -> Result<PathBuf> {
    ensure!(is_digest(digest), "damaged archive: invalid object name");
    Ok(root.join("objects").join(&digest[..2]).join(digest))
}

fn open_file(path: &Path) -> std::io::Result<File> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = File::from(open(path, flags, Mode::empty())?);
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    Ok(file)
}

/// Read a whole object and check it against its name.
pub fn read_object(root: &Path, name: &str, limit: u64) -> Result<Vec<u8>> {
    let file = open_file(&object(root, name)?)
        .with_context(|| format!("damaged archive: object {name} cannot be opened"))?;
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= limit && digest(&bytes) == name,
        "damaged archive: object {name} does not match its digest"
    );
    Ok(bytes)
}

//! Dark image format. The directory is never a CAS namespace. Only an exact
//! image holder authorizes a download, even if another domain has the digest.
//! One durable holder per published name conservatively keeps shared images
//! until every referring domain can manage its own lifetime.
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, ensure};
use rusqlite::{Connection, OptionalExtension as _};

use crate::actor_ledger::{CoreTables, CoreTx, Ledger, ObjectRef};
use crate::artifacts::{ArtifactCaller, ArtifactStore, Failure, ImageSink, valid_artifact_name};
use crate::digest::hex_sha256;
use crate::ledger_format;

use super::IN_USE;
use crate::store::{Store, ledger_place};

mod movement;
#[cfg(test)]
mod tests;

pub(super) struct Images;

impl CoreTables for Images {
    const NAME: &'static str = "images";
    const STEPS: &'static [&'static str] = &[
        "CREATE TABLE core_images_moved (
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            generation TEXT NOT NULL DEFAULT ''
        ) STRICT;
        CREATE TABLE core_images_returned (
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            generation TEXT NOT NULL
        ) STRICT;",
        "CREATE TABLE core_images_attempt (
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            token TEXT NOT NULL
        ) STRICT;",
    ];
}

fn digest(name: &str) -> Result<String> {
    ensure!(valid_artifact_name(name), "invalid image name");
    Ok(name[..64].to_ascii_lowercase())
}

fn directory_read(dir: &Path, name: &str) -> Result<Option<Vec<u8>>> {
    let expected = digest(name)?;
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join(name));
    let mut file = match file {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    ensure!(file.metadata()?.is_file(), "not an image file");
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    ensure!(hex_sha256(&bytes) == expected, "image digest mismatch");
    Ok(Some(bytes))
}

fn place(db: &Connection) -> Result<Option<String>> {
    let moved = ledger_place::says(db, "core_images_moved")?;
    let returned = ledger_place::says(db, "core_images_returned")?;
    ensure!(
        moved.is_some() == returned.is_some() && !(moved == Some(true) && returned == Some(true)),
        "inconsistent image witnesses"
    );
    if moved == Some(true) {
        let generation: String =
            db.query_row("SELECT generation FROM core_images_moved", [], |r| r.get(0))?;
        ensure!(!generation.is_empty(), "missing image generation");
        return Ok(Some(format!("moved:{generation}")));
    }
    if returned == Some(true) {
        let generation: String =
            db.query_row("SELECT generation FROM core_images_returned", [], |r| {
                r.get(0)
            })?;
        return Ok(Some(format!("main:{generation}")));
    }
    Ok(None)
}

/// Validated at startup, before admitting work. Moves require offline access.
#[derive(Clone)]
pub struct ImageReader {
    ledger: Ledger,
    directory: PathBuf,
    legacy: PathBuf,
    mark: Option<String>,
    writes: &'static [u32],
}

impl ImageReader {
    pub fn in_home(&self) -> bool {
        self.mark
            .as_deref()
            .is_some_and(|m| m.starts_with("moved:"))
    }

    /// Blocking read for the authenticated artifact route. A corrupt CAS
    /// publication is an error even if the old directory still has a copy.
    pub fn read(&self, name: &str) -> Result<Option<Vec<u8>>> {
        if !valid_artifact_name(name) {
            return Ok(None);
        }
        let found = self.ledger.read(|db| {
            let tx = db.unchecked_transaction()?;
            ensure!(place(&tx)? == self.mark, "image location changed");
            if !self.in_home() {
                return Ok(None);
            }
            let held: Option<String> = tx
                .query_row(
                    "SELECT digest FROM core_objects WHERE domain='images' AND holder=?",
                    [name],
                    |r| r.get(0),
                )
                .optional()?;
            held.map(|hash| {
                ensure!(digest(name)? == hash, "wrong image holder");
                self.ledger.cas().read(&hash)
            })
            .transpose()
        })?;
        if found.is_some() {
            return Ok(found);
        }
        let file = directory_read(&self.directory, name)?;
        if file.is_none() && self.legacy != self.directory {
            return directory_read(&self.legacy, name);
        }
        Ok(file)
    }

    /// Publish explicit deliveries before a row can name them.
    pub fn put(&self, bytes: &[u8], mime: &str) -> Result<String> {
        let batch = Batch::new(self)?;
        let url = batch.put_bytes_for(bytes, mime, ArtifactCaller::Delivery)?;
        batch.commit()?;
        Ok(url)
    }

    pub(crate) fn prepare(&self, value: &mut serde_json::Value) -> Result<()> {
        let batch = Batch::new(self)?;
        batch.externalize(value, false, Failure::Reported, ArtifactCaller::HubEvent)?;
        let mut names = std::collections::HashSet::new();
        crate::artifacts::collect_references(value, &mut names);
        for name in names {
            ensure!(batch.echo(&name)?, "missing image {name}");
        }
        batch.commit()
    }
}

struct Batch<'a> {
    reader: &'a ImageReader,
    pins: std::cell::RefCell<BTreeMap<String, ObjectRef>>,
}

impl<'a> Batch<'a> {
    fn new(reader: &'a ImageReader) -> Result<Self> {
        ensure!(
            reader.in_home() && reader.writes.contains(&ledger_format::IMAGES),
            "image writer disabled"
        );
        Ok(Self {
            reader,
            pins: Default::default(),
        })
    }

    fn commit(self) -> Result<()> {
        let pins = self.pins.into_inner();
        if pins.is_empty() {
            return Ok(());
        }
        let mark = self.reader.mark.clone();
        self.reader
            .ledger
            .write(crate::actor_ledger::WriteClass::Command, move |home| {
                home.core::<Images, _>(|tx| {
                    ensure!(place(tx)? == mark, "image generation changed");
                    publish(tx, pins)
                })
            })
    }
}

fn publish(tx: &CoreTx<'_, Images>, pins: BTreeMap<String, ObjectRef>) -> Result<()> {
    for (name, pin) in pins {
        ensure!(digest(&name)? == pin.digest(), "wrong published image");
        tx.hold(&name, pin)?;
    }
    Ok(())
}

impl ImageSink for Batch<'_> {
    fn put_bytes_for(&self, bytes: &[u8], mime: &str, _: ArtifactCaller) -> Result<String> {
        let url = ArtifactStore::url_for(bytes, mime);
        let name = url
            .strip_prefix("/api/artifacts/")
            .context("artifact URL")?;
        let pin = self.reader.ledger.cas().stage(bytes)?;
        self.pins.borrow_mut().insert(name.to_owned(), pin);
        Ok(url)
    }

    fn echo(&self, name: &str) -> Result<bool> {
        if self.pins.borrow().contains_key(name) {
            return Ok(true);
        }
        let Some(bytes) = self.reader.read(name)? else {
            return Ok(false);
        };
        self.pins
            .borrow_mut()
            .insert(name.to_owned(), self.reader.ledger.cas().stage(&bytes)?);
        Ok(true)
    }
}

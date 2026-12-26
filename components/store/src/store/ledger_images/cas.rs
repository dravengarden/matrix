//! Dark image format. The directory is never a CAS namespace. Only an exact
//! image holder authorizes a download, even if another domain has the digest.
//! One durable holder per published name conservatively keeps shared images
//! until every referring domain can manage its own lifetime.
use std::cell::RefCell;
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
        "ALTER TABLE core_images_moved ADD COLUMN restored INTEGER;",
    ];
}

fn digest(name: &str) -> Result<String> {
    ensure!(valid_artifact_name(name), "invalid image name");
    Ok(name[..64].to_ascii_lowercase())
}

fn directory_file(dir: &Path, name: &str) -> Result<Option<File>> {
    digest(name)?;
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join(name));
    let file = match file {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    ensure!(file.metadata()?.is_file(), "not an image file");
    Ok(Some(file))
}

fn directory_read(dir: &Path, name: &str) -> Result<Option<Vec<u8>>> {
    #[cfg(test)]
    crate::store::preferences::faults::hit("whole image read")?;
    let Some(mut file) = directory_file(dir, name)? else {
        return Ok(None);
    };
    let expected = digest(name)?;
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

// Home checks the move generation. Images also have a return witness for
// their directory, which must never coexist with a Home owner.
fn no_return(db: &Connection) -> Result<()> {
    ensure!(
        ledger_place::says(db, "core_images_returned")? == Some(false),
        "inconsistent image witnesses"
    );
    Ok(())
}

/// Validated at startup, before admitting work. Moves require offline access.
#[derive(Clone)]
pub struct ImageReader {
    ledger: Ledger,
    home: Option<std::sync::Arc<ledger_place::Home>>,
    directory: PathBuf,
    legacy: PathBuf,
    mark: Option<String>,
    writes: &'static [u32],
}

impl ImageReader {
    pub fn in_home(&self) -> bool {
        self.home.is_some()
    }

    /// Only Main has no Home handle. In that case check its witness before
    /// reading the directory, and never consult ledger holders for a fallback.
    pub async fn read(&self, name: &str) -> Result<Option<Vec<u8>>> {
        if !valid_artifact_name(name) {
            return Ok(None);
        }
        let name = name.to_owned();
        let reader = self.clone();
        if let Some(home) = &self.home {
            return home
                .read::<Images, _>(move |db| {
                    no_return(db)?;
                    reader.read_in(db, &name)
                })
                .await;
        }
        tokio::task::spawn_blocking(move || {
            ensure!(
                reader.ledger.read(place)? == reader.mark,
                "image location changed"
            );
            reader.file(&name)
        })
        .await?
    }

    fn read_in(&self, db: &Connection, name: &str) -> Result<Option<Vec<u8>>> {
        let held: Option<String> = db
            .query_row(
                "SELECT digest FROM core_objects WHERE domain='images' AND holder=?",
                [name],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(hash) = held {
            ensure!(digest(name)? == hash, "wrong image holder");
            return self.ledger.cas().read(&hash).map(Some);
        }
        self.file(name)
    }

    fn file(&self, name: &str) -> Result<Option<Vec<u8>>> {
        let file = directory_read(&self.directory, name)?;
        if file.is_none() && self.legacy != self.directory {
            return directory_read(&self.legacy, name);
        }
        Ok(file)
    }

    fn writer(&self) -> Result<&std::sync::Arc<ledger_place::Home>> {
        ensure!(
            self.writes.contains(&ledger_format::IMAGES),
            "image writer disabled"
        );
        self.home.as_ref().context("images are not in Home")
    }

    /// Publish explicit deliveries before a row can name them.
    pub async fn put(&self, bytes: &[u8], mime: &str) -> Result<String> {
        let home = self.writer()?;
        let url = ArtifactStore::url_for(bytes, mime);
        let name = url
            .strip_prefix("/api/artifacts/")
            .context("artifact URL")?
            .to_owned();
        let ledger = self.ledger.clone();
        let bytes = bytes.to_vec();
        let pin = tokio::task::spawn_blocking(move || ledger.cas().stage(&bytes)).await??;
        Self::commit(home, BTreeMap::from([(name, pin)])).await?;
        Ok(url)
    }

    async fn commit(home: &ledger_place::Home, pins: BTreeMap<String, ObjectRef>) -> Result<()> {
        home.write::<Images, _>(move |tx| {
            no_return(tx)?;
            publish(tx, pins)
        })
        .await
    }

    pub(crate) async fn prepare(&self, value: &mut serde_json::Value) -> Result<()> {
        let home = self.writer()?;
        let reader = self.clone();
        let mut event = value.take();
        let (prepared, pins) = home
            .read::<Images, _>(move |db| {
                no_return(db)?;
                let batch = Batch {
                    reader: &reader,
                    db,
                    pins: RefCell::default(),
                };
                batch.externalize(
                    &mut event,
                    false,
                    Failure::Reported,
                    ArtifactCaller::HubEvent,
                )?;
                let mut names = std::collections::HashSet::new();
                crate::artifacts::collect_references(&event, &mut names);
                for name in names {
                    ensure!(batch.echo(&name)?, "missing image {name}");
                }
                Ok((event, batch.pins.into_inner()))
            })
            .await?;
        if !pins.is_empty() {
            Self::commit(home, pins).await?;
        }
        *value = prepared;
        Ok(())
    }
}

struct Batch<'a> {
    reader: &'a ImageReader,
    db: &'a Connection,
    pins: RefCell<BTreeMap<String, ObjectRef>>,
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
        if !valid_artifact_name(name) {
            return Ok(false);
        }
        let Some(bytes) = self.reader.read_in(self.db, name)? else {
            return Ok(false);
        };
        self.pins
            .borrow_mut()
            .insert(name.to_owned(), self.reader.ledger.cas().stage(&bytes)?);
        Ok(true)
    }
}

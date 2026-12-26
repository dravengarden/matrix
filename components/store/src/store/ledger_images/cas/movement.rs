//! Offline only. Stop directory writers and the sweeper before taking the
//! snapshot. The SQL fence covers the collector's note, not filesystem I/O.
//! Leave an interrupted move fenced for an operator. Neither an empty
//! directory nor a missing ledger identifies the authoritative generation.
use super::*;
use crate::ledger_format::IMAGES;
use crate::store::{StorageBackend, observed_sql as sql};
use ledger_place::{Domain, DomainPlace, Place, Return};
use std::sync::Arc;

const DIRECTORY: &str = "images_directory";

fn sqlite(store: &Store) -> Result<&crate::store::SqliteStorage> {
    let StorageBackend::Sqlite(db) = &store.backend else {
        anyhow::bail!("images move only on SQLite")
    };
    Ok(db)
}

// The shared whole-table fence would also disable every unrelated setting.
async fn fence(store: &Store, install: bool) -> Result<()> {
    let db = sqlite(store)?;
    for (name, statement) in fences() {
        if install {
            sql::query(&statement.replace("CREATE TRIGGER ", "CREATE TRIGGER IF NOT EXISTS "))
                .execute(&db.pool)
                .await?;
        }
        let stored: Option<String> =
            sql::query_scalar("SELECT sql FROM sqlite_schema WHERE type='trigger' AND name=?")
                .bind(name)
                .fetch_optional(&db.pool)
                .await?;
        ensure!(
            stored.as_ref() == Some(&statement),
            "missing or changed image fence"
        );
    }
    Ok(())
}

fn fences() -> impl Iterator<Item = (String, String)> {
    [("INSERT", "NEW"), ("UPDATE", "OLD"), ("DELETE", "OLD")]
        .into_iter()
        .map(|(op, row)| {
            let name = format!("images_fence_{op}");
            let extra = if op == "UPDATE" {
                format!(" OR NEW.key='{IN_USE}'")
            } else {
                String::new()
            };
            let sql = format!(
                "CREATE TRIGGER {name} BEFORE {op} ON settings
            WHEN ({row}.key='{IN_USE}'{extra})
            AND EXISTS(SELECT 1 FROM agent_api_operations WHERE owner_user_id='{}'
                AND parent_session_id='' AND operation_id='images')
            BEGIN SELECT RAISE(ABORT,'images moved'); END",
                ledger_place::MARKS
            );
            (name, sql)
        })
}

fn holders(db: &Connection) -> Result<BTreeMap<String, String>> {
    let mut stmt = db.prepare("SELECT holder,digest FROM core_objects WHERE domain='images'")?;
    let mut rows = stmt.query([])?;
    let mut names = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let hash: String = row.get(1)?;
        ensure!(digest(&name)? == hash, "invalid image holder");
        names.insert(name, hash);
    }
    Ok(names)
}

fn names(dir: &Path) -> Result<Vec<String>> {
    ensure!(
        fs::symlink_metadata(dir)?.is_dir(),
        "invalid image directory"
    );
    let mut names = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("invalid filename"))?;
        if valid_artifact_name(&name) {
            ensure!(entry.file_type()?.is_file(), "invalid image file");
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

fn returned(old: &Path, generation: &str) -> Result<PathBuf> {
    ensure!(
        uuid::Uuid::parse_str(generation)?.simple().to_string() == generation,
        "invalid generation"
    );
    Ok(old
        .parent()
        .context("artifact parent")?
        .join(format!("images-{generation}")))
}

type Pins = BTreeMap<String, ObjectRef>;

#[derive(Clone)]
pub(in crate::store::ledger_images) struct Rows {
    names: BTreeMap<String, String>,
    pins: Arc<parking_lot::Mutex<Option<Pins>>>,
}

impl PartialEq for Rows {
    fn eq(&self, other: &Self) -> bool {
        self.names == other.names
    }
}

fn check_transcripts(tx: &Connection, rows: &Rows) -> Result<()> {
    if ledger_format::has_table(tx, "core_transcript_sessions")? {
        for name in crate::store::transcripts::images(tx)? {
            ensure!(
                rows.names.contains_key(&name),
                "missing transcript image {name}"
            );
        }
    }
    Ok(())
}

async fn directory(store: &Store) -> Result<PathBuf> {
    let old = store.artifacts().root;
    match store.mark(DIRECTORY).await? {
        None => Ok(old),
        Some(id) => returned(&old, &id),
    }
}

impl Domain for Images {
    const FORMAT: u32 = IMAGES;
    const REPEATS: bool = true;
    type Rows = Rows;

    fn place(store: &Store) -> &Place<Self> {
        &store.ledger_images.1
    }

    async fn read_main(store: &Store) -> Result<Rows> {
        let dir = directory(store).await?;
        let old = store.artifacts().root;
        let ledger = Self::place(store)
            .opened()
            .context("missing image ledger")?;
        tokio::task::spawn_blocking(move || {
            let mut pins = Pins::new();
            let mut inventory = BTreeMap::new();
            let mut dirs = vec![&dir];
            if old != dir {
                dirs.push(&old);
            }
            for source in dirs {
                for name in names(source)? {
                    if pins.contains_key(&name) {
                        continue;
                    }
                    let bytes = directory_read(source, &name)?.context("image disappeared")?;
                    inventory.insert(name.clone(), digest(&name)?);
                    pins.insert(name, ledger.cas().stage(&bytes)?);
                }
            }
            Ok(Rows {
                names: inventory,
                pins: Arc::new(parking_lot::Mutex::new(Some(pins))),
            })
        })
        .await?
    }

    fn read(db: &Connection) -> Result<Rows> {
        let rows = Rows {
            names: holders(db)?,
            pins: Arc::default(),
        };
        check_transcripts(db, &rows)?;
        Ok(rows)
    }

    fn write(tx: &CoreTx<'_, Self>, rows: &Rows, _: i64) -> Result<()> {
        check_transcripts(tx, rows)?;
        publish(
            tx,
            rows.pins
                .lock()
                .take()
                .context("image pins already consumed")?,
        )?;
        #[cfg(test)]
        crate::store::preferences::faults::hit("image holders")?;
        tx.execute("DELETE FROM core_images_returned", [])?;
        tx.execute("INSERT INTO core_images_moved(singleton) VALUES(1)", [])?;
        Ok(())
    }
}

impl Return for Images {
    async fn write_main(store: &Store, rows: Rows) -> Result<()> {
        let ledger = Self::place(store)
            .opened()
            .context("missing image ledger")?;
        let old = store.artifacts().root;
        let id = tokio::task::spawn_blocking(move || {
            let id: String = ledger.read(|db| {
                Ok(
                    db.query_row("SELECT generation FROM core_images_moved", [], |row| {
                        row.get(0)
                    })?,
                )
            })?;
            let path = returned(&old, &id)?;
            fs::create_dir(&path)?;
            let output = ArtifactStore::new(path.clone())?;
            for (name, hash) in &rows.names {
                output.write_object(name, &ledger.cas().read(hash)?, ArtifactCaller::Other)?;
                directory_read(&path, name)?.context("missing returned image")?;
                #[cfg(test)]
                crate::store::preferences::faults::hit("returned file")?;
            }
            ensure!(
                names(&path)?.into_iter().eq(rows.names.into_keys()),
                "returned inventory differs"
            );
            File::open(&path)?.sync_all()?;
            File::open(path.parent().context("artifact parent")?)?.sync_all()?;
            Ok::<_, anyhow::Error>(id)
        })
        .await??;
        store.set_mark(DIRECTORY, Some(&id)).await
    }

    fn clear(tx: &CoreTx<'_, Self>) -> Result<()> {
        for name in holders(tx)?.keys() {
            tx.release(name)?;
        }
        tx.execute(
            "INSERT INTO core_images_returned SELECT * FROM core_images_moved",
            [],
        )?;
        tx.execute("DELETE FROM core_images_moved", [])?;
        #[cfg(test)]
        crate::store::preferences::faults::hit("released holders")?;
        Ok(())
    }
}

impl ImageReader {
    /// Offline, with the old directory quiescent. Compare both witnesses
    /// before letting a generic locator reconcile an interrupted move.
    pub async fn open(store: &Store, ledger: &Ledger, home: &Path) -> Result<Self> {
        sqlite(store)?;
        let moved = store.moved_mark::<Images>().await?;
        let back = store.mark(DIRECTORY).await?;
        let expected = moved
            .clone()
            .or_else(|| back.map(|id| format!("main:{id}")));
        let reader = ledger.clone();
        let mark = tokio::task::spawn_blocking(move || {
            reader.read(|db| {
                let tx = db.unchecked_transaction()?;
                let found = place(&tx)?;
                ensure!(found == expected, "image generations disagree");
                if found.is_some() {
                    ensure!(
                        ledger_format::required_reader(&tx)? >= Some(IMAGES),
                        "missing image format"
                    );
                }
                if found.as_ref().is_some_and(|m| m.starts_with("moved:")) {
                    for hash in Images::read(&tx)?.names.values() {
                        reader.cas().read(hash)?;
                    }
                } else {
                    ensure!(holders(&tx)?.is_empty(), "unowned image holders");
                }
                Ok(found)
            })
        })
        .await??;
        if moved.is_some() {
            fence(store, false).await?;
        }
        store.locate_domain::<Images>(Some(home.to_owned())).await?;
        let side = store.place_of::<Images>().await;
        ensure!(
            side == if moved.is_some() {
                DomainPlace::Home
            } else {
                DomainPlace::Main
            },
            "image location unknown"
        );
        store.connect_domain::<Images>(ledger).await?;
        let directory = if moved.is_some() {
            store.artifacts().root
        } else {
            directory(store).await?
        };
        ensure!(
            fs::symlink_metadata(&directory)?.is_dir(),
            "missing image directory"
        );
        Ok(Self {
            ledger: ledger.clone(),
            directory,
            legacy: store.artifacts().root,
            mark,
            writes: ledger_format::WRITES,
        })
    }

    pub fn main_directory(&self) -> Option<&Path> {
        (!self.in_home()).then_some(&self.directory)
    }

    /// Caller has stopped directory writers and collection.
    pub async fn move_to_home(
        store: &Store,
        ledger: &Ledger,
        home: &Path,
        floor: &Path,
    ) -> Result<()> {
        Self::change(store, ledger, home, floor, true, ledger_format::WRITES).await
    }

    pub async fn give_back(
        store: &Store,
        ledger: &Ledger,
        home: &Path,
        floor: &Path,
    ) -> Result<()> {
        Self::change(store, ledger, home, floor, false, ledger_format::WRITES).await
    }

    pub(super) async fn change(
        store: &Store,
        ledger: &Ledger,
        home: &Path,
        floor: &Path,
        to_home: bool,
        writes: &'static [u32],
    ) -> Result<()> {
        ensure!(
            writes.contains(&IMAGES) && ledger_format::reader_floor(floor) >= IMAGES,
            "image writer disabled or rollback_release_unverified"
        );
        let current = Self::open(store, ledger, home).await?;
        ensure!(current.in_home() != to_home, "wrong direction");
        if to_home {
            fence(store, true).await?;
            store
                .move_domain::<Images>(home, ledger, floor, writes)
                .await
        } else {
            store.return_domain::<Images>(ledger).await
        }
    }
}

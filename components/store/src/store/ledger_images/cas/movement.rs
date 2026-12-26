//! Offline only. Stop directory writers and the sweeper before taking the
//! snapshot. The SQL fence covers the collector's note, not filesystem I/O.
//! Reconcile an interrupted move by its generation. Neither an empty
//! directory nor a missing ledger identifies the authoritative generation.
use super::*;
use crate::ledger_format::IMAGES;
use crate::store::{StorageBackend, observed_sql as sql};
use ledger_place::{Back, Domain, DomainPlace, Place, Table};
use std::sync::Arc;

const DIRECTORY: &str = "images_directory";
const ATTEMPT: &str = "images_attempt";

#[cfg(test)]
use crate::store::preferences::faults::hit;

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
        // return_together rereads only the directory we just wrote. The
        // fallback directory may still contain names from other domains.
        let returning = match store.mark(DIRECTORY).await? {
            Some(id) => store.moved_mark::<Self>().await? == Some(format!("moving:{id}")),
            None => false,
        };
        let old = store.artifacts().root;
        let ledger = Self::place(store)
            .opened()
            .context("missing image ledger")?;
        tokio::task::spawn_blocking(move || {
            let mut pins = Pins::new();
            let mut inventory = BTreeMap::new();
            let mut dirs = vec![&dir];
            if !returning && old != dir {
                dirs.push(&old);
            }
            for source in dirs {
                for name in names(source)? {
                    if pins.contains_key(&name) {
                        continue;
                    }
                    let bytes = directory_read(source, &name)?.context("image disappeared")?;
                    inventory.insert(name.clone(), digest(&name)?);
                    if !returning {
                        pins.insert(name, ledger.cas().stage(&bytes)?);
                        #[cfg(test)]
                        hit("staged image")?;
                    }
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
        hit("image holders")?;
        tx.execute("DELETE FROM core_images_returned", [])?;
        tx.execute("INSERT INTO core_images_moved(singleton) VALUES(1)", [])?;
        Ok(())
    }
}

impl Images {
    async fn prepare_return(store: &Store) -> Result<()> {
        let ledger = Self::place(store)
            .opened()
            .context("missing image ledger")?;
        let old = store.artifacts().root;
        let id = tokio::task::spawn_blocking(move || {
            let (id, rows) = ledger.read(|db| {
                let tx = db.unchecked_transaction()?;
                let id: String =
                    tx.query_row("SELECT generation FROM core_images_moved", [], |row| {
                        row.get(0)
                    })?;
                Ok((id, Self::read(&tx)?))
            })?;
            let path = returned(&old, &id)?;
            let existing = match fs::create_dir(&path) {
                Ok(()) => Vec::new(),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    // Verify the whole partial copy before reusing any file.
                    let partial = names(&path)?;
                    for name in &partial {
                        ensure!(rows.names.contains_key(name), "unexpected returned image");
                        directory_read(&path, name)?.context("missing returned image")?;
                        File::open(path.join(name))?.sync_all()?;
                    }
                    partial
                }
                Err(e) => return Err(e.into()),
            };
            #[cfg(test)]
            hit("return directory")?;
            let output = ArtifactStore::new(path.clone())?;
            for (name, hash) in &rows.names {
                if existing.binary_search(name).is_err() {
                    output.write_object(name, &ledger.cas().read(hash)?, ArtifactCaller::Other)?;
                    directory_read(&path, name)?.context("missing returned image")?;
                }
                #[cfg(test)]
                hit("returned file")?;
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
        store.set_mark(DIRECTORY, Some(&id)).await?;
        #[cfg(test)]
        hit("return pointer")?;
        Ok(())
    }
}

impl Back for Images {
    const TABLES: &'static [&'static str] = &["core_images_moved"];

    fn for_main(db: &Connection) -> Result<Rows> {
        Self::read(db)
    }

    fn tables(_: &Rows) -> Result<Vec<Table>> {
        // The files were synced before the main commit.
        Ok(Vec::new())
    }

    fn before_clear(tx: &CoreTx<'_, Self>) -> Result<()> {
        for name in holders(tx)?.keys() {
            tx.release(name)?;
        }
        tx.execute(
            "INSERT INTO core_images_returned SELECT * FROM core_images_moved",
            [],
        )?;

        #[cfg(test)]
        hit("released holders")?;
        Ok(())
    }
}

// The base move helper chooses the generation inside move_domain. Pair
// the files before it can write "moving" so even a ledger with no images
// must prove it participated in this attempt. No attempt alone moves data.
async fn begin_attempt(store: &Store, ledger: &Ledger) -> Result<()> {
    use crate::actor_ledger::WriteClass;
    let install = ledger.clone();
    tokio::task::spawn_blocking(move || install.install_core::<Images>()).await??;
    let token = uuid::Uuid::new_v4().simple().to_string();
    let copy = token.clone();
    ledger
        .core::<Images, _>(WriteClass::Control, move |tx| {
            ensure!(!ledger_place::has::<Images>(tx)?, "images already moved");
            tx.execute(
                "INSERT OR REPLACE INTO core_images_attempt VALUES(1,?)",
                [copy],
            )?;
            Ok(())
        })
        .await?;
    #[cfg(test)]
    hit("ledger attempt")?;
    store.set_mark(ATTEMPT, Some(&token)).await?;
    #[cfg(test)]
    hit("main attempt")?;
    Ok(())
}

fn matches_move(
    db: &Connection,
    found: Option<&str>,
    mark: Option<&str>,
    back: Option<&str>,
    attempt: Option<&str>,
) -> Result<bool> {
    let returned = back.map(|id| format!("main:{id}"));
    let Some(mark) = mark else {
        return Ok(found == returned.as_deref());
    };
    let Some(id) = mark.strip_prefix("moving:") else {
        return Ok(mark.starts_with("moved:") && found == Some(mark));
    };
    ensure!(
        uuid::Uuid::parse_str(id)?.simple().to_string() == id,
        "invalid move generation"
    );
    if found == Some(format!("moved:{id}").as_str()) {
        // Either the import committed or the return has not committed.
        return Ok(true);
    }
    if found != returned.as_deref() {
        return Ok(false);
    }
    if back == Some(id) {
        // The ledger released its holders and recorded the same directory.
        return Ok(true);
    }
    // Import stopped before its ledger commit. An unrelated empty ledger
    // (or the one from an earlier attempt) must never clear this fence.
    let Some(token) = attempt else {
        return Ok(false);
    };
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_images_attempt WHERE token=?)",
        [token],
        |r| r.get(0),
    )?)
}

impl ImageReader {
    /// Offline, with the old directory quiescent. Compare both witnesses
    /// before letting a generic locator reconcile an interrupted move.
    pub async fn open(store: &Store, ledger: &Ledger, home: &Path) -> Result<Self> {
        sqlite(store)?;
        let moved = store.moved_mark::<Images>().await?;
        let back = store.mark(DIRECTORY).await?;
        let attempt = store.mark(ATTEMPT).await?;
        if moved.is_some() {
            fence(store, false).await?;
        }
        let reader = ledger.clone();
        let mark = tokio::task::spawn_blocking(move || {
            reader.read(|db| {
                let tx = db.unchecked_transaction()?;
                let found = place(&tx)?;
                ensure!(
                    matches_move(
                        &tx,
                        found.as_deref(),
                        moved.as_deref(),
                        back.as_deref(),
                        attempt.as_deref()
                    )?,
                    "image generations disagree"
                );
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
        let in_home = mark.as_deref().is_some_and(|m| m.starts_with("moved:"));
        store.locate_domain::<Images>(Some(home.to_owned())).await?;
        let side = store.place_of::<Images>().await;
        ensure!(
            side == if in_home {
                DomainPlace::Home
            } else {
                DomainPlace::Main
            },
            "image location unknown"
        );
        store.connect_domain::<Images>(ledger).await?;
        let directory = if in_home {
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
        if current.in_home() == to_home {
            // A lost reply after the deciding commit is a successful retry.
            return Ok(());
        }
        if to_home {
            fence(store, true).await?;
            begin_attempt(store, ledger).await?;
            store
                .move_domain::<Images>(home, ledger, floor, writes)
                .await
        } else {
            let returning = store.go_back::<Images>().await?;
            Images::prepare_return(store).await?;
            store
                .return_together(vec![returning], ledger, Box::new(|_| Ok(())))
                .await
        }
    }
}

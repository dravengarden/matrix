//! Offline only. Stop directory writers and the sweeper before taking the
//! snapshot. The SQL fence covers the collector's note, not filesystem I/O.
//! Reconcile an interrupted move by its generation. Neither an empty
//! directory nor a missing ledger identifies the authoritative generation.
use super::*;
use crate::ledger_format::IMAGES;
use crate::store::{StorageBackend, observed_sql as sql};
use ledger_place::{Back, Domain, DomainPlace, Place, Table};
use std::sync::Arc;

mod settlement;

// A restored moving mark is evidence during settlement, never an instruction
// to stage files or ignore the original directory.
tokio::task_local! { static CHOOSING: (); }

const DIRECTORY: &str = "images_directory";

#[cfg(test)]
use crate::store::preferences::faults::hit;

fn sqlite(store: &Store) -> Result<&crate::store::SqliteStorage> {
    let StorageBackend::Sqlite(db) = &store.backend else {
        anyhow::bail!("images move only on SQLite")
    };
    Ok(db)
}

// The shared whole-table fence would also disable every unrelated setting.
async fn fence(store: &Store) -> Result<()> {
    let db = sqlite(store)?;
    for (name, statement) in fences() {
        sql::query(&statement.replace("CREATE TRIGGER ", "CREATE TRIGGER IF NOT EXISTS "))
            .execute(&db.pool)
            .await?;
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
            .map_err(|name| anyhow::anyhow!("non-UTF-8 filename ({} bytes)", name.len()))?;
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

// The directory generation is a main Store row. Its witness can differ
// after an explicit choice to keep an older directory.
#[derive(Clone, Default, PartialEq, serde::Serialize)]
struct Pointer {
    directory: Option<String>,
    witness: Option<String>,
    observed: Option<String>,
}

#[derive(Clone, serde::Serialize)]
pub(in crate::store::ledger_images) struct Rows {
    names: BTreeMap<String, String>,
    pointer: Option<Pointer>,
    #[serde(skip)]
    source: Source,
    #[serde(skip)]
    pins: Arc<parking_lot::Mutex<Option<Pins>>>,
}

#[derive(Clone)]
enum Source {
    Main(PathBuf, PathBuf),
    Home(PathBuf),
}

impl PartialEq for Rows {
    fn eq(&self, other: &Self) -> bool {
        self.names == other.names && self.pointer == other.pointer
    }
}

pub(in crate::store::ledger_images) async fn install(store: &Store) -> Result<()> {
    sql::query(
        "CREATE TABLE IF NOT EXISTS images_directory (
        singleton INTEGER PRIMARY KEY CHECK(singleton=1), directory TEXT, witness TEXT) STRICT",
    )
    .execute(&sqlite(store)?.pool)
    .await?;
    Ok(())
}

async fn pointer(store: &Store) -> Result<Pointer> {
    let row: Option<(Option<String>, Option<String>)> =
        sql::query_as("SELECT directory,witness FROM images_directory WHERE singleton=1")
            .fetch_optional(&sqlite(store)?.pool)
            .await?;
    let (directory, witness) = row.unwrap_or_default();
    Ok(Pointer {
        directory,
        witness,
        observed: None,
    })
}

fn directory(old: &Path, pointer: &Pointer) -> Result<PathBuf> {
    match &pointer.directory {
        Some(id) => returned(old, id),
        None => Ok(old.to_owned()),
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

impl Domain for Images {
    const FORMAT: u32 = IMAGES;
    const REPEATS: bool = true;
    const GUARDED: &'static [&'static str] = &[DIRECTORY];
    const COPY_IN_DOUBT: bool = true;
    const COMMAND: &'static str = "ImageReader::doubt";
    type Rows = Rows;

    fn place(store: &Store) -> &Place<Self> {
        &store.ledger_images.1
    }

    async fn read_main(store: &Store) -> Result<Rows> {
        let old = store.artifacts().root;
        let mut pointer = pointer(store).await?;
        let dir = directory(&old, &pointer)?;
        let mark = store.moved_mark::<Self>().await?;
        let moving = mark
            .as_deref()
            .and_then(|s| s.strip_prefix("moving:"))
            .filter(|_| CHOOSING.try_with(|()| ()).is_err());
        let returning = moving.is_some() && moving == pointer.directory.as_deref();
        let importing = moving.is_some() && !returning;
        let ledger = Self::place(store).opened();
        tokio::task::spawn_blocking(move || {
            if !importing
                && !returning
                && let Some(ledger) = &ledger
            {
                pointer.observed = ledger
                    .read(place)?
                    .and_then(|s| s.strip_prefix("main:").map(str::to_owned));
            }
            let mut pins = Pins::new();
            let mut inventory = BTreeMap::new();
            let mut dirs = vec![&dir];
            if !returning && old != dir {
                dirs.push(&old);
            }
            for source in dirs {
                for name in names(source)? {
                    if inventory.contains_key(&name) {
                        continue;
                    }
                    let bytes = directory_read(source, &name)?.context("image disappeared")?;
                    inventory.insert(name.clone(), digest(&name)?);
                    if importing {
                        let ledger = ledger.as_ref().context("missing image ledger")?;
                        pins.insert(name, ledger.cas().stage(&bytes)?);
                        #[cfg(test)]
                        hit("staged image")?;
                    }
                }
            }
            Ok(Rows {
                names: inventory,
                pointer: (!importing).then_some(pointer),
                source: Source::Main(dir, old),
                pins: Arc::new(parking_lot::Mutex::new(Some(pins))),
            })
        })
        .await?
    }

    fn read(db: &Connection) -> Result<Rows> {
        let rows = Rows {
            names: holders(db)?,
            pointer: None,
            source: Source::Home(
                Path::new(db.path().context("ledger path")?)
                    .parent()
                    .context("Home directory")?
                    .to_owned(),
            ),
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
    async fn prepare_return(store: &Store, reader: &ImageReader) -> Result<()> {
        let home = reader.home.as_ref().context("missing image Home")?;
        let (id, rows) = home
            .read::<Self, _>(|db| {
                no_return(db)?;
                let id: String =
                    db.query_row("SELECT generation FROM core_images_moved", [], |row| {
                        row.get(0)
                    })?;
                Ok((id, Self::read(db)?))
            })
            .await?;
        let ledger = reader.ledger.clone();
        let old = store.artifacts().root;
        tokio::task::spawn_blocking(move || {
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
            Ok::<_, anyhow::Error>(())
        })
        .await??;
        #[cfg(test)]
        hit("return pointer")?;
        Ok(())
    }
}

impl Back for Images {
    const TABLES: &'static [&'static str] = &["core_images_moved"];

    fn for_main(db: &Connection) -> Result<Rows> {
        let mut rows = Self::read(db)?;
        let id: String =
            db.query_row("SELECT generation FROM core_images_moved", [], |r| r.get(0))?;
        rows.pointer = Some(Pointer {
            directory: Some(id.clone()),
            witness: Some(id),
            observed: None,
        });
        Ok(rows)
    }

    fn tables(rows: &Rows) -> Result<Vec<Table>> {
        let pointer = rows
            .pointer
            .as_ref()
            .context("missing image return pointer")?;
        Ok(vec![Table {
            name: DIRECTORY,
            key: &["singleton"],
            kept: &[],
            rows: vec![
                serde_json::json!({"singleton":1,"directory":pointer.directory,"witness":pointer.witness}),
            ],
        }])
    }

    fn before_clear(tx: &CoreTx<'_, Self>) -> Result<()> {
        for name in holders(tx)?.keys() {
            tx.release(name)?;
        }
        tx.execute(
            "INSERT INTO core_images_returned SELECT singleton,generation FROM core_images_moved",
            [],
        )?;

        #[cfg(test)]
        hit("released holders")?;
        Ok(())
    }
}

impl ImageReader {
    /// Offline, with the old directory quiescent. The shared locator checks
    /// the generation and the record of an import that had only begun.
    pub async fn open(store: &Store, ledger: &Ledger, home: &Path) -> Result<Self> {
        sqlite(store)?;
        let moved = store.moved_mark::<Images>().await?;
        let found = ledger.read(place)?;
        let used = moved.is_some()
            || found.is_some()
            || sql::query_scalar::<sqlx::Sqlite, bool>(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='images_directory')",
            )
            .fetch_one(&sqlite(store)?.pool)
            .await?;
        if used {
            install(store).await?;
            fence(store).await?;
        }
        store.locate_domain::<Images>(Some(home.to_owned())).await?;
        // connect_domain retains its first ledger. An unproven empty copy
        // has no rows to settle and must not prevent retry with the real one.
        if found.is_none()
            && matches!(
                store.place_of::<Images>().await,
                DomainPlace::Lost | DomainPlace::Unreadable
            )
        {
            anyhow::bail!("unproven image ledger");
        }
        store.connect_domain::<Images>(ledger).await?;
        let pointer = if used {
            pointer(store).await?
        } else {
            Pointer::default()
        };
        let home = store.stay::<Images>().await?.home().cloned();
        let in_home = home.is_some();
        let expected = if in_home {
            store.moved_mark::<Images>().await?
        } else {
            pointer.witness.as_ref().map(|id| format!("main:{id}"))
        };
        if found != expected {
            store
                .close_domain::<Images>("image generations disagree")
                .await;
            anyhow::bail!("image generations disagree");
        }
        let reader = ledger.clone();
        let inspect = move |db: &Connection| {
            let found = place(db)?;
            ensure!(found == expected, "image generation changed");
            if found.is_some() {
                ensure!(
                    ledger_format::required_reader(db)? >= Some(IMAGES),
                    "missing image format"
                );
            }
            if in_home {
                for hash in Images::read(db)?.names.values() {
                    reader.cas().read(hash)?;
                }
            } else {
                ensure!(holders(db)?.is_empty(), "unowned image holders");
            }
            Ok(found)
        };
        let mark = if let Some(owner) = &home {
            owner.read::<Images, _>(inspect).await?
        } else {
            let ledger = ledger.clone();
            tokio::task::spawn_blocking(move || {
                ledger.read(|db| inspect(&*db.unchecked_transaction()?))
            })
            .await??
        };
        let directory = if in_home {
            store.artifacts().root
        } else {
            directory(&store.artifacts().root, &pointer)?
        };
        ensure!(
            fs::symlink_metadata(&directory)?.is_dir(),
            "missing image directory"
        );
        Ok(Self {
            ledger: ledger.clone(),
            home,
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
            install(store).await?;
            #[cfg(test)]
            hit("directory table")?;
            fence(store).await?;
            #[cfg(test)]
            hit("collector fence")?;
            store
                .move_domain::<Images>(home, ledger, floor, writes)
                .await
        } else {
            let returning = store.go_back::<Images>().await?;
            Images::prepare_return(store, &current).await?;
            store
                .return_together(vec![returning], ledger, Box::new(|_| Ok(())))
                .await
        }
    }
}

#[cfg(test)]
impl ImageReader {
    pub(in crate::store) async fn drill(
        store: &Store,
        ledger: &Ledger,
        home: &Path,
        floor: &Path,
        to_home: bool,
    ) -> Result<()> {
        Self::change(store, ledger, home, floor, to_home, &[IMAGES]).await
    }
}

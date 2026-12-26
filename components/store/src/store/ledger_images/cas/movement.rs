//! Offline only. Stop directory writers and the sweeper before taking the
//! snapshot. The SQL fence covers the collector's note, not filesystem I/O.
//! Reconcile an interrupted move by its generation. Neither an empty
//! directory nor a missing ledger identifies the authoritative generation.
use super::*;
use crate::ledger_format::IMAGES;
use crate::store::{StorageBackend, observed_sql as sql};
use ledger_place::{Back, Domain, DomainPlace, Place, Table};
use std::sync::Arc;

mod inventory;
mod settlement;

use inventory::{Inventory, stream};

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

fn visit_holders(db: &Connection, mut visit: impl FnMut(&str, &str) -> Result<()>) -> Result<()> {
    let mut stmt = db.prepare("SELECT holder,digest FROM core_objects WHERE domain='images'")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name = row.get_ref(0)?.as_str()?;
        let hash = row.get_ref(1)?.as_str()?;
        ensure!(digest(name)? == hash, "invalid image holder");
        visit(name, hash)?;
    }
    Ok(())
}

fn holders(db: &Connection) -> Result<Inventory> {
    Inventory::build(|index| {
        visit_holders(db, |name, _| {
            index.add(name)?;
            Ok(())
        })
    })
}

fn visit_names(dir: &Path, mut visit: impl FnMut(String) -> Result<()>) -> Result<()> {
    ensure!(
        fs::symlink_metadata(dir)?.is_dir(),
        "invalid image directory"
    );
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|name| anyhow::anyhow!("non-UTF-8 filename ({} bytes)", name.len()))?;
        if valid_artifact_name(&name) {
            ensure!(entry.file_type()?.is_file(), "invalid image file");
            visit(name)?;
        }
    }
    Ok(())
}

fn names(dir: &Path) -> Result<Vec<String>> {
    let mut names = Vec::new();
    visit_names(dir, |name| {
        names.push(name);
        Ok(())
    })?;
    names.sort();
    Ok(names)
}

fn holders_in_directory(dir: &Path) -> Result<Inventory> {
    Inventory::build(|index| {
        visit_names(dir, |name| {
            index.add(&name)?;
            Ok(())
        })
    })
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
    names: Inventory,
    #[serde(skip)]
    losses: serde_json::Value,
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

fn check_transcripts(
    tx: &Connection,
    mut contains: impl FnMut(&str) -> Result<bool>,
) -> Result<()> {
    if ledger_format::has_table(tx, "core_transcript_sessions")? {
        crate::store::transcripts::visit_images(tx, |name| {
            ensure!(contains(&name)?, "missing transcript image {name}");
            Ok(())
        })?;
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
        let choosing = CHOOSING.try_with(|()| ()).is_ok();
        let moving = mark
            .as_deref()
            .and_then(|s| s.strip_prefix("moving:"))
            .filter(|_| !choosing);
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
            let inventory = Inventory::build(|index| {
                let mut dirs = vec![&dir];
                if !returning && old != dir {
                    dirs.push(&old);
                }
                for source in dirs {
                    visit_names(source, |name| {
                        if !index.add(&name)? {
                            return Ok(());
                        }
                        if importing {
                            let bytes =
                                directory_read(source, &name)?.context("image disappeared")?;
                            let ledger = ledger.as_ref().context("missing image ledger")?;
                            pins.insert(name, ledger.cas().stage(&bytes)?);
                            #[cfg(test)]
                            hit("staged image")?;
                        } else {
                            let input = directory_file(source, &name)?;
                            if let Some(problem) =
                                settlement::observe(input, &name, std::io::sink())?
                            {
                                ensure!(choosing, "invalid image during transfer");
                                index.problem(&name, &problem)?;
                            }
                        }
                        Ok(())
                    })?;
                }
                Ok(())
            })?;
            Ok(Rows {
                names: inventory,
                losses: serde_json::Value::Null,
                pointer: (!importing).then_some(pointer),
                source: Source::Main(dir, old),
                pins: Arc::new(parking_lot::Mutex::new(Some(pins))),
            })
        })
        .await?
    }

    fn read(db: &Connection) -> Result<Rows> {
        let source = Source::Home(
            Path::new(db.path().context("ledger path")?)
                .parent()
                .context("Home directory")?
                .to_owned(),
        );
        let names = Inventory::build(|index| {
            visit_holders(db, |name, _| {
                index.add(name)?;
                if let Some(problem) =
                    settlement::observe(source.input(name)?, name, std::io::sink())?
                {
                    index.problem(name, &problem)?;
                }
                Ok(())
            })
        })?;
        let rows = Rows {
            names,
            losses: serde_json::Value::Null,
            pointer: None,
            source,
            pins: Arc::default(),
        };
        check_transcripts(db, |name| rows.names.contains(name))?;
        Ok(rows)
    }

    fn write(tx: &CoreTx<'_, Self>, rows: &Rows, _: i64) -> Result<()> {
        check_transcripts(tx, |name| rows.names.contains(name))?;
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
                        ensure!(rows.names.contains(name)?, "unexpected returned image");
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
            rows.names.visit(|name| {
                if existing.binary_search_by(|s| s.as_str().cmp(name)).is_err() {
                    output.write_object(
                        name,
                        &ledger.cas().read(&digest(name)?)?,
                        ArtifactCaller::Other,
                    )?;
                    directory_read(&path, name)?.context("missing returned image")?;
                }
                #[cfg(test)]
                hit("returned file")?;
                Ok(())
            })?;
            ensure!(
                holders_in_directory(&path)? == rows.names,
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
        holders(tx)?.visit(|name| tx.release(name))?;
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
        let inspect = move |db: &Connection| {
            let found = place(db)?;
            ensure!(found == expected, "image generation changed");
            if found.is_some() {
                ensure!(
                    ledger_format::required_reader(db)? >= Some(IMAGES),
                    "missing image format"
                );
            }
            let damage = if in_home {
                Images::read(db)?.names.damage
            } else {
                visit_holders(db, |_, _| anyhow::bail!("unowned image holders"))?;
                None
            };
            Ok((found, damage))
        };
        let (mark, damage) = if let Some(owner) = &home {
            owner.read::<Images, _>(inspect).await?
        } else {
            let ledger = ledger.clone();
            tokio::task::spawn_blocking(move || {
                ledger.read(|db| inspect(&*db.unchecked_transaction()?))
            })
            .await??
        };
        if let Some(damage) = damage {
            let receipt = store.last_choice::<Images>().await?.unwrap_or_default();
            if receipt["keep"] != "home"
                || receipt["missing_digest"] != damage
                || receipt["generation"].as_str()
                    != mark.as_deref().and_then(|m| m.strip_prefix("moved:"))
            {
                store
                    .close_domain::<Images>("missing or damaged images")
                    .await;
                anyhow::bail!("missing or damaged images");
            }
        }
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

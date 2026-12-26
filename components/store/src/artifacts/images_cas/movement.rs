//! Offline only. Stop directory writers and the sweeper before taking the
//! snapshot. The SQL fence covers the collector's note, not filesystem I/O.
//! Leave an interrupted move fenced for an operator. Neither an empty
//! directory nor a missing ledger identifies the authoritative generation.
use super::*;
use crate::actor_ledger::WriteClass;
use crate::ledger_format::IMAGES;

// The same reserved receipt namespace as the other Store moves.
fn main_mark(db: &Connection) -> Result<Option<String>> {
    Ok(db.query_row(
        "SELECT request_hash FROM agent_api_operations WHERE owner_user_id='matrix.moved'
         AND parent_session_id='' AND operation_id='images'", [], |r| r.get(0),
    ).optional()?)
}

fn note(db: &Connection, value: &str) -> Result<()> {
    db.execute(
        "INSERT INTO agent_api_operations
         (owner_user_id,parent_session_id,operation_id,request_hash,created_at_ms)
         VALUES('matrix.moved','','images',?,0)
         ON CONFLICT(owner_user_id,parent_session_id,operation_id)
         DO UPDATE SET request_hash=excluded.request_hash",
        [value],
    )?;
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
            WHEN {row}.key='{IN_USE}'{extra}
            BEGIN SELECT RAISE(ABORT,'images moved'); END"
            );
            (name, sql)
        })
}

fn check_fence(db: &Connection, active: bool) -> Result<()> {
    for (name, sql) in fences() {
        let stored: Option<String> = db
            .query_row(
                "SELECT sql FROM sqlite_schema WHERE type='trigger' AND name=?",
                [name],
                |r| r.get(0),
            )
            .optional()?;
        ensure!(stored == active.then_some(sql), "image fence disagrees");
    }
    Ok(())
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

// Run inside the same ledger transaction as the handoff. An unfinished
// transcript import cannot attest to its complete set of image names.
fn check_transcripts(db: &Connection) -> Result<()> {
    if !ledger_format::has_table(db, "core_transcript_sessions")? {
        return Ok(());
    }
    let incomplete: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_transcript_sessions WHERE importing)
         OR EXISTS(SELECT name FROM core_transcript_images
                   UNION SELECT name FROM core_transcript_inbox_images
                   EXCEPT SELECT holder FROM core_objects WHERE domain='images')",
        [], |row| row.get(0),
    )?;
    ensure!(!incomplete, "incomplete transcript image inventory");
    Ok(())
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

impl ImageReader {
    /// Compare both durable marks even on a first start with no pictures.
    pub fn open(main: &Connection, ledger: &Ledger, old: &Path) -> Result<Self> {
        let tx = main.unchecked_transaction()?;
        let mark = main_mark(&tx)?;
        let active = mark.as_deref().is_some_and(|m| m.starts_with("home:"));
        check_fence(&tx, active)?;
        ledger.read(|db| {
            let db = db.unchecked_transaction()?;
            ensure!(place(&db)? == mark, "image generations disagree");
            if mark.is_some() {
                ensure!(
                    ledger_format::required_reader(&db)? >= Some(IMAGES),
                    "missing image format"
                );
            }
            let rows = holders(&db)?;
            ensure!(active || rows.is_empty(), "unowned image holders");
            if active {
                check_transcripts(&db)?;
            }
            for hash in rows.values() {
                ledger.cas().read(hash)?;
            }
            Ok(())
        })?;
        let directory = match mark.as_deref() {
            None => old.to_owned(),
            Some(s) => {
                let (side, id) = s.split_once(':').context("invalid image mark")?;
                let (id, expected) = id.split_once(':').context("missing image inventory")?;
                let path = returned(old, id)?;
                match side {
                    "home" => {
                        ensure!(expected == "cas", "invalid image location");
                        old.to_owned()
                    },
                    "main" => {
                        let bytes = fs::read(path.join("manifest.json"))?;
                        ensure!(hex_sha256(&bytes) == expected, "returned inventory differs");
                        let manifest: Vec<String> = serde_json::from_slice(&bytes)?;
                        for name in manifest {
                            directory_read(&path, &name)?.context("missing returned image")?;
                        }
                        path
                    }
                    _ => anyhow::bail!("interrupted image move"),
                }
            }
        };
        Ok(Self {
            ledger: ledger.clone(),
            directory,
            mark,
            writes: ledger_format::WRITES,
        })
    }

    /// Move all published names, including ones in older transcripts. No
    /// installation or staging until a release enables the format.
    pub fn move_to_home(
        main: &mut Connection,
        ledger: &Ledger,
        old: &Path,
        floor: &Path,
    ) -> Result<()> {
        Self::change(
            main,
            ledger,
            old,
            floor,
            true,
            ledger_format::WRITES,
            |_| Ok(()),
        )
    }

    /// Materialize a new directory. The original is never a rollback target.
    pub fn give_back(
        main: &mut Connection,
        ledger: &Ledger,
        old: &Path,
        floor: &Path,
    ) -> Result<()> {
        Self::change(
            main,
            ledger,
            old,
            floor,
            false,
            ledger_format::WRITES,
            |_| Ok(()),
        )
    }

    /// Which directory a returned Store should open after the switch.
    pub fn main_directory(&self) -> Option<&Path> {
        (!self.in_home()).then_some(&self.directory)
    }

    pub(super) fn change(
        main: &mut Connection,
        ledger: &Ledger,
        old: &Path,
        floor: &Path,
        to_home: bool,
        writes: &'static [u32],
        step: impl Fn(&str) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        ensure!(
            writes.contains(&IMAGES) && ledger_format::reader_floor(floor) >= IMAGES,
            "image writer disabled or rollback_release_unverified"
        );
        let current = Self::open(main, ledger, old)?;
        ensure!(current.in_home() != to_home, "wrong image direction");
        ledger.install_core::<Images>()?;
        step("installed")?;
        let id = uuid::Uuid::new_v4().simple().to_string();
        let mut pins = BTreeMap::new();
        let rows = ledger.read(holders)?;
        let next = if to_home {
            for name in names(&current.directory)? {
                let bytes = directory_read(&current.directory, &name)?.context("missing image")?;
                pins.insert(name, ledger.cas().stage(&bytes)?);
                step("file")?;
            }
            format!("home:{id}:cas")
        } else {
            let path = returned(old, &id)?;
            fs::create_dir(&path)?;
            let directory = ArtifactStore::new(path.clone())?;
            for (name, hash) in &rows {
                directory.write_object(name, &ledger.cas().read(hash)?, ArtifactCaller::Other)?;
                step("file")?;
            }
            let manifest = path.join("manifest.json");
            let bytes = serde_json::to_vec(&rows.keys().collect::<Vec<_>>())?;
            fs::write(&manifest, &bytes)?;
            File::open(manifest)?.sync_all()?;
            File::open(&path)?.sync_all()?;
            File::open(path.parent().context("artifact parent")?)?.sync_all()?;
            format!("main:{id}:{}",hex_sha256(&bytes))
        };
        step("staged")?;
        let pending = format!("moving:{next}");
        let tx = main.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        ensure!(
            main_mark(&tx)? == current.mark,
            "main image generation changed"
        );
        if to_home {
            for (_, sql) in fences() {
                tx.execute_batch(&sql)?;
            }
        }
        check_fence(&tx, true)?;
        step("fence")?;
        note(&tx, &pending)?;
        tx.commit()?;
        step("pending")?;
        let floor = floor.to_owned();
        let target = next.clone();
        let step = ledger.write(WriteClass::Control, move |home| {
            home.core::<Images, _>(|tx| {
                ensure!(
                    place(tx)? == current.mark && holders(tx)? == rows,
                    "images changed during move"
                );
                ledger_format::mark_as(tx, &floor, IMAGES, writes)?;
                if to_home {
                    publish(tx, pins)?;
                    check_transcripts(tx)?;
                } else {
                    check_transcripts(tx)?;
                    for name in rows.keys() {
                        tx.release(name)?;
                    }
                }
                step("rows")?;
                tx.execute(
                    "INSERT OR REPLACE INTO core_images_place VALUES(1,?)",
                    [target],
                )?;
                step("generation")?;
                Ok(step)
            })
        })?;
        step("committed")?;
        let tx = main.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        ensure!(
            main_mark(&tx)?.as_ref() == Some(&pending),
            "lost image move mark"
        );
        check_fence(&tx, true)?;
        if !to_home {
            for (name, _) in fences() {
                tx.execute_batch(&format!("DROP TRIGGER {name}"))?;
            }
        }
        note(&tx, &next)?;
        step("confirm")?;
        tx.commit()?;
        step("finished")
    }
}

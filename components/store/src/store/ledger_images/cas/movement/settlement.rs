//! Offline choice for an image inventory. The shared form owns the evidence,
//! acceptance token, durable decision and commit order. A returned directory
//! belongs to Main. Its generation in the ledger is only a witness.
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    os::unix::fs::OpenOptionsExt as _,
    path::{Path, PathBuf},
};

use super::{
    ImageReader, Images, Rows, Source, Store, digest, directory_file, holders, sql, stream,
};
use crate::actor_ledger::{CoreTx, LocalCas};
use crate::store::ledger_place::{Keep, Settle};
use anyhow::{Context as _, Result};

fn preserve(rows: &Rows, directory: &Path) -> Result<()> {
    fs::create_dir(directory)?;
    rows.names.visit(|name| {
        let hash = digest(name)?;
        let input = match &rows.source {
            Source::Home(home) => LocalCas::reader(home).object(&hash)?,
            Source::Main(dir, old) => match directory_file(dir, name)? {
                Some(file) => file,
                None => directory_file(old, name)?.context("missing image during choice")?,
            },
        };
        let mut output = File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(directory.join(name))?;
        stream(input, &hash, &mut output)?;
        output.sync_all()?;
        Ok(())
    })?;
    File::open(directory)?.sync_all()?;
    Ok(())
}

impl Settle for Images {
    type With = ();
    const AFTER: &'static str = "The chosen inventory serves image URLs. The original directory remains readable. If Home has already returned its images, only Main owns files. The preview lists the first 64 missing URLs. Both full inventories are kept beside the choice.";

    fn join(mut kept: Rows, other: Option<&Rows>, (): &()) -> Result<Rows> {
        if let Some(pointer) = &mut kept.pointer {
            // A choice of Main keeps its own directory. Record exactly which
            // return it reconciled, including the absence of a return.
            pointer.witness.clone_from(&pointer.observed);
        }
        let mut missing = Vec::new();
        let mut count = 0_usize;
        if let Some(side) = other.filter(|side| side.names != kept.names) {
            side.names.visit(|name| {
                if !kept.names.contains(name)? {
                    count += 1;
                    if missing.len() < 64 {
                        missing.push(name.to_owned());
                    }
                }
                Ok(())
            })?;
        }
        kept.losses = json!({"images":missing, "total":count, "more":count > missing.len()});
        Ok(kept)
    }

    fn facts(rows: &Rows) -> Value {
        json!({"images": rows.names.count, "directory": rows.pointer})
    }

    fn loses(joined: &Rows, _: &[&Rows]) -> Value {
        joined.losses.clone()
    }

    fn save_copy(home: &Path, copy: Value, main: &Rows, there: &Rows) -> Result<PathBuf> {
        crate::store::ledger_place::copies::write_images(home, copy, |dir| {
            preserve(main, &dir.join("main"))?;
            preserve(there, &dir.join("home"))
        })
    }

    async fn change_main(db: &mut sqlx::SqliteConnection, rows: &Rows) -> Result<()> {
        let pointer = rows
            .pointer
            .as_ref()
            .context("missing main image inventory")?;
        sql::query(
            "INSERT INTO images_directory(singleton,directory,witness) VALUES(1,?,?)
             ON CONFLICT(singleton) DO UPDATE SET witness=excluded.witness",
        )
        .bind(&pointer.directory)
        .bind(&pointer.witness)
        .execute(db)
        .await?;
        Ok(())
    }

    fn clear(tx: &CoreTx<'_, Self>) -> Result<()> {
        holders(tx)?.visit(|name| tx.release(name))?;
        tx.execute("DELETE FROM core_images_moved", [])?;
        Ok(())
    }
}

impl ImageReader {
    /// Inspect both sides after open refused a restored pair.
    pub async fn doubt(store: &Store) -> Result<Option<Value>> {
        super::CHOOSING.scope((), store.doubt::<Images>(&())).await
    }

    /// Only an explicit offline choice with the current form's acceptance token.
    pub async fn settle(store: &Store, keep: Keep, accept: &str) -> Result<()> {
        super::CHOOSING
            .scope((), store.settle::<Images>(keep, accept, &()))
            .await
    }
}

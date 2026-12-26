//! Offline choice for an image inventory. The shared form owns the evidence,
//! acceptance token, durable decision and commit order. A returned directory
//! belongs to Main. Its generation in the ledger is only a witness.
use base64::Engine as _;
use serde_json::{Value, json};

use super::{ImageReader, Images, Rows, Source, Store, directory_read, holders, sql};
use crate::actor_ledger::{CoreTx, LocalCas};
use crate::store::ledger_place::{Keep, Settle};
use anyhow::{Context as _, Result};

impl Settle for Images {
    type With = ();
    const AFTER: &'static str = "The chosen inventory serves image URLs. The original directory remains readable. If Home has already returned its images, only Main owns files.";

    fn join(mut kept: Rows, _: Option<&Rows>, (): &()) -> Result<Rows> {
        if let Some(pointer) = &mut kept.pointer {
            // A choice of Main keeps its own directory. Record exactly which
            // return it reconciled, including the absence of a return.
            pointer.witness.clone_from(&pointer.observed);
        }
        Ok(kept)
    }

    fn facts(rows: &Rows) -> Value {
        json!({"images": rows.names.len(), "directory": rows.pointer})
    }

    fn loses(joined: &Rows, sides: &[&Rows]) -> Value {
        let missing: std::collections::BTreeSet<_> = sides
            .iter()
            .flat_map(|side| side.names.keys())
            .filter(|name| !joined.names.contains_key(*name))
            .collect();
        json!({"images": missing})
    }

    fn copy(rows: &Rows) -> Result<Value> {
        // The collector can reclaim released objects. Preserve their actual
        // bytes, once per digest, alongside the exact URL names.
        let mut objects = serde_json::Map::new();
        for (name, hash) in &rows.names {
            if objects.contains_key(hash) {
                continue;
            }
            let bytes = match &rows.source {
                Source::Home(home) => LocalCas::reader(home).read(hash)?,
                Source::Main(dir, old) => match directory_read(dir, name)? {
                    Some(bytes) => bytes,
                    None => directory_read(old, name)?.context("missing image during choice")?,
                },
            };
            objects.insert(
                hash.clone(),
                Value::String(base64::engine::general_purpose::STANDARD.encode(bytes)),
            );
        }
        Ok(json!({"inventory":rows,"base64":objects}))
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
        for name in holders(tx)?.keys() {
            tx.release(name)?;
        }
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

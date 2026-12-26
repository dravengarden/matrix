//! The operator chooses only while usage is closed. The acceptance token
//! identifies both generations and both sets of rows. A choice of Main first
//! leaves the token in the empty ledger, so an interrupted choice stays closed
//! and can be repeated against exactly the same Main.
use super::moving::{ASKED, RETURNED};
use super::*;
use crate::store::{
    agents::home::restored::Keep,
    ledger_place::{DROP_MARK, MARKS, PUT_MARK},
};

const CHOICE: &str = "usage.choice";

fn digest(value: &impl serde::Serialize) -> Result<String> {
    Ok(crate::digest::hex_sha256(&serde_json::to_vec(value)?))
}

fn facts(rows: &Rows) -> Result<Value> {
    Ok(
        json!({"events":rows.events.len(), "producers":rows.producers.len(),
        "execution":rows.execution.len(), "digest":digest(rows)?}),
    )
}

fn home_facts(db: &Connection) -> Result<Value> {
    if ledger_place::says(db, "core_usage_moved")?.is_none() {
        return Ok(Value::Null);
    }
    let generation: Option<String> = db
        .query_row("SELECT generation FROM core_usage_moved", [], |r| r.get(0))
        .optional()?;
    let witness: Option<(String, Option<String>)> = db
        .query_row(
            "SELECT prepared,returned FROM core_usage_witness",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let rows = Usage::read(db)?;
    if generation.is_none()
        && witness.is_none()
        && rows.events.is_empty()
        && rows.producers.is_empty()
        && rows.execution.is_empty()
    {
        return Ok(Value::Null);
    }
    let (prepared, returned) = witness.unwrap_or_default();
    Ok(
        json!({"generation":generation,"prepared":prepared,"returned":returned,"rows":facts(&rows)?}),
    )
}

impl Store {
    /// Compare closed copies without disclosing events, accounts or Machine IDs.
    ///
    /// # Errors
    /// If either file cannot be inspected.
    pub async fn usage_difference(&self, ledger: &Ledger) -> Result<Option<Value>> {
        if self.usage_place().await != DomainPlace::Lost {
            return Ok(None);
        }
        let mark = self.moved_mark::<Usage>().await?;
        let returned = self.mark(RETURNED).await?;
        let main =
            json!({"mark":mark,"returned":returned,"rows":facts(&Usage::read_main(self).await?)?});
        let look = ledger.clone();
        let home = tokio::task::spawn_blocking(move || {
            look.read(|db| {
                let tx = db.unchecked_transaction()?;
                if moving::check(&tx, mark.as_deref(), returned.as_deref()).is_ok() {
                    return Ok(None);
                }
                home_facts(&tx).map(Some)
            })
        })
        .await??;
        let Some(home) = home else { return Ok(None) };
        let prefix = format!("{}.", digest(&main)?);
        let mut accept = format!("{prefix}{}", digest(&home)?);
        if home["generation"].is_null()
            && home["prepared"] == home["returned"]
            && let Some(prior) = home["prepared"]
                .as_str()
                .and_then(|s| s.strip_prefix("keep-main:"))
            && prior.starts_with(&prefix)
            && ["events", "execution", "producers"]
                .iter()
                .all(|key| home["rows"][*key] == 0)
        {
            accept = prior.to_owned();
        }
        Ok(Some(
            json!({"main":main,"home":home,"accept":accept,"files":self.origins().report(),
            "warning":"The chosen rows replace the other copy. Events and producer watermarks unique to the other side are lost."}),
        ))
    }

    /// Confirm the exact copies shown by home-domains. A lost answer can be retried.
    ///
    /// # Errors
    /// Refuses stale choices, an unproved Home, or a release below the writer floor.
    pub async fn settle_usage(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: Option<&Path>,
        keep: Keep,
        accept: &str,
    ) -> Result<()> {
        let floor = floor.context("missing usage floor")?;
        let writes = self.moved.writes();
        ledger_place::may_move::<Usage>(floor, writes)?;
        let (side, target) = match keep {
            Keep::Main => ("main", DomainPlace::Main),
            Keep::Home => ("home", DomainPlace::Home),
        };
        let choice = format!("keep-{side}:{accept}");
        if self.usage_place().await == target
            && self.mark(CHOICE).await?.as_deref() == Some(&choice)
        {
            return Ok(());
        }
        let difference = self
            .usage_difference(ledger)
            .await?
            .context("usage copies do not differ")?;
        ensure!(
            difference["accept"] == accept,
            "usage changed; inspect both copies again"
        );
        self.fence_usage().await?;
        let seen = difference["home"].clone();
        let mark = match keep {
            Keep::Home => {
                self.machines_for_usage(ledger).await?;
                let generation = seen["generation"]
                    .as_str()
                    .context("the ledger has no moved usage")?;
                ensure!(
                    !generation.is_empty() && seen["prepared"] == generation,
                    "missing usage witness"
                );
                Some(format!("moved:{generation}"))
            }
            Keep::Main => {
                let install = ledger.clone();
                tokio::task::spawn_blocking(move || install.install_core::<Usage>()).await??;
                let receipt = choice.clone();
                let floor = floor.to_owned();
                ledger
                    .core::<Usage, _>(WriteClass::Control, move |tx| {
                        ensure!(home_facts(tx)? == seen, "usage ledger changed");
                        ledger_format::mark_as(tx, &floor, Usage::FORMAT, writes)?;
                        for table in Usage::TABLES {
                            tx.execute(&format!("DELETE FROM {table}"), [])?;
                        }
                        tx.execute(
                            "INSERT INTO core_usage_witness(singleton,prepared,returned)
                             VALUES(1,?1,?1) ON CONFLICT(singleton) DO UPDATE SET
                             prepared=excluded.prepared,returned=excluded.returned",
                            [receipt],
                        )?;
                        Ok(())
                    })
                    .await?;
                #[cfg(test)]
                crate::store::preferences::faults::hit("usage choice in ledger")?;
                None
            }
        };
        self.note_usage_choice(mark.as_deref(), &choice).await?;
        self.locate_usage(home, ledger).await?;
        Ok(())
    }

    async fn note_usage_choice(&self, mark: Option<&str>, choice: &str) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("usage requires SQLite")
        };
        let mut tx = sql::immediate(&db.pool, "usage::settle").await?;
        sql::query(DROP_MARK)
            .bind(MARKS)
            .bind(ASKED)
            .execute(&mut *tx)
            .await?;
        if let Some(mark) = mark {
            sql::query(PUT_MARK)
                .bind(MARKS)
                .bind(Usage::NAME)
                .bind(mark)
                .execute(&mut *tx)
                .await?;
        } else {
            // Dropping a moved mark also fires the ordinary return trigger.
            // Replace its receipt in this same transaction.
            sql::query(DROP_MARK)
                .bind(MARKS)
                .bind(Usage::NAME)
                .execute(&mut *tx)
                .await?;
            sql::query(PUT_MARK)
                .bind(MARKS)
                .bind(RETURNED)
                .bind(choice)
                .execute(&mut *tx)
                .await?;
        }
        sql::query(PUT_MARK)
            .bind(MARKS)
            .bind(CHOICE)
            .bind(choice)
            .execute(&mut *tx)
            .await?;
        #[cfg(test)]
        crate::store::preferences::faults::hit("before usage choice commit")?;
        sql::commit(tx).await?;
        #[cfg(test)]
        crate::store::preferences::faults::hit("after usage choice commit")?;
        Ok(())
    }
}

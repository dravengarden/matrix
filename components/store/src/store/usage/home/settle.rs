//! Usage is observational. Choosing a side keeps its producer sequence,
//! events and execution pins together. Never synthesize an acknowledgement.
use super::*;
use crate::store::{Keep, ledger_place::Settle};

fn lost(kept: &[Value], other: &[Value], keys: &[&str]) -> Vec<Value> {
    // Both readers order by the primary key. Include changed rows under the
    // same key, without publishing request, session or account fingerprints.
    let index = |row: &Value| {
        keys.iter()
            .map(|key| row[*key].to_string())
            .collect::<Vec<_>>()
    };
    let known: std::collections::BTreeMap<_, _> = kept.iter().map(|r| (index(r), r)).collect();
    other
        .iter()
        .filter(|row| known.get(&index(row)) != Some(row))
        .map(|row| {
            Value::Object(
                keys.iter()
                    .map(|key| ((*key).into(), row[*key].clone()))
                    .collect(),
            )
        })
        .collect()
}

impl Settle for Usage {
    type With = ();
    const AFTER: &'static str = "The selected events, producer sequences and execution Machines stay together. The evidence file keeps counts only. This choice acknowledges no batch.";

    fn join(kept: Rows, _: Option<&Rows>, (): &()) -> Result<Rows> {
        Ok(kept)
    }

    fn facts(rows: &Rows) -> Value {
        json!({"events":rows.events.len(),"producers":rows.producers.len(),"execution":rows.execution.len()})
    }

    fn loses(joined: &Rows, sides: &[&Rows]) -> Value {
        Value::Array(sides.iter().map(|side|json!({
            "events":lost(&joined.events,&side.events,&["machine_id","producer_id","sequence"]),
            "producers":lost(&joined.producers,&side.producers,&["machine_id","producer_id"]),
            "execution":lost(&joined.execution,&side.execution,&["account"])
        })).collect())
    }

    // Event bodies hold fingerprints. Copies outlive the retention purge.
    fn copy(rows: &Rows) -> Result<Value> {
        Ok(Self::facts(rows))
    }

    fn change_main(
        _: &mut sqlx::SqliteConnection,
        _: &Rows,
    ) -> impl Future<Output = Result<()>> + Send {
        std::future::ready(Err(anyhow::anyhow!(
            "usage keeps the selected rows unchanged"
        )))
    }

    fn clear(tx: &CoreTx<'_, Self>) -> Result<()> {
        tx.execute_batch(
            "DELETE FROM core_usage_events;
            DELETE FROM core_usage_producers;
            DELETE FROM core_usage_execution;
            DELETE FROM core_usage_moved;
            DELETE FROM core_usage_witness;",
        )?;
        Ok(())
    }
}

impl Store {
    /// Show both sides and the digest for the local Operator.
    pub async fn usage_doubt(&self) -> Result<Option<Value>> {
        self.doubt::<Usage>(&()).await
    }

    /// Accept only the pair the Operator inspected. Keep collectors closed
    /// until the selected rows and the Machines prerequisite are proven.
    pub async fn settle_usage(&self, keep: Keep, accept: &str) -> Result<()> {
        ensure!(
            self.moved.writes().contains(&Usage::FORMAT),
            "usage settlement is dark"
        );
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("usage requires SQLite")
        };
        let ledger = self.moved.usage.opened();
        let home = self.moved.usage.looked();
        if keep == Keep::Home {
            self.machines_for_usage(ledger.as_ref().context("missing usage ledger")?)
                .await?;
        }
        self.settle::<Usage>(keep, accept, &()).await?;
        if keep == Keep::Main {
            // An older Main may lack the receipt for an already empty Home.
            // If killed before this repair the next start still refuses.
            let receipt = match &ledger {
                Some(ledger) => moving::returned(ledger).await?,
                None => None,
            };
            self.set_mark(moving::RETURNED, receipt.as_deref()).await?;
            *db.usage.write() = access::Access::Main;
        } else {
            self.locate_usage(
                &home.context("missing usage Home")?,
                &ledger.context("missing usage ledger")?,
            )
            .await?;
        }
        Ok(())
    }
}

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

// Stored events contain integer counters and flags, nulls, identifiers,
// labels and fingerprints. Refuse unexpected payloads instead of redacting
// them and then discarding the only complete record.
fn evidence_value(value: &Value) -> bool {
    let Some(text) = value.as_str() else {
        return value.is_null() || value.is_i64();
    };
    let lower = text.to_ascii_lowercase();
    text.len() <= 128
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./:+".contains(&b))
        && ![
            "bearer:",
            "password:",
            "secret:",
            "token:",
            "api_key:",
            "api-key:",
            "sk-",
            "cow_",
            "ghp_",
            "github_pat_",
            "-----begin",
            "://",
        ]
        .iter()
        .any(|prefix| lower.contains(prefix))
}

impl Settle for Usage {
    type With = ();
    const AFTER: &'static str = "The selected events, producer sequences and execution Machines stay together. Before the choice, a private evidence file keeps all events from both sides for 30 days. Only the selected events count. This choice acknowledges no batch.";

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

    // The shared writer labels the two copies and syncs them before noting
    // the choice. Do not export execution accounts or arbitrary ledger JSON.
    fn copy(rows: &Rows) -> Result<Value> {
        let columns: Vec<_> = PROVIDER_USAGE_COLUMNS.split(',').map(str::trim).collect();
        for event in &rows.events {
            let fields = event.as_object().context("invalid usage evidence")?;
            ensure!(
                fields.len() == columns.len()
                    && columns.iter().all(|name| fields.contains_key(*name))
                    && fields.values().all(evidence_value),
                "cannot safely retain a complete usage event"
            );
        }
        let mut copy = Self::facts(rows);
        copy["events"] = serde_json::to_value(&rows.events)?;
        Ok(copy)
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

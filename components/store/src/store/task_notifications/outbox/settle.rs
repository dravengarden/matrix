//! A restore cannot prove that an unexpanded occurrence was never sent.
//! Keep its payload and key, but require a human to reconcile it.
use super::{rows::Rows, *};
use crate::store::{Keep, ledger_place::Settle, session_lineage::purge_list::SessionRows};
use serde_json::{Value, json};
use std::collections::BTreeSet;

// Outside the range of real audience timestamps, including the epoch.
pub(super) const UNCERTAIN: i64 = -1;

// Both readers use SQLite key order. A stable sort keeps the chosen side
// first for equal keys, including a receipt with a different payload.
fn retain_missing(kept: &mut Vec<Value>, other: &[Value], key: &str) {
    kept.extend_from_slice(other);
    kept.sort_by(|a, b| a[key].as_str().cmp(&b[key].as_str()));
    kept.dedup_by(|a, b| a[key] == b[key]);
}

impl Rows {
    pub(super) async fn missing_sessions(
        &self,
        store: &Store,
    ) -> Result<(BTreeSet<String>, BTreeSet<String>)> {
        let (mut absent_ids, mut purged_ids) = (BTreeSet::new(), BTreeSet::new());
        let mut ids = BTreeSet::new();
        for row in &self.intents {
            ids.insert(
                row["session_id"]
                    .as_str()
                    .context("intent without session")?,
            );
        }
        for row in &self.receipts {
            ids.insert(
                row["parent_session_id"]
                    .as_str()
                    .context("receipt without parent")?,
            );
            if row["execution_kind"] == "delegation" {
                ids.insert(
                    row["execution_id"]
                        .as_str()
                        .context("receipt without child")?,
                );
            }
        }
        let query = "SELECT value, NOT EXISTS(SELECT 1 FROM sessions WHERE id = ids.value),
            EXISTS(SELECT 1 FROM session_purges WHERE session_id = ids.value)
            FROM json_each(?) ids";
        let found: Vec<(String, bool, bool)> = sql::query_as(query)
            .bind(serde_json::to_string(&ids)?)
            .fetch_all(&store.sqlite().pool)
            .await?;
        for (id, absent, purged) in found {
            if absent {
                absent_ids.insert(id.clone());
            }
            if purged {
                purged_ids.insert(id);
            }
        }
        Ok((absent_ids, purged_ids))
    }

    // Only the rows read_main can read belong in the active set.
    pub(super) fn take_excluded(&mut self) -> Self {
        let absent = std::mem::take(&mut self.absent);
        let purged = std::mem::take(&mut self.purged);
        let mut excluded = Self::default();
        if !absent.is_empty() || !purged.is_empty() {
            excluded.intents = self
                .intents
                .extract_if(.., |row| {
                    row["session_id"]
                        .as_str()
                        .is_some_and(|id| absent.contains(id))
                })
                .collect();
            excluded.receipts = self
                .receipts
                .extract_if(.., |row| {
                    row["parent_session_id"]
                        .as_str()
                        .is_some_and(|id| absent.contains(id))
                        || (row["execution_kind"] == "delegation"
                            && row["execution_id"]
                                .as_str()
                                .is_some_and(|id| purged.contains(id)))
                })
                .collect();
        }
        excluded
    }
}

impl Settle for Outbox {
    type With = Option<String>;
    const AFTER: &'static str = "Choosing Main leaves rows of missing sessions and purged delegations in the evidence copy. Unexpanded pending occurrences stay on hold for inspection. If Home is older than Main, notifications for events and completed or failed calls that Main handed to Home and acknowledged after that backup can be missing from both outboxes. Neither choice recovers them. No push or route is dispatched by a choice.";

    async fn prepare_home(store: &Store) -> Result<()> {
        handover::prepare(&store.sqlite().pool).await
    }

    async fn read_main_for_choice(store: &Store, home: Option<&Rows>) -> Result<Rows> {
        let mut main = Self::read_main(store).await?;
        let Some(home) = home else { return Ok(main) };
        (main.absent, main.purged) = home.missing_sessions(store).await?;
        Ok(main)
    }

    fn join(mut kept: Rows, other: Option<&Rows>, returned: &Self::With) -> Result<Rows> {
        if let Some(other) = other {
            retain_missing(&mut kept.intents, &other.intents, "dedupe_key");
            retain_missing(&mut kept.receipts, &other.receipts, "execution_id");
        }
        // The shared choice already saves both originals before changing either.
        kept.take_excluded();
        kept.returned.clone_from(returned);
        for row in &mut kept.intents {
            if row["state"] == "pending" && row["expanded_at_ms"].is_null() {
                row["expanded_at_ms"] = json!(UNCERTAIN);
            }
        }
        Ok(kept)
    }

    fn facts(rows: &Rows) -> Value {
        json!({
            "intents": rows.intents.iter().map(|row| json!({
                "key":row["dedupe_key"], "state":row["state"],
                "uncertain":row["expanded_at_ms"] == UNCERTAIN,
            })).collect::<Vec<_>>(),
            "receipts": rows.receipts.iter().map(|row| &row["execution_id"]).collect::<Vec<_>>(),
        })
    }

    fn loses(joined: &Rows, sides: &[&Rows]) -> Value {
        let intents = sides
            .iter()
            .flat_map(|rows| &rows.intents)
            .filter(|row| !joined.intents.contains(row))
            .map(|row| &row["dedupe_key"]);
        let routes = sides
            .iter()
            .flat_map(|rows| &rows.receipts)
            .filter(|row| !joined.receipts.contains(row))
            .map(|row| &row["execution_id"]);
        json!({"intents":intents.collect::<Vec<_>>(), "receipts":routes.collect::<Vec<_>>()})
    }

    async fn change_main(db: &mut sqlx::SqliteConnection, rows: &Rows) -> Result<()> {
        for table in rows.evidence() {
            table.insert_missing(db).await?;
        }
        sql::query("UPDATE notification_intents SET expanded_at_ms=? WHERE state='pending' AND expanded_at_ms IS NULL")
            .bind(UNCERTAIN).execute(&mut *db).await?;
        if sql::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='outbox_owed')",
        )
        .fetch_one(&mut *db)
        .await?
        {
            sql::query("DELETE FROM outbox_owed")
                .execute(&mut *db)
                .await?;
        }
        sql::query(RETURN_TABLE).execute(&mut *db).await?;
        sql::query("DELETE FROM outbox_returned")
            .execute(&mut *db)
            .await?;
        if let Some(id) = &rows.returned {
            sql::query("INSERT INTO outbox_returned VALUES(1,?)")
                .bind(id)
                .execute(db)
                .await?;
        }
        Ok(())
    }

    fn clear(tx: &CoreTx<'_, Self>) -> Result<()> {
        for table in Self::TABLES {
            tx.execute(&format!("DELETE FROM {table}"), [])?;
        }
        Ok(())
    }
}

impl SessionRows for Outbox {
    fn sessions(db: &Connection) -> Result<Vec<String>> {
        let mut query = db.prepare(
            "SELECT session_id FROM core_outbox_intents
            UNION SELECT parent_session_id FROM core_outbox_routes
            UNION SELECT execution_id FROM core_outbox_routes WHERE execution_kind='delegation'",
        )?;
        Ok(query
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn forget(tx: &CoreTx<'_, Self>, session: &str) -> Result<()> {
        tx.execute(
            "DELETE FROM core_outbox_intents WHERE session_id=?",
            [session],
        )?;
        tx.execute(
            "DELETE FROM core_outbox_routes WHERE parent_session_id=?1
            OR (execution_kind='delegation' AND execution_id=?1)",
            [session],
        )?;
        Ok(())
    }
}

impl Store {
    async fn outbox_witness(&self) -> Result<Option<String>> {
        let Some(ledger) = Outbox::place(self).opened() else {
            return Ok(None);
        };
        tokio::task::spawn_blocking(move || {
            ledger.read(|db| {
                if says(db, "core_outbox_returned")?.is_some() {
                    last_return(db)
                } else {
                    Ok(None)
                }
            })
        })
        .await?
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn locate_outbox_for_test(&self, path: &Path) -> Result<()> {
        self.moved.write_formats(&[Outbox::FORMAT]);
        self.locate_domain::<Outbox>(Some(path.to_owned())).await
    }

    pub async fn outbox_difference(&self) -> Result<Option<Value>> {
        self.doubt::<Outbox>(&self.outbox_witness().await?).await
    }

    pub async fn settle_outbox(&self, keep: Keep, accept: &str) -> Result<()> {
        ensure!(
            self.moved.writes().contains(&Outbox::FORMAT),
            "rollback_release_unverified"
        );
        self.settle::<Outbox>(keep, accept, &self.outbox_witness().await?)
            .await
    }
}

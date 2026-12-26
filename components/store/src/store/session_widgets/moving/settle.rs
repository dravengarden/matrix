//! The chosen session documents and decisions survive. A pending click may
//! already have reached the queue on the missing timeline.
use serde_json::{Value, json};

use super::{Back, CoreTx, Data, Result, Rows, Store, WidgetTables, sql};
use crate::store::ledger_place::{Keep, Settle};

/// Identify rows without showing document bodies, choices or prompt text.
fn describe(data: &Data) -> Value {
    let documents = data.documents.iter().map(|row| {
        json!({"session": row.session_id, "widget": row.widget_id, "revision": row.revision,
            "lost": row.lost_object.is_some(), "state_version": row.state_version,
            "cleared": row.cleared, "closed": row.closed})
    });
    let clicks = data.clicks.iter().map(|row| {
        json!({"session": row.session_id, "widget": row.widget_id, "cmid": row.cmid,
            "retired": row.retired, "delivery_settled": row.delivery_settled})
    });
    json!({"clears": data.clears, "documents": documents.collect::<Vec<_>>(),
        "clicks": clicks.collect::<Vec<_>>()})
}

impl Settle for WidgetTables {
    type With = ();

    const AFTER: &'static str = concat!(
        "The chosen widgets and decisions remain. Lost documents become closed notices. ",
        "Delivery of pending clicks is uncertain. ",
        "Matrix will not send them automatically. Check the conversation before sending a new prompt."
    );

    fn join(mut kept: Rows, _other: Option<&Rows>, (): &()) -> Result<Rows> {
        kept.close_lost();
        for click in &mut kept.data.clicks {
            click.delivery_settled = true;
        }
        Ok(kept)
    }

    fn facts(rows: &Rows) -> Value {
        describe(&rows.data)
    }

    fn loses(joined: &Rows, sides: &[&Rows]) -> Value {
        // Compare full rows so a replacement under the same ID also appears.
        let mut gone = Data::default();
        for side in sides {
            let data = &side.data;
            gone.clears.extend(
                data.clears
                    .iter()
                    .filter(|row| !joined.data.clears.contains(row))
                    .cloned(),
            );
            gone.documents.extend(
                data.documents
                    .iter()
                    .filter(|row| !joined.data.documents.contains(row))
                    .cloned(),
            );
            gone.clicks.extend(
                data.clicks
                    .iter()
                    .filter(|row| !joined.data.clicks.contains(row))
                    .cloned(),
            );
        }
        describe(&gone)
    }

    // The only change made by join. The shared transaction compares the result.
    async fn change_main(db: &mut sqlx::SqliteConnection, _rows: &Rows) -> Result<()> {
        sql::query(
            "UPDATE session_widget_interactions SET delivery_settled=1 WHERE delivery_settled=0",
        )
        .execute(db)
        .await?;
        Ok(())
    }

    fn clear(tx: &CoreTx<'_, Self>) -> Result<()> {
        Self::before_clear(tx)?;
        for table in Self::TABLES {
            tx.execute(&format!("DELETE FROM {table}"), [])?;
        }
        Ok(())
    }
}

impl Store {
    /// The shared restore form, if ownership is uncertain.
    ///
    /// # Errors
    /// When the Store cannot be read.
    pub async fn widgets_doubt(&self) -> Result<Option<Value>> {
        self.doubt::<WidgetTables>(&()).await
    }

    /// Keep the chosen side of the widget domain after a restore.
    ///
    /// # Errors
    /// When the evidence changed, the domain is available, or a write fails.
    pub async fn settle_widgets(&self, keep: Keep, accept: &str) -> Result<()> {
        self.settle::<WidgetTables>(keep, accept, &()).await
    }
}

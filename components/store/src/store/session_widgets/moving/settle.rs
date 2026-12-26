//! The chosen session documents and decisions survive. A pending click may
//! already have reached the queue on the missing timeline.
use serde_json::{Value, json};

use super::{Back, CoreTx, Result, Row, Rows, Store, WidgetTables, sql};
use crate::store::ledger_place::{Keep, Settle};

// A restored moving mark alone does not authorize staging or pinning new Objects.
tokio::task_local! { pub(super) static CHOOSING: (); }

/// Identify rows without showing document bodies, choices or prompt text.
fn describe(sides: &[&Rows], kept: Option<&Rows>) -> Result<Value> {
    let mut clears = Vec::new();
    let mut documents = Vec::new();
    let mut clicks = Vec::new();
    let mut total = 0_usize;
    for side in sides {
        side.visit(|row, _| {
            if let Some(kept) = kept
                && kept.contains(&row)?
            {
                return Ok(());
            }
            total += 1;
            match row {
                Row::Clear(clear) if clears.len() < 64 => clears.push(clear),
                Row::Document(row) if documents.len() < 64 => documents.push(json!({
                    "session": row.session_id, "widget": row.widget_id, "revision": row.revision,
                    "lost": row.lost_object.is_some() || row.damaged_main(), "state_version": row.state_version,
                    "cleared": row.cleared, "closed": row.closed})),
                Row::Click(row) if clicks.len() < 64 => clicks.push(json!({
                    "session": row.session_id, "widget": row.widget_id, "cmid": row.cmid,
                    "retired": row.retired, "delivery_settled": row.delivery_settled})),
                _ => {}
            }
            Ok(())
        })?;
    }
    Ok(
        json!({"clears": clears, "documents":documents, "clicks":clicks, "total":total,
        "more":total > clears.len()+documents.len()+clicks.len()}),
    )
}

impl Settle for WidgetTables {
    type With = ();

    const AFTER: &'static str = concat!(
        "The chosen widgets and decisions remain. Lost Objects become closed notices. Damaged Main text stays intact until import. ",
        "The preview shows up to 64 rows per table. Full rows are kept beside the choice. ",
        "Delivery of pending clicks is uncertain. ",
        "Matrix will not send them automatically. Check the conversation before sending a new prompt."
    );

    fn join(kept: Rows, other: Option<&Rows>, (): &()) -> Result<Rows> {
        let mut joined = kept.transformed(true)?;
        let sides = [Some(&kept), other]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        joined.losses = describe(&sides, Some(&joined))?;
        Ok(joined)
    }

    fn facts(rows: &Rows) -> Value {
        describe(&[rows], None).unwrap_or_else(|error| json!({"error":error.to_string()}))
    }

    fn loses(joined: &Rows, _: &[&Rows]) -> Value {
        joined.losses.clone()
    }

    fn save_copy(
        home: &std::path::Path,
        copy: Value,
        main: &Rows,
        there: &Rows,
    ) -> Result<std::path::PathBuf> {
        crate::store::ledger_place::copies::archive_copy(home, copy, |dir| {
            main.save(&dir.join("main.jsonl"))?;
            there.save(&dir.join("home.jsonl"))
        })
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
        Self::release(tx)?;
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
        CHOOSING.scope((), self.doubt::<WidgetTables>(&())).await
    }

    /// Keep the chosen side of the widget domain after a restore.
    ///
    /// # Errors
    /// When the evidence changed, the domain is available, or a write fails.
    pub async fn settle_widgets(&self, keep: Keep, accept: &str) -> Result<()> {
        CHOOSING
            .scope((), self.settle::<WidgetTables>(keep, accept, &()))
            .await
    }
}

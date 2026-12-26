use super::*;
use crate::store::session_lineage::purge_list::SessionRows;
use rusqlite::OptionalExtension as _;

// A pending operation may already have reached its Machine. Never turn a
// snapshot into a reason to dispatch, including on return to an older reader.
pub(super) fn hold(value: &mut Value) -> Result<()> {
    for target in value["targets"]
        .as_array_mut()
        .context("missing logout targets")?
    {
        match target["state"].as_str() {
            Some("pending") => {
                target["state"] = json!("unconfirmed");
                target["dispatched"] = json!(true);
            }
            Some("signed_out" | "failed" | "cancelled" | "unconfirmed") => {}
            _ => anyhow::bail!("unknown logout outcome"),
        }
    }
    Ok(())
}

fn freeze(rows: &mut Rows) -> Result<()> {
    for (key, text, _, _) in rows {
        if key.starts_with(LOGOUT) {
            let mut record: Value = serde_json::from_str(text)?;
            let before = record.clone();
            hold(&mut record)?;
            if record != before {
                *text = serde_json::to_string(&record)?;
            }
        }
    }
    Ok(())
}

impl Settle for Tables {
    type With = ();
    const AFTER: &'static str = "All defaults follow the chosen side together. Pending logouts become unconfirmed and are never retried. The historical cutoff is copied, never recalculated.";

    fn join(mut kept: Rows, other: Option<&Rows>, (): &()) -> Result<Rows> {
        // An older copy may predate a logout or the first anchor. Never erase
        // that evidence. An unresolved logout takes precedence over a stale answer.
        for row in other.into_iter().flatten() {
            if row.0 != SINCE && !row.0.starts_with(LOGOUT) {
                continue;
            }
            match kept.binary_search_by(|r| r.0.cmp(&row.0)) {
                Err(i) => kept.insert(i, row.clone()),
                Ok(i) if row.0.starts_with(LOGOUT) && uncertain(row)? && !uncertain(&kept[i])? => {
                    kept[i].clone_from(row);
                }
                Ok(_) => {}
            }
        }
        freeze(&mut kept)?;
        Ok(kept)
    }

    fn facts(rows: &Rows) -> Value {
        json!({"settings":rows.len(),"logout_records":rows.iter().filter(|r|r.0.starts_with(LOGOUT)).count(),
               "cutoff":rows.iter().find(|r|r.0==SINCE).map(|r|&r.1)})
    }

    fn loses(joined: &Rows, sides: &[&Rows]) -> Value {
        json!({"replaced":sides.iter().flat_map(|side|side.iter()).filter(|r| !joined.contains(r)).count()})
    }

    async fn change_main(db: &mut sqlx::SqliteConnection, rows: &Rows) -> Result<()> {
        sql::query(concat!("DELETE FROM settings WHERE ", owned!("key")))
            .execute(&mut *db)
            .await?;
        for (key, value, revision, at) in rows {
            sql::query(
                "INSERT INTO settings(key,value,revision,updated_at_ms) VALUES($1,$2,$3,$4)",
            )
            .bind(key)
            .bind(value)
            .bind(revision)
            .bind(at)
            .execute(&mut *db)
            .await?;
        }
        Ok(())
    }

    fn clear(tx: &CoreTx<'_, Self>) -> Result<()> {
        tx.execute("DELETE FROM core_retained_settings", [])?;
        tx.execute("DELETE FROM core_retained_moved", [])?;
        Ok(())
    }
}

fn uncertain(row: &Row) -> Result<bool> {
    let record: Value = serde_json::from_str(&row.1)?;
    Ok(record["targets"]
        .as_array()
        .context("missing logout targets")?
        .iter()
        .any(|t| matches!(t["state"].as_str(), Some("pending" | "unconfirmed"))))
}

impl Return for Tables {
    async fn write_main(store: &Store, mut rows: Rows) -> Result<()> {
        let old = Self::read_main(store).await?;
        let original = rows.clone();
        freeze(&mut rows)?;
        ensure!(
            rows.iter().any(|r| r.0 == SINCE),
            "missing historical cutoff"
        );
        if rows != old || rows != original {
            let home = Self::place(store).looked().context("missing Home")?;
            let copy = json!({"domain":Self::NAME,"at_ms":chrono::Utc::now().timestamp_millis(),
                "main":old,"home":original});
            tokio::task::spawn_blocking(move || write_copy(&home, Self::NAME, copy)).await??;
        }
        transfer::settle::give_back::<Self>(store, rows).await
    }

    async fn check_main(store: &Store, mut rows: Rows) -> Result<()> {
        freeze(&mut rows)?;
        ensure!(
            Self::read_main(store).await? == rows,
            "settings changed during return"
        );
        Ok(())
    }

    fn clear(tx: &CoreTx<'_, Self>) -> Result<()> {
        tx.execute("INSERT OR REPLACE INTO core_retained_returned SELECT singleton,generation FROM core_retained_moved",[])?;
        <Self as Settle>::clear(tx)
    }
}

fn clocks(db: &Connection) -> Result<BTreeMap<String, i64>> {
    let text: Option<String> = db
        .query_row(
            "SELECT value FROM core_retained_settings WHERE key=?",
            [DORMANT],
            |row| row.get(0),
        )
        .optional()?;
    Ok(text
        .map(|s| serde_json::from_str(&s))
        .transpose()?
        .unwrap_or_default())
}

// The setting itself is global, so keep DELETE fenced even after the move.
// A session purge removes only its entry in the authoritative map.
impl SessionRows for Tables {
    fn sessions(db: &Connection) -> Result<Vec<String>> {
        Ok(clocks(db)?.into_keys().collect())
    }
    fn forget(tx: &CoreTx<'_, Self>, session: &str) -> Result<()> {
        let mut map = clocks(tx)?;
        if map.remove(session).is_some() {
            tx.execute(
                "UPDATE core_retained_settings SET value=?, revision=revision+1 WHERE key=?",
                params![serde_json::to_string(&map)?, DORMANT],
            )?;
        }
        Ok(())
    }
}

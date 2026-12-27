//! The shared move owns the fences, marks, restore epoch and generation.
//! One transaction per side covers all three groups.
use super::*;
use crate::store::ledger_place::{DROP_MARK, MARKS, PUT_MARK};
use rusqlite::types::Value as Cell;
use sqlx::SqliteConnection;

fn decode(raw: &str) -> Result<Vec<Value>> {
    serde_json::from_str(raw).context("invalid registry row")
}

async fn collect(db: &mut SqliteConnection) -> Result<Rows> {
    let mut rows = Rows::new();
    for table in TABLES {
        let select = table.select(table.name);
        let raw: Vec<String> = sql::query_scalar(&select).fetch_all(&mut *db).await?;
        let mut all = raw.iter().map(|s| decode(s)).collect::<Result<Vec<_>>>()?;
        all.sort_by_cached_key(|r| table.key(r));
        rows.insert(table.name.into(), all);
    }
    Ok(rows)
}

pub(super) async fn main(store: &Store) -> Result<Rows> {
    let db = store.sqlite();
    let mut tx = sql::begin(&db.pool).await?;
    let rows = collect(&mut tx).await?;
    sql::commit(tx).await?;
    Ok(rows)
}

pub(super) fn read(db: &Connection) -> Result<Rows> {
    let mut rows = Rows::new();
    for table in TABLES {
        let mut stmt = db.prepare(&table.select(&table.ledger()))?;
        let mut query = stmt.query([])?;
        let mut all = Vec::new();
        while let Some(row) = query.next()? {
            all.push(decode(&row.get::<_, String>(0)?)?);
        }
        all.sort_by_cached_key(|r| table.key(r));
        rows.insert(table.name.into(), all);
    }
    Ok(rows)
}

fn cell(value: &Value) -> Result<Cell> {
    match value {
        Value::Null => Ok(Cell::Null),
        Value::String(text) => Ok(Cell::Text(text.clone())),
        _ => Ok(Cell::Integer(
            value.as_i64().context("invalid registry integer")?,
        )),
    }
}

pub(super) fn write(tx: &CoreTx<'_, Tables>, rows: &Rows, at_ms: i64) -> Result<()> {
    for table in TABLES {
        let mut add = tx.prepare(&table.insert(&table.ledger()))?;
        for row in &rows[table.name] {
            let values = row.iter().map(cell).collect::<Result<Vec<_>>>()?;
            add.execute(rusqlite::params_from_iter(values))?;
        }
    }
    #[cfg(test)]
    crate::store::preferences::faults::hit("inside registry import")?;
    tx.execute(
        "INSERT INTO core_account_registry_moved(singleton,at_ms) VALUES(1,?)",
        [at_ms],
    )?;
    Ok(())
}

pub(super) fn clear(tx: &CoreTx<'_, Tables>) -> Result<()> {
    for table in TABLES.iter().rev() {
        tx.execute(
            &format!("DELETE FROM core_account_registry_{}", table.suffix()),
            [],
        )?;
    }
    #[cfg(test)]
    crate::store::preferences::faults::hit("inside registry clear")?;
    tx.execute("DELETE FROM core_account_registry_moved", [])?;
    Ok(())
}

pub(super) fn without_supply(db: &Connection) -> Result<()> {
    if crate::file_origin::has_table(db, "core_dispatch_moved")? {
        let moved: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM core_dispatch_moved)",
            [],
            |r| r.get(0),
        )?;
        ensure!(!moved, "return dispatch before the account registry");
    }
    if crate::file_origin::has_table(db, "core_supply_moved")? {
        let moved: bool =
            db.query_row("SELECT EXISTS(SELECT 1 FROM core_supply_moved)", [], |r| {
                r.get(0)
            })?;
        ensure!(!moved, "return Supply before the account registry");
    }
    Ok(())
}

pub(super) async fn replace(db: &mut SqliteConnection, rows: &Rows) -> Result<()> {
    for table in TABLES.iter().rev() {
        sql::query(&format!("DELETE FROM {}", table.name))
            .execute(&mut *db)
            .await?;
    }
    #[cfg(test)]
    crate::store::preferences::faults::hit("inside registry replacement")?;
    for table in TABLES {
        let insert = table.insert(table.name);
        for row in &rows[table.name] {
            let mut query = sql::query(&insert);
            for value in row {
                query = match value {
                    Value::Null => query.bind(None::<String>),
                    Value::String(text) => query.bind(text.as_str()),
                    _ => query.bind(value.as_i64().context("invalid registry integer")?),
                };
            }
            query.execute(&mut *db).await?;
        }
    }
    ensure!(
        collect(db).await? == *rows,
        "registry rows differ after return"
    );
    Ok(())
}

pub(super) async fn return_rows(store: &Store, rows: &Rows) -> Result<()> {
    ensure!(
        store.mark("supply").await?.is_none(),
        "return Supply before the account registry"
    );
    let ledger = Tables::place(store)
        .opened()
        .context("open the registry Home first")?;
    tokio::task::spawn_blocking(move || ledger.read(without_supply)).await??;
    let mark = store
        .moved_mark::<Tables>()
        .await?
        .context("missing registry generation")?;
    ensure!(
        mark.strip_prefix("moved:")
            .is_some_and(|g| !g.is_empty() && !g.contains(':')),
        "uncertain registry generation"
    );
    let db = store.sqlite();
    let mut tx = sql::immediate(&db.pool, "account_registry::return_rows").await?;
    let dispatch: bool = sql::query_scalar("SELECT EXISTS(SELECT 1 FROM agent_api_operations WHERE owner_user_id=$1 AND parent_session_id='' AND operation_id='dispatch')")
        .bind(MARKS).fetch_one(&mut *tx).await?;
    ensure!(!dispatch, "return dispatch before the account registry");
    let old = collect(&mut tx).await?;
    if old != *rows {
        // Preserve the approved evidence from Main and Home before
        // replacement. A failed copy aborts the return without lifting a fence.
        let path = Tables::place(store)
            .looked()
            .context("missing Home directory")?;
        let copy = serde_json::json!({"domain": Tables::NAME, "generation": mark,
            "at_ms": chrono::Utc::now().timestamp_millis()});
        let there = rows.clone();
        tokio::task::spawn_blocking(move || {
            super::settle::private_copy::save(&path, &copy, &old, &there)
        })
        .await??;
        let drop_mark = format!("{DROP_MARK} AND request_hash=$3");
        let removed = sql::query(&drop_mark)
            .bind(MARKS)
            .bind(Tables::NAME)
            .bind(&mark)
            .execute(&mut *tx)
            .await?;
        ensure!(removed.rows_affected() == 1, "registry generation changed");
        replace(&mut tx, rows).await?;
        sql::query(PUT_MARK)
            .bind(MARKS)
            .bind(Tables::NAME)
            .bind(mark)
            .execute(&mut *tx)
            .await?;
    }
    sql::commit(tx).await?;
    Ok(())
}

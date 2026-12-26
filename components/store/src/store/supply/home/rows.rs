//! Stable column order, with exact SQL text values (including JSON payloads)
//! carried as strings. Nothing here parses a descriptor or an approval.
use super::{Set, StorageBackend, Store, hex_sha256, sql};
use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::Connection;
use std::collections::BTreeMap;

pub(super) struct Table(pub &'static str, &'static str);

pub(super) const SUPPLY: &[Table] = &[
    Table(
        "providers",
        "owner_user_id,id,revision,provider_key,descriptor_digest,payload",
    ),
    Table("models", "owner_user_id,id,revision,payload"),
    Table(
        "offerings",
        "owner_user_id,id,revision,provider_id,provider_revision,model_id,model_revision,payload",
    ),
    Table(
        "agent_offering_shortlists",
        "owner_user_id,agent_id,agent_revision,offering_id,offering_revision,is_default",
    ),
    Table(
        "custom_endpoints",
        "owner_user_id,provider_key,revision,label,base_url,origin,path,protocol,credential_generation,models_json,descriptor_digest,created_at_ms",
    ),
];
pub(super) const PORTOLAN: &[Table] = &[
    Table(
        "portolan_audit",
        "revision,owner_id,operation_id,digest,actor,privileged,accepted_ms,projection,proof_id",
    ),
    Table("portolan_outbox", "revision,commit_oid,pushed"),
    Table(
        "portolan_watermark",
        "singleton,accepted,exported,pushed,capture_gap",
    ),
    Table(
        "portolan_approvals",
        "proof_id,owner_id,operation_id,digest",
    ),
];

/// Keys are main Store table names. Each value is a sorted list of SQL rows
/// encoded as JSON arrays in the column order above.
pub type Rows = BTreeMap<String, Vec<String>>;

pub(super) fn counts(rows: &Rows) -> serde_json::Value {
    rows.iter()
        .map(|(name, values)| (name.clone(), values.len()))
        .collect()
}

pub(super) fn losses(joined: &Rows, sides: &[&Rows]) -> serde_json::Value {
    joined
        .iter()
        .map(|(name, kept)| {
            let lost = sides
                .iter()
                .flat_map(|side| &side[name])
                .filter(|row| kept.binary_search(row).is_err())
                .collect::<std::collections::BTreeSet<_>>();
            (name.clone(), lost.len())
        })
        .collect()
}

async fn collect<D: Set>(db: &mut sqlx::SqliteConnection) -> Result<Rows> {
    let mut rows = Rows::new();
    for &Table(table, columns) in D::TABLES {
        let select = format!("SELECT json_array({columns}) FROM {table} ORDER BY 1");
        let values = sql::query_scalar(&select).fetch_all(&mut *db).await?;
        rows.insert(table.to_owned(), values);
    }
    Ok(rows)
}

pub(super) async fn main<D: Set>(store: &Store) -> Result<Rows> {
    let StorageBackend::Sqlite(db) = &store.backend else {
        bail!("a Home requires SQLite")
    };
    let mut tx = sql::begin(&db.pool).await?;
    let rows = collect::<D>(&mut tx).await?;
    sql::commit(tx).await?;
    Ok(rows)
}

pub(super) fn read<D: Set>(db: &Connection) -> Result<Rows> {
    let name = D::NAME;
    let mut rows = Rows::new();
    let mut select = db.prepare(&format!(
        "SELECT cells FROM core_{name}_rows WHERE source=? ORDER BY position"
    ))?;
    for &Table(table, _) in D::TABLES {
        let values = select.query_map([table], |r| r.get(0))?;
        rows.insert(table.to_owned(), values.collect::<rusqlite::Result<_>>()?);
    }
    let count: usize =
        db.query_row(&format!("SELECT count(*) FROM core_{name}_rows"), [], |r| {
            r.get(0)
        })?;
    ensure!(
        count == rows.values().map(Vec::len).sum::<usize>(),
        "unknown {name} rows"
    );
    let digest: String = db.query_row(
        &format!("SELECT digest FROM core_{name}_moved WHERE singleton=1"),
        [],
        |r| r.get(0),
    )?;
    ensure!(
        digest == hex_sha256(&serde_json::to_vec(&rows)?),
        "damaged {name} rows"
    );
    Ok(rows)
}

pub(super) fn write<D: Set>(db: &Connection, rows: &Rows, at_ms: i64) -> Result<()> {
    let name = D::NAME;
    let mut insert = db.prepare(&format!("INSERT INTO core_{name}_rows VALUES(?,?,?)"))?;
    for (table, values) in rows {
        for (position, cells) in values.iter().enumerate() {
            insert.execute(rusqlite::params![table, position, cells])?;
            #[cfg(test)]
            crate::store::preferences::faults::hit("inside the collection import")?;
        }
    }
    let digest = hex_sha256(&serde_json::to_vec(rows)?);
    db.execute(
        &format!("INSERT INTO core_{name}_moved(singleton,digest,at_ms) VALUES(1,?,?)"),
        rusqlite::params![digest, at_ms],
    )?;
    Ok(())
}

/// A normal return leaves the frozen rows alone. Only a recorded choice of this
/// generation of Home can replace a different, older main copy.
pub(super) async fn write_main<D: Set + super::Settle<Rows = Rows>>(
    store: &Store,
    rows: &Rows,
) -> Result<()> {
    use crate::store::ledger_place::{DROP_MARK, MARKS, PUT_MARK};

    if main::<D>(store).await? == *rows {
        return Ok(());
    }
    let choice = store
        .last_choice::<D>()
        .await?
        .context("no recorded Home choice")?;
    let generation = choice["generation"]
        .as_str()
        .context("no chosen generation")?;
    let mark = format!("moved:{generation}");
    ensure!(
        choice["keep"] == "home"
            && store.moved_mark::<D>().await?.as_deref() == Some(mark.as_str()),
        "different Home generation"
    );
    let StorageBackend::Sqlite(db) = &store.backend else {
        bail!("a Home requires SQLite")
    };
    let mut tx = sql::immediate(&db.pool, "supply::home::write_main").await?;
    let drop_mark = format!("{DROP_MARK} AND request_hash=$3");
    let changed = sql::query(&drop_mark)
        .bind(MARKS)
        .bind(D::NAME)
        .bind(&mark)
        .execute(&mut *tx)
        .await?;
    ensure!(changed.rows_affected() == 1, "the move mark changed");
    D::change_main(&mut tx, rows).await?;
    sql::query(PUT_MARK)
        .bind(MARKS)
        .bind(D::NAME)
        .bind(mark)
        .execute(&mut *tx)
        .await?;
    sql::commit(tx).await?;
    Ok(())
}

pub(super) async fn replace<D: Set>(db: &mut sqlx::SqliteConnection, rows: &Rows) -> Result<()> {
    sql::query("PRAGMA defer_foreign_keys=ON")
        .execute(&mut *db)
        .await?;
    for &Table(table, _) in D::TABLES.iter().rev() {
        sql::query(&format!("DELETE FROM {table}"))
            .execute(&mut *db)
            .await?;
    }
    for &Table(table, columns) in D::TABLES {
        let values = columns
            .split(',')
            .enumerate()
            .map(|(i, _)| format!("json_extract(?1,'$[{i}]')"))
            .collect::<Vec<_>>()
            .join(",");
        let insert = format!("INSERT INTO {table}({columns}) SELECT {values}");
        for cells in &rows[table] {
            sql::query(&insert).bind(cells).execute(&mut *db).await?;
        }
    }
    ensure!(collect::<D>(db).await? == *rows, "restored rows differ");
    Ok(())
}

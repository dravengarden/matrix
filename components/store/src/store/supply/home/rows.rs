//! Stable column order, with exact SQL text values (including JSON payloads)
//! carried as strings. Nothing here parses a descriptor or an approval.
use super::{Set, StorageBackend, Store, hex_sha256, sql};
use anyhow::{Result, bail, ensure};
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

pub(super) fn pair<D: Set>(main: &Rows, ledger: &Rows) -> Result<String> {
    Ok(hex_sha256(&serde_json::to_vec(&(D::NAME, main, ledger))?))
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

/// Explicit choice of the ledger over a restored main copy. The mark is
/// absent only inside the transaction, so no other writer can pass the fence.
pub(super) async fn restore<D: Set>(
    store: &Store,
    rows: &Rows,
    generation: &str,
    accept: &str,
) -> Result<()> {
    use crate::store::ledger_place::{DROP_MARK, MARKS, PUT_MARK};

    let StorageBackend::Sqlite(db) = &store.backend else {
        bail!("a Home requires SQLite")
    };
    let mut tx = sql::immediate(&db.pool, "supply::home::restore").await?;
    sql::query("PRAGMA defer_foreign_keys=ON")
        .execute(&mut *tx)
        .await?;
    ensure!(
        pair::<D>(&collect::<D>(&mut tx).await?, rows)? == accept,
        "choice expired"
    );
    sql::query(DROP_MARK)
        .bind(MARKS)
        .bind(D::NAME)
        .execute(&mut *tx)
        .await?;
    for &Table(table, _) in D::TABLES.iter().rev() {
        sql::query(&format!("DELETE FROM {table}"))
            .execute(&mut *tx)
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
            sql::query(&insert).bind(cells).execute(&mut *tx).await?;
        }
    }
    ensure!(
        collect::<D>(&mut tx).await? == *rows,
        "restored rows differ"
    );
    sql::query(PUT_MARK)
        .bind(MARKS)
        .bind(D::NAME)
        .bind(format!("moved:{generation}"))
        .execute(&mut *tx)
        .await?;
    sql::commit(tx).await?;
    Ok(())
}

//! Stable column order, with exact SQL text values (including JSON payloads)
//! carried as strings. Nothing here parses a descriptor or an approval.
use super::{CoreTables as _, Set, StorageBackend, Store, hex_sha256, sql};
use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::Connection;
use std::collections::{BTreeMap, BTreeSet};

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

type Revision = (String, String, i64);

/// The two foreign keys across the Supply boundary. Re-read Main for each
/// preview and confirmation while the operator holds both stores exclusively.
#[derive(Default)]
pub(in crate::store) struct References {
    pub(super) agents: BTreeSet<Revision>,
    grants: BTreeSet<Revision>,
}

impl References {
    pub(super) async fn load<D: super::Domain>(store: &Store) -> Result<Self> {
        if D::NAME != super::Supply::NAME {
            return Ok(Self::default());
        }
        let StorageBackend::Sqlite(db) = &store.backend else {
            bail!("a Home requires SQLite")
        };
        let mut tx = sql::begin(&db.pool).await?;
        let agents = sql::query_as("SELECT owner_user_id,agent_id,revision FROM agent_revisions")
            .fetch_all(&mut *tx)
            .await?;
        let grants = sql::query_as(
            "SELECT DISTINCT owner_user_id,offering_id,offering_revision FROM specialized_tool_grants",
        ).fetch_all(&mut *tx).await?;
        sql::commit(tx).await?;
        Ok(Self {
            agents: agents.into_iter().collect(),
            grants: grants.into_iter().collect(),
        })
    }

    pub(super) fn check(&self, rows: &Rows) -> Result<()> {
        // Both tables start with owner, ID and revision in the frozen column order.
        fn revision(cells: &str) -> Result<Revision> {
            let mut row: Vec<serde_json::Value> = serde_json::from_str(cells)?;
            row.truncate(3);
            Ok(serde_json::from_value(serde_json::Value::Array(row))?)
        }
        for cells in &rows["agent_offering_shortlists"] {
            ensure!(
                self.agents.contains(&revision(cells)?),
                "a shortlist needs an agent revision missing from Main"
            );
        }
        let mut needed = self.grants.clone();
        for cells in &rows["offerings"] {
            needed.remove(&revision(cells)?);
        }
        ensure!(
            needed.is_empty(),
            "a tool grant in Main needs a missing offering revision"
        );
        Ok(())
    }
}

// Keep the projection text and delivery history private. Approval identifiers
// and digests stay in the guarded tables, never in a copy or a preview.
pub(super) fn portolan_copy(rows: &Rows) -> Result<serde_json::Value> {
    let mut copy = facts(rows);
    for table in ["portolan_outbox", "portolan_watermark"] {
        copy[table] = serde_json::to_value(&rows[table])?;
    }
    if let Some(audit) = rows.get("portolan_audit") {
        let mut history = Vec::new();
        for row in audit {
            let mut cells: Vec<serde_json::Value> = serde_json::from_str(row)?;
            ensure!(cells.len() == 9, "unexpected audit columns");
            cells[3] = serde_json::Value::Null;
            cells[8] = serde_json::Value::Null;
            history.push(cells);
        }
        copy["portolan_audit"] = serde_json::to_value(history)?;
    }
    Ok(copy)
}

fn uncertain(rows: &Rows) -> Result<bool> {
    for row in &rows["portolan_watermark"] {
        let [_, _, _, _, gap]: [i64; 5] = serde_json::from_str(row)?;
        if gap != 0 {
            return Ok(true);
        }
    }
    for row in &rows["portolan_outbox"] {
        let (_, _, pushed): (i64, Option<String>, i64) = serde_json::from_str(row)?;
        if pushed == 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn join(mut kept: Rows, other: Option<&Rows>) -> Result<Rows> {
    let Some(approvals) = kept.get_mut("portolan_approvals") else {
        return Ok(kept);
    };
    // A used proof is a replay guard. Either unique key must identify the
    // same approval before a choice can be recorded.
    if let Some(other) = other {
        let mut proofs = BTreeSet::new();
        let mut operations = BTreeSet::new();
        approvals.extend(other["portolan_approvals"].iter().cloned());
        approvals.sort();
        approvals.dedup();
        for row in approvals {
            let (proof, owner, operation, _): (String, String, String, String) =
                serde_json::from_str(row)?;
            ensure!(
                proofs.insert(proof) && operations.insert((owner, operation)),
                "inconsistent spent approvals"
            );
        }
    }
    // A push may have succeeded without its receipt on either side. Preserve
    // uncertainty even when the selected history predates the first push.
    if uncertain(&kept)? || other.map(uncertain).transpose()?.unwrap_or(false) {
        let marks = kept
            .get_mut("portolan_watermark")
            .context("missing watermark table")?;
        if marks.is_empty() {
            marks.push("[1,0,0,0,1]".into());
        } else {
            let mut mark: [i64; 5] = serde_json::from_str(&marks[0])?;
            mark[4] = 1;
            marks[0] = serde_json::to_string(&mark)?;
        }
    }
    Ok(kept)
}

// Identify rows by their natural keys. For approvals use the unique operation,
// never the proof or its digest. Projections, endpoints and payloads stay private.
fn key(table: &str, row: &str) -> serde_json::Value {
    let columns: &[usize] = match table {
        "providers" | "models" | "offerings" | "custom_endpoints" => &[0, 1, 2],
        "agent_offering_shortlists" => &[0, 1, 2, 3],
        "portolan_audit" | "portolan_outbox" | "portolan_watermark" => &[0],
        "portolan_approvals" => &[1, 2],
        _ => return serde_json::Value::Null,
    };
    let cells: serde_json::Value = serde_json::from_str(row).unwrap_or_default();
    columns.iter().map(|&i| cells[i].clone()).collect()
}

pub(super) fn facts(rows: &Rows) -> serde_json::Value {
    rows.iter()
        .map(|(name, values)| {
            let ids: Vec<_> = values.iter().map(|row| key(name, row)).collect();
            (name.clone(), ids)
        })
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
            let ids: Vec<_> = lost.into_iter().map(|row| key(name, row)).collect();
            (name.clone(), ids)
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
    // A choice archive may have been removed since the decision. Save the
    // exact pair under the write lock before replacing the frozen rows.
    let path = D::slot(store).looked().context("missing collection Home")?;
    let old = collect::<D>(&mut tx).await?;
    let copy = serde_json::json!({"domain":D::NAME, "generation": generation,
        "at_ms":chrono::Utc::now().timestamp_millis(),
        "main":D::copy(&old)?, "home":D::copy(rows)?});
    tokio::task::spawn_blocking(move || {
        crate::store::ledger_place::write_copy(&path, D::NAME, copy)
    })
    .await??;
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

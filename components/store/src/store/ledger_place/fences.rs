//! Main Store write guards for a whole domain or a single session's rows.
use super::{CHANGES, CoreTables, Domain, MARKS, StorageBackend, Store, sql};
use anyhow::{Result, bail};

fn guard(table: &str, change: &str, suffix: &str, condition: &str, name: &str) -> String {
    format!(
        "CREATE TRIGGER IF NOT EXISTS {table}_{suffix}_{} BEFORE {change} ON {table} \
         WHEN EXISTS(SELECT 1 FROM agent_api_operations \
             WHERE owner_user_id='{MARKS}' AND parent_session_id='' \
             AND {condition}) \
         BEGIN SELECT RAISE(ABORT,'{name} have moved to the Home ledger'); END",
        change.to_lowercase()
    )
}

/// The triggers of `fence_moved` and startup discovery.
pub(super) fn guards<D: Domain>(tables: &[&str], changes: &[&str]) -> Vec<String> {
    let condition = format!("operation_id='{}'", D::NAME);
    tables
        .iter()
        .flat_map(|table| changes.iter().map(move |change| (*table, *change)))
        .map(|(table, change)| guard(table, change, "moved", &condition, D::NAME))
        .collect()
}

impl Store {
    /// Guard every table keyed by session_id before either direction publishes
    /// a mark. A parent can have no old rows, so fence its deletion separately.
    pub(in crate::store) async fn fence_session_rows<D: CoreTables>(
        &self,
        tables: &[&str],
    ) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("only a SQLite Store has a ledger")
        };
        let mut tx = sql::immediate(&db.pool, "ledger_place::fence_session_rows").await?;
        let name = D::NAME;
        let moving = "(request_hash GLOB 'moving:*' OR request_hash GLOB 'returning:*')";
        sql::query(&guard(
            "sessions",
            "DELETE",
            name,
            &format!("operation_id='{name}:'||OLD.id AND {moving}"),
            name,
        ))
        .execute(&mut *tx)
        .await?;
        for table in tables {
            for change in CHANGES {
                let parents = match change {
                    "INSERT" => format!("'{name}:'||NEW.session_id"),
                    "DELETE" => format!("'{name}:'||OLD.session_id"),
                    _ => format!("'{name}:'||OLD.session_id,'{name}:'||NEW.session_id"),
                };
                // SQLite removes the parent before cascading its children.
                // A direct DELETE still sees the parent and must be refused.
                let cascade = if change == "DELETE" {
                    " AND EXISTS(SELECT 1 FROM sessions WHERE id=OLD.session_id)"
                } else {
                    ""
                };
                let condition = format!(
                    "operation_id IN ({parents}) AND substr(request_hash,1,5)<>'main:'{cascade}"
                );
                // Replace earlier guards atomically, including the old transfer-only DELETE.
                sql::query(&format!("DROP TRIGGER IF EXISTS {table}_{name}_{change}"))
                    .execute(&mut *tx)
                    .await?;
                sql::query(&guard(table, change, name, &condition, name))
                    .execute(&mut *tx)
                    .await?;
            }
        }
        sql::commit(tx).await?;
        Ok(())
    }
}

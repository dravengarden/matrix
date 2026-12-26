//! What keeps the rows of the main Store as they are, while a domain moves and after it.
use anyhow::{Result, bail, ensure};

#[cfg(any(test, feature = "test-support"))]
use super::faults;
use super::{Domain, MARKS, MOVING, PUT_MARK, StorageBackend, Store, sql};

/// The triggers of `fence_moved`.
fn guards<D: Domain>(tables: &[&str], changes: &[&str]) -> Vec<String> {
    let guard = |(table, change): (&str, &str)| {
        let (prefix, rows) = D::guard_rows(change).map_or_else(Default::default, |when| {
            (format!("{}_", D::NAME), format!("({when}) AND "))
        });
        format!(
            "CREATE TRIGGER IF NOT EXISTS {prefix}{table}_moved_{} BEFORE {change} ON {table} \
             WHEN {rows}EXISTS(SELECT 1 FROM agent_api_operations \
                 WHERE owner_user_id='{MARKS}' AND parent_session_id='' \
                 AND operation_id='{name}') \
             BEGIN SELECT RAISE(ABORT,'{name} have moved to the Home ledger'); END",
            change.to_lowercase(),
            name = D::NAME
        )
    };
    let all = tables
        .iter()
        .flat_map(|table| changes.iter().map(move |change| (*table, *change)));
    all.map(guard).collect()
}

/// The trigger of `fence_moving`.
fn moving<D: Domain>(table: &str, change: &str) -> String {
    format!(
        "CREATE TRIGGER IF NOT EXISTS {table}_moving_{} BEFORE {change} ON {table} \
         WHEN EXISTS(SELECT 1 FROM agent_api_operations \
             WHERE owner_user_id='{MARKS}' AND parent_session_id='' \
             AND operation_id='{name}' AND request_hash LIKE '{MOVING}%') \
         BEGIN SELECT RAISE(ABORT,'{name} are moving, try again'); END",
        change.to_lowercase(),
        name = D::NAME
    )
}

/// Every change, for `GUARDED` tables.
const CHANGES: [&str; 3] = ["INSERT", "UPDATE", "DELETE"];

/// Those that `GUARDED` tables refuse once the rows have left.
pub(super) fn refused<D: Domain>() -> &'static [&'static str] {
    if D::WITH_SESSION || D::EXPIRES {
        &CHANGES[..2]
    } else {
        &CHANGES
    }
}

impl Store {
    /// Before the first mark of a move, in either direction: nobody can change a row of
    /// the main Store while both stores have it. The `main_tables` get what they lack. One
    /// that has another fence, or a domain that names none, does not move.
    pub(super) async fn fence<D: Domain>(&self) -> Result<()> {
        // The moves of the others are over, and none comes back.
        if !D::REPEATS {
            return Ok(());
        }
        let StorageBackend::Sqlite(db) = &self.backend else {
            // No installation has its rows there, and Stage 11 ends it.
            return Ok(());
        };
        let tables = D::main_tables();
        ensure!(!tables.is_empty(), "{} name no table to fence", D::NAME);
        self.fence_moved::<D>(D::GUARDED, refused::<D>()).await?;
        for table in &tables {
            for change in CHANGES {
                let moved = &guards::<D>(&[table], &[change])[0];
                if !self.has_trigger(&db.pool, moved).await? {
                    let moving = moving::<D>(table, change);
                    sql::query(&moving).execute(&db.pool).await?;
                    ensure!(
                        self.has_trigger(&db.pool, &moving).await?,
                        "{} do not move: {table} has another fence",
                        D::NAME
                    );
                }
            }
        }
        Ok(())
    }

    /// Exactly this one, not only its name.
    async fn has_trigger(&self, db: &sqlx::SqlitePool, trigger: &str) -> Result<bool> {
        // SQLite keeps the text without these words.
        let text = trigger.replacen("IF NOT EXISTS ", "", 1);
        let query = "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='trigger' AND sql=$1)";
        Ok(sql::query_scalar(query).bind(text).fetch_one(db).await?)
    }

    /// Refuse each deletion of a row while its domain is on its way. See
    /// `fence_moving`.
    pub(in crate::store) async fn fence_deletions<D: Domain>(&self, tables: &[&str]) -> Result<()> {
        self.fence_moving::<D>(tables, &["DELETE"]).await
    }

    /// Refuse these changes (`INSERT`, `UPDATE`, `DELETE`) of `tables` while their domain
    /// is on its way, for as long as both stores have the rows. The deletion of what a
    /// row belongs to is refused with it. Once a move has ended, they work as always.
    pub(in crate::store) async fn fence_moving<D: Domain>(
        &self,
        tables: &[&str],
        changes: &[&str],
    ) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("only a SQLite Store has a ledger")
        };
        for table in tables {
            for change in changes {
                sql::query(&moving::<D>(table, change))
                    .execute(&db.pool)
                    .await?;
            }
        }
        Ok(())
    }

    /// Make the main Store refuse these changes (`INSERT`, `UPDATE`) of `tables`
    /// for as long as the mark of the domain is there. Without a mark this changes nothing.
    /// A deleted session still takes its old rows with it.
    pub(in crate::store) async fn fence_moved<D: Domain>(
        &self,
        tables: &[&str],
        changes: &[&str],
    ) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("only a SQLite Store has a ledger")
        };
        for guard in guards::<D>(tables, changes) {
            sql::query(&guard).execute(&db.pool).await?;
        }
        Ok(())
    }

    /// Note what a start, or a later look, has found out. The main Store can be a copy
    /// from before the move. The transactions of other domains see only its rows, so
    /// nobody may see the mark before the guards are there: they come in one commit.
    pub(in crate::store) async fn note_found<D: Domain>(&self, mark: &str) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return self.set_moved_mark::<D>(Some(mark)).await;
        };
        if D::GUARDED.is_empty() {
            return self.set_moved_mark::<D>(Some(mark)).await;
        }
        let mut tx = sql::immediate(&db.pool, "ledger_place::note_found").await?;
        let mark = sql::query(PUT_MARK).bind(MARKS).bind(D::NAME).bind(mark);
        mark.execute(&mut *tx).await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("between the found mark and its guards")?;
        for guard in guards::<D>(D::GUARDED, refused::<D>()) {
            sql::query(&guard).execute(&mut *tx).await?;
        }
        sql::commit(tx).await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the found mark")?;
        Ok(())
    }
}

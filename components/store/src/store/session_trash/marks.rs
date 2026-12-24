//! The Trash marks of the main Store against those of the library.
use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::Result;

use super::{PostgresStorage, SqliteStorage, StorageBackend, Store};
use crate::{
    model::settings_keys::{SESSION_TRASH_KEPT_PREFIX, SESSION_TRASHED_WITH_PREFIX},
    store::{
        library::marks::{Mark, Marks},
        observed_sql as sql,
        session_work::{MovedWork, blocks_trash},
    },
};

/// What a correction has done, and what the ledger has to store.
#[derive(Debug, Default, PartialEq, Eq)]
pub(in crate::store) struct Corrected {
    pub ledger: Marks,
    /// Kept in the Trash.
    pub only_main: usize,
    /// Now in the Trash, and kept there.
    pub only_ledger: usize,
    /// Both have it there. The later time counts.
    pub other_time: usize,
    /// Only the ledger had it in the Trash, but it still has work.
    pub left_live: usize,
}

impl Corrected {
    pub const fn is_nothing(&self) -> bool {
        self.only_main + self.only_ledger + self.other_time + self.left_live == 0
    }
}

/// With the kept ones. A key of another time says nothing.
const KEPT: &str =
    "SELECT key, value FROM settings WHERE key LIKE 'session\\_trash\\_kept:%' ESCAPE '\\'";

fn mark(kept: &HashMap<String, serde_json::Value>, id: &str, at_ms: i64) -> Mark {
    let key = format!("{SESSION_TRASH_KEPT_PREFIX}{id}");
    let since = kept.get(&key).map(|kept| &kept["trashed_at_ms"]);
    Mark {
        at_ms,
        kept: since.and_then(serde_json::Value::as_i64) == Some(at_ms),
    }
}

impl Store {
    /// Every session in the Trash.
    pub(in crate::store) async fn trashed_sessions(&self) -> Result<BTreeMap<String, Mark>> {
        macro_rules! read {
            ($db:expr, $sessions:literal) => {{
                let rows: Vec<(String, i64)> =
                    sql::query_as($sessions).fetch_all(&$db.pool).await?;
                let kept: Vec<(String, serde_json::Value)> =
                    sql::query_as(KEPT).fetch_all(&$db.pool).await?;
                (rows, kept.into_iter().collect())
            }};
        }
        let (rows, kept) = match &self.backend {
            StorageBackend::Postgres(db) => read!(
                db,
                "SELECT id,trashed_at_ms FROM sessions
                 WHERE trashed_at_ms IS NOT NULL AND deleted_at IS NULL"
            ),
            StorageBackend::Sqlite(db) => read!(
                db,
                "SELECT id,trashed_at_ms FROM sessions
                 WHERE trashed_at_ms IS NOT NULL AND deleted_at_ms IS NULL"
            ),
        };
        let marks = rows.into_iter().map(|(id, at_ms)| {
            let mark = mark(&kept, &id, at_ms);
            (id, mark)
        });
        Ok(marks.collect())
    }

    /// All in one transaction. It can be repeated.
    pub(in crate::store) async fn correct_trash_marks(
        &self,
        ledger: &BTreeMap<String, Mark>,
    ) -> Result<Corrected> {
        // Also an approval that nobody has let run out yet, like the view.
        let moved = self.moved_work(None, i64::MIN).await?;
        match &self.backend {
            StorageBackend::Postgres(db) => db.correct_trash_marks(ledger, &moved).await,
            StorageBackend::Sqlite(db) => db.correct_trash_marks(ledger, &moved).await,
        }
    }
}

macro_rules! queries {
    ($backend:ty, $database:ty, $begin:literal, $sessions:literal, $time_column:literal,
     $time:literal) => {
        impl $backend {
            async fn correct_trash_marks(
                &self,
                ledger: &BTreeMap<String, Mark>,
                moved: &MovedWork,
            ) -> Result<Corrected> {
                let blocks_trash = blocks_trash(moved);
                let mut tx =
                    sql::labeled_begin(&self.pool, $begin, "session_trash::correct_marks").await?;
                let rows: Vec<(String, Option<i64>, String)> =
                    sql::query_as($sessions).fetch_all(&mut *tx).await?;
                let kept: Vec<(String, serde_json::Value)> =
                    sql::query_as(KEPT).fetch_all(&mut *tx).await?;
                let kept = kept.into_iter().collect();
                // Their operation still says where they go.
                let held: Vec<String> =
                    sql::query_scalar("SELECT session_id FROM session_reservations")
                        .fetch_all(&mut *tx)
                        .await?;
                // Deleted sessions that only the ledger still names.
                let mut gone: BTreeSet<_> = ledger.keys().collect();
                let mut done = Corrected::default();
                for (id, at_ms, status) in &rows {
                    gone.remove(id);
                    let main = at_ms.map(|at_ms| mark(&kept, id, at_ms));
                    let theirs = ledger.get(id).copied();
                    if main == theirs || held.contains(id) {
                        continue;
                    }
                    let right = match (main, theirs) {
                        (Some(main), Some(theirs)) if main.at_ms == theirs.at_ms => Mark {
                            kept: true,
                            ..main
                        },
                        (Some(main), Some(theirs)) => {
                            done.other_time += 1;
                            std::cmp::max_by_key(main, theirs, |mark| mark.at_ms)
                        }
                        (Some(one), None) => {
                            done.only_main += 1;
                            Mark { kept: true, ..one }
                        }
                        (None, Some(one)) => {
                            let work: bool = sql::query_scalar(&blocks_trash)
                                .bind(id)
                                .fetch_one(&mut *tx)
                                .await?;
                            if work || moved.blocks_trash(id) || status == "busy" {
                                done.left_live += 1;
                                done.ledger.push((id.clone(), None));
                                continue;
                            }
                            done.only_ledger += 1;
                            Mark { kept: true, ..one }
                        }
                        (None, None) => continue,
                    };
                    if main != Some(right) {
                        Self::correct_trash_mark(&mut tx, id, *at_ms, right).await?;
                    }
                    done.ledger.push((id.clone(), Some(right)));
                }
                done.ledger.extend(gone.into_iter().map(|id| (id.clone(), None)));
                sql::commit(tx).await?;
                Ok(done)
            }

            async fn correct_trash_mark(
                tx: &mut sqlx::Transaction<'_, $database>,
                id: &String,
                before: Option<i64>,
                right: Mark,
            ) -> Result<()> {
                if before != Some(right.at_ms) {
                    let one = std::slice::from_ref(id);
                    Self::write_trash_state(tx, one, Some(right.at_ms), &[]).await?;
                }
                if right.kept {
                    // It does not go with others any more: their deletion must
                    // not reach it.
                    sql::query("DELETE FROM settings WHERE key = $1")
                        .bind(format!("{SESSION_TRASHED_WITH_PREFIX}{id}"))
                        .execute(&mut **tx)
                        .await?;
                    sql::query(concat!(
                        "INSERT INTO settings(key, value, ", $time_column, ") VALUES ($1, $2, ",
                        $time, ") ON CONFLICT (key) DO UPDATE SET value = excluded.value, ",
                        $time_column, " = excluded.", $time_column
                    ))
                    .bind(format!("{SESSION_TRASH_KEPT_PREFIX}{id}"))
                    .bind(serde_json::json!({"trashed_at_ms": right.at_ms}))
                    .execute(&mut **tx)
                    .await?;
                }
                Ok(())
            }
        }
    };
}
queries!(
    PostgresStorage,
    sqlx::Postgres,
    "BEGIN",
    "SELECT id, trashed_at_ms, status FROM sessions WHERE deleted_at IS NULL ORDER BY id FOR UPDATE",
    "updated_at",
    "now()"
);
queries!(
    SqliteStorage,
    sqlx::Sqlite,
    "BEGIN IMMEDIATE",
    "SELECT id, trashed_at_ms, status FROM sessions WHERE deleted_at_ms IS NULL ORDER BY id",
    "updated_at_ms",
    "CAST(unixepoch('subsec') * 1000 AS INTEGER)"
);

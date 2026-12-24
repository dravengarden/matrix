//! Push subscriptions in `auth.sqlite3`. The journal of what a browser
//! subscribed to stays in the main Store, so a change commits in the file first,
//! with what it still owes the journal ("Moving auth" in
//! `specs/changes/chg-n24pzc-hub-sunset`).

use anyhow::Result;

use super::file::RESTORED;
use crate::store::portolan::{authorization, baseline};
use crate::store::preferences::rows::Audit;
use crate::store::push_subscriptions::{PushChange, PushEdit};
use crate::store::sqlite::SqliteStorage;
use crate::store::{StorageBackend, Store, observed_sql as sql};

/// Preferences of browsers as the journal has them, each with its owner.
type Documents = Vec<(String, String)>;

/// Where a start of the journal finds these preferences.
pub(in crate::store) enum PushDocuments {
    InMain,
    Moved(Documents),
    /// The file is lost. That is no change, so the journal keeps what it has.
    Unknown,
}

impl Store {
    /// The caller holds the admission of the journal. With `capture`, the journal
    /// learns of the change.
    pub(in crate::store) async fn change_push(
        &self,
        change: &PushChange<'_>,
        capture: bool,
    ) -> Result<i64> {
        match (self.both()?, &self.backend) {
            (Some((main, file)), _) if capture => change_both(main, file, change).await,
            (Some((_, file)), _) => {
                let mut rows = sql::immediate(&file.pool, "auth::change_push").await?;
                let (answer, _) = SqliteStorage::apply_push(&mut rows, change, false).await?;
                sql::commit(rows).await?;
                Ok(answer)
            }
            (None, StorageBackend::Postgres(db)) => db.change_push(change, capture).await,
            (None, StorageBackend::Sqlite(db)) => db.change_push(change, capture).await,
        }
    }

    /// Before the journal compares its state: hand over what is owed, and say
    /// what the browsers have now.
    pub(in crate::store) async fn moved_push_documents(&self) -> Result<PushDocuments> {
        if self.sign_ins_lost() {
            return Ok(PushDocuments::Unknown);
        }
        let Some((main, file)) = self.both()? else {
            return Ok(PushDocuments::InMain);
        };
        hand_over(main, file).await?;
        let mut rows = sql::immediate(&file.pool, "auth::push_documents").await?;
        let documents = SqliteStorage::push_documents(&mut rows).await?;
        sql::commit(rows).await?;
        settle_restore(main, file, &documents).await?;
        Ok(PushDocuments::Moved(documents))
    }
}

/// The commit in the file decides. It carries the journal rows until the main
/// Store has them.
async fn change_both(
    main: &SqliteStorage,
    file: &SqliteStorage,
    change: &PushChange<'_>,
) -> Result<i64> {
    hand_over(main, file).await?;
    let mut journal = sql::immediate(&main.pool, "auth::change_push").await?;
    if authorization::request().is_some() {
        // Before the write lock of the file, for which an ending sign-in waits
        // with the gate in its hand.
        main.auth.confirming().await?;
    }
    let mut rows = sql::immediate(&file.pool, "auth::change_push").await?;
    let (answer, edits) = SqliteStorage::apply_push(&mut rows, change, true).await?;
    for edit in &edits {
        main.append_portolan(&mut journal, edit.entry()).await?;
        let audit: Audit = sql::query_as(
            "SELECT digest,actor,privileged,accepted_ms,projection,proof_id \
             FROM portolan_audit WHERE owner_id=$1 AND operation_id=$2",
        )
        .bind(&edit.owner)
        .bind(&edit.operation)
        .fetch_one(&mut *journal)
        .await?;
        sql::query("INSERT INTO auth_owed(owner_user_id,operation_id,audit) VALUES($1,$2,$3)")
            .bind(&edit.owner)
            .bind(&edit.operation)
            .bind(serde_json::to_string(&audit)?)
            .execute(&mut *rows)
            .await?;
    }
    #[cfg(test)]
    crate::store::preferences::faults::hit("before the push rows commit")?;
    sql::commit(rows).await?;
    #[cfg(test)]
    crate::store::preferences::faults::hit("before the journal commit")?;
    sql::commit(journal).await?;
    #[cfg(test)]
    crate::store::preferences::faults::hit("before the push debt goes")?;
    for edit in &edits {
        if let Err(error) = forget_debt(file, &edit.owner, &edit.operation).await {
            // The next change or start does it.
            tracing::warn!(%error, "a journaled push change stays open");
        }
    }
    Ok(answer)
}

async fn forget_debt(file: &SqliteStorage, owner: &str, operation: &str) -> Result<()> {
    sql::query("DELETE FROM auth_owed WHERE owner_user_id=$1 AND operation_id=$2")
        .bind(owner)
        .bind(operation)
        .execute(&file.pool)
        .await?;
    Ok(())
}

/// Write to the journal what committed changes still owe it. Repeating it
/// changes nothing.
async fn hand_over(main: &SqliteStorage, file: &SqliteStorage) -> Result<()> {
    let owed: Vec<(String, String, String)> = sql::query_as(
        "SELECT owner_user_id,operation_id,audit FROM auth_owed \
         WHERE operation_id<>$1 ORDER BY rowid",
    )
    .bind(RESTORED)
    .fetch_all(&file.pool)
    .await?;
    for (owner, operation, audit) in owed {
        let audit: Audit = serde_json::from_str(&audit)?;
        let mut journal = sql::immediate(&main.pool, "auth::hand_over").await?;
        main.record_audit(&mut journal, &owner, &operation, &audit)
            .await?;
        sql::commit(journal).await?;
        forget_debt(file, &owner, &operation).await?;
    }
    Ok(())
}

/// A restore ended the subscriptions, also those that are younger than the
/// backup. Only the journal still knows them all.
async fn settle_restore(
    main: &SqliteStorage,
    file: &SqliteStorage,
    documents: &Documents,
) -> Result<()> {
    let restored: bool =
        sql::query_scalar("SELECT EXISTS(SELECT 1 FROM auth_owed WHERE operation_id=$1)")
            .bind(RESTORED)
            .fetch_one(&file.pool)
            .await?;
    if !restored {
        return Ok(());
    }
    let mut journal = sql::immediate(&main.pool, "auth::settle_restore").await?;
    let history: Documents =
        sql::query_as("SELECT owner_id,projection FROM portolan_audit ORDER BY revision")
            .fetch_all(&mut *journal)
            .await?;
    let now = baseline::notifications(documents.clone())?;
    for (key, _) in baseline::notifications(history)? {
        if !now.contains_key(&key) {
            let edit = PushEdit::removed(key.0, &key.1);
            main.append_portolan(&mut journal, edit.entry()).await?;
        }
    }
    sql::commit(journal).await?;
    forget_debt(file, "", RESTORED).await
}

#[cfg(test)]
#[path = "push_tests.rs"]
mod tests;

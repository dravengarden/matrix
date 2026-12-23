//! Durable submission receipts, not a second domain transaction manager.
//! They are in the main Store, or in the Home ledger.
use super::{
    StorageBackend, Store,
    ledger_place::{main, receipts_here},
};
use crate::store::observed_sql as sql;
use anyhow::Result;
use serde_json::{Value, json};
mod ledger;
#[cfg(test)]
mod ledger_tests;
pub mod peer_watches;
pub mod prompt_evidence;
#[cfg(test)]
mod receipts_tests;

pub use ledger::MovedReceipts;
pub(in crate::store) use ledger::ReceiptTables;
use ledger::{key, parsed};

#[derive(Debug, PartialEq)]
pub enum Admission {
    New,
    Existing(Option<Value>),
    Conflict,
}

/// What a second request for the operation gets.
fn admission(known: &str, request_hash: &str, result: Option<String>) -> Result<Admission> {
    Ok(if known == request_hash {
        Admission::Existing(parsed(result)?)
    } else {
        Admission::Conflict
    })
}

/// Session, operation, answer and time.
type Supervision = (String, String, Option<String>, i64);

impl Store {
    pub async fn admit_agent_operation(
        &self,
        owner: &str,
        parent: &str,
        operation: &str,
        request_hash: &str,
    ) -> Result<Admission> {
        let now = chrono::Utc::now().timestamp_millis();
        self.admit_agent_operation_at(owner, parent, operation, request_hash, now)
            .await
    }

    async fn admit_agent_operation_at(
        &self,
        owner: &str,
        parent: &str,
        operation: &str,
        request_hash: &str,
        now_ms: i64,
    ) -> Result<Admission> {
        const ADMIT: &str = concat!(
            "INSERT INTO agent_api_operations (owner_user_id,parent_session_id,operation_id,\
             request_hash,created_at_ms) SELECT CAST($1 AS TEXT),CAST($2 AS TEXT),\
             CAST($3 AS TEXT),CAST($4 AS TEXT),CAST($5 AS BIGINT) WHERE ",
            receipts_here!(),
            " ON CONFLICT DO NOTHING"
        );
        let place = self.stay::<ReceiptTables>().await?;
        if let Some(home) = place.home() {
            let key = key(owner, parent, operation);
            return home.admit(key, request_hash.into(), now_ms).await;
        }
        let inserted = main!(
            self,
            db,
            sql::query(ADMIT)
                .bind(owner)
                .bind(parent)
                .bind(operation)
                .bind(request_hash)
                .bind(now_ms)
                .execute(&db.pool)
                .await?
                .rows_affected()
        );
        if inserted == 1 {
            return Ok(Admission::New);
        }
        let (hash, result) = self
            .main_receipt(owner, parent, operation)
            .await?
            .ok_or(sqlx::Error::RowNotFound)?;
        admission(&hash, request_hash, result)
    }

    /// The digest and the answer in the main Store.
    async fn main_receipt(
        &self,
        owner: &str,
        parent: &str,
        operation: &str,
    ) -> Result<Option<(String, Option<String>)>> {
        let row = main!(
            self,
            db,
            sql::query_as(
                "SELECT request_hash,result FROM agent_api_operations \
                 WHERE owner_user_id=$1 AND parent_session_id=$2 AND operation_id=$3"
            )
            .bind(owner)
            .bind(parent)
            .bind(operation)
            .fetch_optional(&db.pool)
            .await?
        );
        self.still_in_main::<ReceiptTables>().await?;
        Ok(row)
    }

    /// The admission an operation already has, without admitting it:
    /// `Existing` or `Conflict` when it was admitted before, `None` when it
    /// is new. Lets a caller answer a replay before charging anything.
    pub async fn lookup_agent_operation(
        &self,
        owner: &str,
        parent: &str,
        operation: &str,
        request_hash: &str,
    ) -> Result<Option<Admission>> {
        self.stored_receipt(owner, parent, operation)
            .await?
            .map(|(hash, result)| admission(&hash, request_hash, result))
            .transpose()
    }

    async fn stored_receipt(
        &self,
        owner: &str,
        parent: &str,
        operation: &str,
    ) -> Result<Option<(String, Option<String>)>> {
        let place = self.stay::<ReceiptTables>().await?;
        match place.home() {
            Some(home) => home.receipt(key(owner, parent, operation)).await,
            None => self.main_receipt(owner, parent, operation).await,
        }
    }

    pub async fn finish_agent_operation(
        &self,
        owner: &str,
        parent: &str,
        operation: &str,
        result: &Value,
    ) -> Result<()> {
        let encoded = serde_json::to_string(result)?;
        let place = self.stay::<ReceiptTables>().await?;
        let finished = if let Some(home) = place.home() {
            home.finish(key(owner, parent, operation), encoded).await?
        } else {
            const FINISH: &str = concat!(
                "UPDATE agent_api_operations SET result=$4 WHERE owner_user_id=$1 \
                 AND parent_session_id=$2 AND operation_id=$3 AND result IS NULL AND ",
                receipts_here!()
            );
            main!(
                self,
                db,
                sql::query(FINISH)
                    .bind(owner)
                    .bind(parent)
                    .bind(operation)
                    .bind(&encoded)
                    .execute(&db.pool)
                    .await?
                    .rows_affected()
                    == 1
            )
        };
        anyhow::ensure!(finished, "Agent operation was not pending");
        Ok(())
    }

    /// None: never observed. Some(None): admitted, outcome still uncertain.
    pub async fn agent_operation_receipt(
        &self,
        owner: &str,
        parent: &str,
        operation: &str,
    ) -> Result<Option<Option<Value>>> {
        self.stored_receipt(owner, parent, operation)
            .await?
            .map(|(_, result)| parsed(result))
            .transpose()
    }

    // Supervision audit uses these receipts. There is no second task, queue,
    // retry, or event store.

    /// Reopen only a proven zero-send reservation. Unknown and handed-off work
    /// are never eligible. The exact old receipt is the concurrency fence.
    pub async fn retry_unsent_superagent_operation(
        &self,
        owner: &str,
        parent: &str,
        operation: &str,
        previous: &Value,
        hash: &str,
    ) -> Result<bool> {
        const RETRY: &str = concat!(
            "UPDATE agent_api_operations SET result=NULL,request_hash=$5 WHERE owner_user_id=$1 \
             AND parent_session_id=$2 AND operation_id=$3 AND result=$4 AND ",
            receipts_here!()
        );
        anyhow::ensure!(
            operation.starts_with("sa-") && previous["status"] == "not_dispatched",
            "not an unsent supervision reservation"
        );
        let encoded = serde_json::to_string(previous)?;
        let place = self.stay::<ReceiptTables>().await?;
        if let Some(home) = place.home() {
            let key = key(owner, parent, operation);
            return home.reopen(key, encoded, hash.into()).await;
        }
        Ok(main!(
            self,
            db,
            sql::query(RETRY)
                .bind(owner)
                .bind(parent)
                .bind(operation)
                .bind(&encoded)
                .bind(hash)
                .execute(&db.pool)
                .await?
                .rows_affected()
                == 1
        ))
    }

    /// The rows of sessions that no longer exist, which stay in the main Store.
    async fn supervisions_of_deleted(
        &self,
        owner: &str,
        before: &(i64, String, String),
    ) -> Result<Vec<Supervision>> {
        Ok(main!(
            self,
            db,
            sql::query_as(
                "SELECT o.parent_session_id,o.operation_id,o.result,o.created_at_ms \
                 FROM agent_api_operations o WHERE o.owner_user_id=$1 AND o.operation_id LIKE 'sa-%' \
                 AND (o.created_at_ms,o.operation_id,o.parent_session_id)<($2,$3,$4) \
                 AND NOT EXISTS(SELECT 1 FROM sessions s WHERE s.id=o.parent_session_id)"
            )
            .bind(owner)
            .bind(before.0)
            .bind(&before.1)
            .bind(&before.2)
            .fetch_all(&db.pool)
            .await?
        ))
    }

    /// Bounded, newest first; pending means unknown and must never be replayed.
    pub async fn superagent_activity(
        &self,
        owner: &str,
        before: &(i64, String, String),
    ) -> Result<Vec<Value>> {
        let place = self.stay::<ReceiptTables>().await?;
        let rows: Vec<Supervision> = if let Some(home) = place.home() {
            let mut rows = home.supervisions(owner.into(), before.clone()).await?;
            let left = home.left_sessions().await?;
            if !left.is_empty() {
                let mut stayed = self.supervisions_of_deleted(owner, before).await?;
                stayed.retain(|row| left.contains(&row.0));
                rows.append(&mut stayed);
                rows.sort_by(|a, b| (b.3, &b.1, &b.0).cmp(&(a.3, &a.1, &a.0)));
                rows.truncate(100);
            }
            rows
        } else {
            let rows = main!(self, db, sql::query_as(
                "SELECT parent_session_id,operation_id,result,created_at_ms FROM agent_api_operations \
                 WHERE owner_user_id=$1 AND operation_id LIKE 'sa-%' AND (created_at_ms,operation_id,parent_session_id)<($2,$3,$4) \
                 ORDER BY created_at_ms DESC,operation_id DESC,parent_session_id DESC LIMIT 100")
                .bind(owner).bind(before.0).bind(&before.1).bind(&before.2).fetch_all(&db.pool).await?);
            self.still_in_main::<ReceiptTables>().await?;
            rows
        };
        rows.into_iter()
            .map(|(session, operation, result, at)| {
                Ok(json!({
                    "session_id":session,"operation":operation,"created_at_ms":at,
                    "result":parsed(result)?,
                }))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn concurrent_submission_crash_and_receipt_are_owner_and_parent_scoped() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", directory.path().to_owned())
            .await
            .unwrap();
        store.migrate().await.unwrap();
        exercise(&store).await;
    }

    #[tokio::test]
    #[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
    async fn postgres_agent_operation_admission_and_receipts() {
        let directory = tempfile::tempdir().unwrap();
        let url = std::env::var("COWBOY_TEST_POSTGRES_URL").expect("isolated database URL");
        let store = Store::connect(&url, directory.path().to_owned())
            .await
            .unwrap();
        store.migrate().await.unwrap();
        exercise(&store).await;
    }

    async fn exercise(store: &Store) {
        // A lookup never admits: a new operation stays new.
        assert!(
            store
                .lookup_agent_operation("owner", "parent", "op", "hash")
                .await
                .unwrap()
                .is_none()
        );
        let (a, b) = tokio::join!(
            store.admit_agent_operation("owner", "parent", "op", "hash"),
            store.admit_agent_operation("owner", "parent", "op", "hash")
        );
        let (a, b) = (a.unwrap(), b.unwrap());
        assert!(matches!(
            (&a, &b),
            (Admission::New, Admission::Existing(None))
                | (Admission::Existing(None), Admission::New)
        ));
        assert_eq!(
            store
                .admit_agent_operation("owner", "parent", "op", "changed")
                .await
                .unwrap(),
            Admission::Conflict
        );
        assert_eq!(
            store
                .agent_operation_receipt("foreign", "parent", "op")
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            store
                .agent_operation_receipt("owner", "other", "op")
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            store
                .agent_operation_receipt("owner", "parent", "op")
                .await
                .unwrap(),
            Some(None)
        );
        let receipt = json!({"status":"accepted"});
        store
            .finish_agent_operation("owner", "parent", "op", &receipt)
            .await
            .unwrap();
        assert_eq!(
            store
                .admit_agent_operation("owner", "parent", "op", "hash")
                .await
                .unwrap(),
            Admission::Existing(Some(receipt.clone()))
        );
        assert_eq!(
            store
                .agent_operation_receipt("owner", "parent", "op")
                .await
                .unwrap(),
            Some(Some(receipt))
        );
        assert!(matches!(
            store
                .lookup_agent_operation("owner", "parent", "op", "hash")
                .await
                .unwrap(),
            Some(Admission::Existing(_))
        ));
        assert!(matches!(
            store
                .lookup_agent_operation("owner", "parent", "op", "other")
                .await
                .unwrap(),
            Some(Admission::Conflict)
        ));
    }

    #[tokio::test]
    async fn reopened_store_keeps_pending_uncertain_and_completed_non_replayable() {
        let directory = tempfile::tempdir().unwrap();
        let url = format!(
            "sqlite://{}?mode=rwc",
            directory.path().join("receipts.sqlite").display()
        );
        let store = Store::connect(&url, directory.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        for op in ["pending", "complete"] {
            assert_eq!(
                store
                    .admit_agent_operation("owner", "parent", op, "hash")
                    .await
                    .unwrap(),
                Admission::New
            );
        }
        store
            .finish_agent_operation(
                "owner",
                "parent",
                "complete",
                &json!({"status":"accepted","domain_operation":"domain-1"}),
            )
            .await
            .unwrap();
        if let StorageBackend::Sqlite(db) = &store.backend {
            db.pool.close().await;
        }
        drop(store);
        let store = Store::connect(&url, directory.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        assert_eq!(
            store
                .admit_agent_operation("owner", "parent", "pending", "hash")
                .await
                .unwrap(),
            Admission::Existing(None)
        );
        assert_eq!(
            store
                .agent_operation_receipt("owner", "parent", "pending")
                .await
                .unwrap(),
            Some(None)
        );
        assert!(
            matches!(store.admit_agent_operation("owner", "parent", "complete", "hash").await.unwrap(), Admission::Existing(Some(value)) if value["domain_operation"] == "domain-1")
        );
        assert_eq!(
            store
                .admit_agent_operation("owner", "parent", "pending", "changed")
                .await
                .unwrap(),
            Admission::Conflict
        );
    }
}

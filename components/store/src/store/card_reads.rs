//! Projection-only access. Event bodies never enter the Card reader.
use super::{StorageBackend, Store, observed_sql as sql};
use anyhow::Result;
macro_rules! both {
    ($store:expr,$db:ident,$body:block) => {
        match &$store.backend {
            StorageBackend::Postgres($db) => $body,
            StorageBackend::Sqlite($db) => $body,
        }
    };
}
impl Store {
    pub async fn card_event_bounds(&self, id: &str) -> Result<(Option<i64>, Option<i64>)> {
        Ok(both!(self, db, {
            sql::query_as("SELECT (SELECT MIN(seq) FROM events WHERE session_id=$1),(SELECT MAX(seq) FROM events WHERE session_id=$1)").bind(id).fetch_one(&db.pool).await?
        }))
    }
    pub async fn card_positions(
        &self,
        id: &str,
        after: i64,
        high: i64,
        take: i64,
    ) -> Result<Vec<i64>> {
        anyhow::ensure!((1..=32).contains(&take), "invalid take");
        Ok(both!(self, db, {
            sql::query_scalar("SELECT seq FROM events WHERE session_id=$1 AND seq>$2 AND seq<=$3 ORDER BY seq LIMIT $4").bind(id).bind(after).bind(high).bind(take).fetch_all(&db.pool).await?
        }))
    }
    pub async fn card_route_ids(&self, owner: &str) -> Result<Vec<String>> {
        Ok(both!(self, db, {
            sql::query_scalar("SELECT id FROM routes WHERE owner_user_id=$1 ORDER BY id")
                .bind(owner)
                .fetch_all(&db.pool)
                .await?
        }))
    }
}

impl Store {
    /// Caller history and push receipts are read in one database snapshot.
    /// The caller cannot infer other owners' edit counts from a global tip.
    pub async fn card_history(
        &self,
        owner: &str,
    ) -> Result<Vec<(i64, String, Option<String>, bool)>> {
        Ok(both!(self, db, {
            sql::query_as("SELECT a.revision,a.projection,o.commit_oid,o.pushed FROM portolan_audit a JOIN portolan_outbox o ON a.revision=o.revision WHERE a.owner_id=$1 ORDER BY a.revision")
                .bind(owner).fetch_all(&db.pool).await?
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    async fn contract(url: Option<String>) {
        let dir = tempfile::tempdir().unwrap();
        let url = url.unwrap_or_else(|| {
            format!("sqlite://{}?mode=rwc", dir.path().join("card.db").display())
        });
        let db = Store::connect(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        db.migrate().await.unwrap();
        assert_eq!(db.card_event_bounds("absent").await.unwrap(), (None, None));
        assert!(
            db.card_positions("absent", 0, 10, 8)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(db.card_positions("absent", 0, 10, 33).await.is_err());
        assert!(db.card_route_ids("absent").await.unwrap().is_empty());
        assert!(db.card_history("absent").await.unwrap().is_empty());
    }
    #[tokio::test]
    async fn sqlite_card_readers() {
        contract(None).await;
    }
    #[tokio::test]
    #[ignore = "requires the isolated PostgreSQL fixture"]
    async fn postgres_card_readers() {
        contract(Some(std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap())).await;
    }
}

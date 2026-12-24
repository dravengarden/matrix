//! Disjoint replay namespaces and monotonic installation fences. Only identifiers
//! and the local commitment survive a restart, never signed artifacts.
use super::ProductUserSession;
use super::{StorageBackend, Store, observed_sql as sql};
use anyhow::{Result, ensure};

#[derive(sqlx::FromRow)]
pub struct Intent {
    pub binding: String,
    pub request_id: Option<String>,
    pub receipt_jti: Option<String>,
    pub expected_revision: Option<i64>,
    pub receipt_exp: Option<i64>,
    pub deadline: Option<i64>,
    pub started: i64,
}

macro_rules! database {
    ($store:expr, $pool:ident, $code:block) => {
        match $store.auth_rows()? {
            StorageBackend::Postgres(db) => {
                let $pool = &db.pool;
                $code
            }
            StorageBackend::Sqlite(db) => {
                let $pool = &db.pool;
                $code
            }
        }
    };
}

impl Store {
    pub async fn admit_v4_login(&self, request: &str, receipt: &str) -> Result<()> {
        database!(self, pool, {
            sql::query("INSERT INTO cardea_v4_logins(request_id,receipt_jti) VALUES($1,$2)")
                .bind(request)
                .bind(receipt)
                .execute(pool)
                .await?;
            Ok(())
        })
    }

    pub async fn admit_v4_proof(
        &self,
        audience: &str,
        principal: &str,
        jti: &str,
        iat: i64,
        exp: i64,
        now: i64,
    ) -> Result<()> {
        ensure!(
            iat >= 0 && iat <= now.saturating_add(10) && exp > now && exp > iat && exp - iat <= 60,
            "invalid holder proof lifetime"
        );
        let until = exp.max(iat.saturating_add(60)).saturating_add(10);
        database!(self, pool, {
            let mut tx = sql::begin(pool).await?;
            sql::query("DELETE FROM cardea_v4_proofs WHERE retain_until < $1")
                .bind(now)
                .execute(&mut *tx)
                .await?;
            sql::query("INSERT INTO cardea_v4_proofs(audience,principal_id,jti,retain_until) VALUES($1,$2,$3,$4)")
                .bind(audience).bind(principal).bind(jti).bind(until).execute(&mut *tx).await?;
            sql::commit(tx).await?;
            Ok(())
        })
    }

    pub async fn find_v4_intent(&self, id: &str) -> Result<Option<Intent>> {
        database!(self, pool, {
            Ok(sql::query_as("SELECT binding,request_id,receipt_jti,expected_revision,receipt_exp,deadline,started FROM cardea_v4_intents WHERE intent_id=$1")
                .bind(id).fetch_optional(pool).await?)
        })
    }

    pub async fn v4_intent(&self, id: &str) -> Result<Intent> {
        self.find_v4_intent(id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("unknown intent"))
    }

    pub async fn reserve_v4_intent(&self, id: &str, binding: &str) -> Result<Intent> {
        database!(self, pool, {
            sql::query("INSERT INTO cardea_v4_intents(intent_id,binding) VALUES($1,$2) ON CONFLICT(intent_id) DO NOTHING")
                .bind(id).bind(binding).execute(pool).await?;
        });
        let row = self.v4_intent(id).await?;
        ensure!(row.binding == binding, "installation binding changed");
        Ok(row)
    }

    pub async fn bind_v4_request(&self, id: &str, binding: &str, request: &str) -> Result<()> {
        database!(self, pool, {
            let updated=sql::query("UPDATE cardea_v4_intents SET request_id=$1 WHERE intent_id=$2 AND binding=$3 AND (request_id IS NULL OR request_id=$1)")
                .bind(request).bind(id).bind(binding).execute(pool).await?;
            ensure!(updated.rows_affected() == 1, "review changed");
            Ok(())
        })
    }

    /// Only the winner may call consume. All subsequent attempts require status.
    pub async fn prepare_v4_consume(
        &self,
        id: &str,
        binding: &str,
        request: &str,
        jti: &str,
        revision: i64,
        receipt_exp: i64,
    ) -> Result<bool> {
        database!(self, pool, {
            let updated=sql::query("UPDATE cardea_v4_intents SET receipt_jti=$1,expected_revision=$2,receipt_exp=$3 WHERE intent_id=$4 AND binding=$5 AND request_id=$6 AND receipt_jti IS NULL")
                .bind(jti).bind(revision).bind(receipt_exp).bind(id).bind(binding).bind(request).execute(pool).await?;
            Ok(updated.rows_affected() == 1)
        })
    }

    pub async fn confirm_v4_consume(
        &self,
        id: &str,
        binding: &str,
        jti: &str,
        deadline: i64,
    ) -> Result<()> {
        database!(self, pool, {
            let updated=sql::query("UPDATE cardea_v4_intents SET deadline=$1 WHERE intent_id=$2 AND binding=$3 AND receipt_jti=$4 AND deadline IS NULL")
                .bind(deadline).bind(id).bind(binding).bind(jti).execute(pool).await?;
            ensure!(updated.rows_affected() == 1, "admission unavailable");
            Ok(())
        })
    }

    pub async fn start_v4_install(
        &self,
        id: &str,
        current_binding: &str,
        now: i64,
    ) -> Result<bool> {
        database!(self, pool, {
            let updated=sql::query("UPDATE cardea_v4_intents SET started=1 WHERE intent_id=$1 AND binding=$2 AND deadline>$3 AND started=0")
                .bind(id).bind(current_binding).bind(now).execute(pool).await?;
            Ok(updated.rows_affected() == 1)
        })
    }
}

impl Store {
    pub fn select_cardea_profile(&mut self, subject: Option<&str>) {
        self.cardea_v4_subject = subject.map(Into::into);
    }

    fn accepts_cardea_session(&self, s: &super::ProductUserSession) -> bool {
        let v4 = s.auth_issuer.as_deref() == Some("https://cardea.stormbird.xyz/oauth2/v4");
        if s.auth_provider_id.as_deref() != Some("cardea") {
            return !v4;
        }
        match self.cardea_v4_subject.as_deref() {
            Some(subject) => v4 && s.auth_subject.as_deref() == Some(subject),
            None => !v4,
        }
    }

    /// Load a login session by stored token hash.
    ///
    /// # Errors
    /// Returns when the query fails.
    pub async fn user_session_by_token_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<ProductUserSession>> {
        let row = dispatch_auth!(self, user_session_by_token_hash(token_hash))?;
        Ok(row.filter(|s| self.accepts_cardea_session(s)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    async fn race_replays(store: &Store) -> Result<()> {
        let (left, right) = tokio::join!(
            store.admit_v4_login("login", "jti"),
            store.admit_v4_login("login", "jti")
        );
        assert_ne!(left.is_ok(), right.is_ok());
        let proof = || store.admit_v4_proof("aud", "x", "proof", 100, 120, 101);
        let (left, right) = tokio::join!(proof(), proof());
        assert_ne!(left.is_ok(), right.is_ok());
        store
            .admit_v4_proof("aud", "other", "proof", 100, 120, 101)
            .await?;
        store
            .admit_v4_proof("other", "x", "proof", 100, 120, 101)
            .await?;
        assert!(
            store
                .admit_v4_proof("aud", "x", "bad", 100, 161, 100)
                .await
                .is_err()
        );
        Ok(())
    }

    async fn contract(url: &str, root: &std::path::Path) -> Result<()> {
        let open = || Store::connect(url, root.join("artifacts"));
        let store = open().await?;
        store.migrate().await?;
        race_replays(&store).await?;
        store.reserve_v4_intent("id", "binding").await?;
        store.bind_v4_request("id", "binding", "request").await?;
        assert!(store.reserve_v4_intent("id", "changed").await.is_err());
        assert!(
            store
                .bind_v4_request("id", "binding", "different")
                .await
                .is_err()
        );
        let prepare = || store.prepare_v4_consume("id", "binding", "request", "receipt", 2, 200);
        let (left, right) = tokio::join!(prepare(), prepare());
        assert_ne!(left?, right?);
        drop(store);

        let store = open().await?;
        assert!(store.admit_v4_login("login", "different").await.is_err());
        assert!(store.admit_v4_login("different", "jti").await.is_err());
        assert!(
            store
                .admit_v4_proof("aud", "x", "proof", 170, 190, 170)
                .await
                .is_err()
        );
        store
            .admit_v4_proof("aud", "x", "proof", 171, 190, 171)
            .await?;
        let row = store.v4_intent("id").await?;
        assert_eq!(row.expected_revision, Some(2));
        assert_eq!(row.receipt_jti.as_deref(), Some("receipt"));
        assert_eq!(row.request_id.as_deref(), Some("request"));
        assert_eq!(row.deadline, None);
        assert_eq!(row.receipt_exp, Some(200));
        assert!(store.find_v4_intent("absent").await?.is_none());
        assert!(!store.start_v4_install("id", "binding", 100).await?);
        assert!(
            !store
                .prepare_v4_consume("id", "binding", "request", "receipt", 2, 200)
                .await?
        );
        store.reserve_v4_intent("other", "b").await?;
        assert!(
            store
                .bind_v4_request("other", "b", "request")
                .await
                .is_err()
        );
        store.bind_v4_request("other", "b", "other").await?;
        assert!(
            store
                .prepare_v4_consume("other", "b", "other", "receipt", 2, 200)
                .await
                .is_err()
        );
        assert!(
            store
                .confirm_v4_consume("id", "binding", "forged", 201)
                .await
                .is_err()
        );
        store
            .confirm_v4_consume("id", "binding", "receipt", 200)
            .await?;
        drop(store);

        let store = open().await?;
        assert_eq!(store.v4_intent("id").await?.deadline, Some(200));
        assert!(
            store
                .confirm_v4_consume("id", "binding", "receipt", 201)
                .await
                .is_err()
        );
        assert!(!store.start_v4_install("id", "changed", 160).await?);
        assert!(!store.start_v4_install("id", "binding", 200).await?);
        let start = || store.start_v4_install("id", "binding", 160);
        let (left, right) = tokio::join!(start(), start());
        assert_ne!(left?, right?);
        drop(store);
        let store = open().await?;
        assert_eq!(store.v4_intent("id").await?.started, 1);
        assert!(!store.start_v4_install("id", "binding", 161).await?);
        Ok(())
    }
    #[tokio::test]
    async fn sqlite_cardea_v4_restart_and_single_effect() -> Result<()> {
        let root = tempfile::tempdir()?;
        contract(
            &format!("sqlite://{}", root.path().join("store.sqlite").display()),
            root.path(),
        )
        .await
    }
    #[tokio::test]
    #[ignore = "isolated test-postgres fixture"]
    async fn postgres_cardea_v4_restart_and_single_effect() -> Result<()> {
        let root = tempfile::tempdir()?;
        contract(&std::env::var("COWBOY_TEST_POSTGRES_URL")?, root.path()).await
    }
}

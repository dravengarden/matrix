//! The frozen policies of many sessions. Controller startup asks for every
//! session, and one round trip for each of them took longer than the rest of
//! its step.
use super::*;
use std::collections::{HashMap, HashSet};

/// The evidence of every session, unverified.
struct Evidences {
    pending: HashSet<String>,
    rows: HashMap<String, Vec<Evidence>>,
}

impl Store {
    /// What [`Store::frozen_policy`] answers for each of `sessions`, in their
    /// order. Every row is verified on its own, so a bad one refuses only its
    /// own session. A session that the batch cannot answer is asked alone.
    pub async fn frozen_policies(&self, sessions: &[&str]) -> Vec<Result<Option<Snapshot>>> {
        let mut read = match self.read_evidences().await {
            Ok(read) => Some(read),
            Err(error) => {
                // One row that does not decode fails the whole read.
                tracing::warn!(%error, "reading the frozen policies one by one");
                None
            }
        };
        let mut answers = Vec::with_capacity(sessions.len());
        for session in sessions {
            let answer = match read.as_mut().and_then(|read| read.take(session)) {
                Some(answer) => answer,
                None => self.frozen_policy(session).await,
            };
            answers.push(answer);
        }
        answers
    }

    async fn read_evidences(&self) -> Result<Evidences> {
        const PENDING: &str = "SELECT session_id FROM session_policy_intents";
        macro_rules! read {
            ($db:expr, $evidence:expr) => {{
                let mut tx = sql::begin(&$db.pool).await?;
                let pending: Vec<String> = sql::query_scalar(PENDING).fetch_all(&mut *tx).await?;
                let rows: Vec<Evidence> = sql::query_as($evidence).fetch_all(&mut *tx).await?;
                sql::rollback(tx).await?;
                (pending, rows)
            }};
        }
        let (pending, evidences) = match &self.backend {
            StorageBackend::Postgres(db) => read!(
                db,
                evidence!(
                    "round(extract(epoch FROM s.created_at) * 1000)::bigint",
                    all
                )
            ),
            StorageBackend::Sqlite(db) => read!(db, evidence!("s.created_at_ms", all)),
        };
        let mut rows: HashMap<String, Vec<Evidence>> = HashMap::with_capacity(evidences.len());
        for row in evidences {
            rows.entry(row.session.clone()).or_default().push(row);
        }
        Ok(Evidences {
            pending: pending.into_iter().collect(),
            rows,
        })
    }
}

impl Evidences {
    /// `None` when the session has more than one row: only its own read says
    /// which of them counts.
    fn take(&mut self, session: &str) -> Option<Result<Option<Snapshot>>> {
        if self.pending.contains(session) {
            return Some(Err(anyhow::anyhow!("pending_policy_intent")));
        }
        let mut rows = self.rows.remove(session).unwrap_or_default();
        let row = rows.pop();
        rows.is_empty()
            .then(|| row.map(Evidence::verify).transpose())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::policy_profiles::{Input, REQUIRED};
    use std::collections::BTreeSet;

    async fn execute(store: &Store, statement: &str) {
        store.execute_for_test(statement).await.unwrap();
    }

    async fn store(ids: &[&str]) -> (tempfile::TempDir, Store) {
        store_at("sqlite::memory:", ids).await
    }

    /// Sessions `ids`, each with a valid frozen policy.
    async fn store_at(url: &str, ids: &[&str]) -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect(url, dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        for id in ids {
            let meta = crate::store::fixtures::session(id);
            store.insert_session(&meta).await.unwrap();
            macro_rules! origin {
                ($db:expr, $stamp:literal) => {
                    sql::query_as(concat!(
                        "SELECT machine_id, ",
                        $stamp,
                        " FROM sessions WHERE id = $1"
                    ))
                    .bind(id)
                    .fetch_one(&$db.pool)
                    .await
                    .unwrap()
                };
            }
            let (placement, incarnation): (String, i64) = match &store.backend {
                StorageBackend::Postgres(db) => {
                    origin!(db, "round(extract(epoch FROM created_at) * 1000)::bigint")
                }
                StorageBackend::Sqlite(db) => origin!(db, "created_at_ms"),
            };
            let scope = Scope {
                owner: "local".into(),
                session: (*id).to_owned(),
                incarnation,
                agent_no: 1,
                agent: "agent".into(),
                revision: 1,
                placement,
            };
            let floors = REQUIRED
                .iter()
                .copied()
                .chain([Input::Caller])
                .map(|kind| Floor {
                    kind,
                    id: "a".into(),
                    revision: 1,
                    policy: EffectivePolicy::default(),
                })
                .collect();
            let (digest, json) = Snapshot::admit(scope, BTreeSet::new(), floors)
                .unwrap()
                .encode()
                .unwrap();
            let json = json.replace('\'', "''");
            execute(
                &store,
                &format!("UPDATE session_agents SET agent_id='agent', agent_revision=1, policy_digest='{digest}', policy_snapshot='{json}' WHERE session_id='{id}'"),
            )
            .await;
            execute(
                &store,
                &format!("UPDATE sessions SET required_policy_schema=1 WHERE id='{id}'"),
            )
            .await;
        }
        (dir, store)
    }

    fn answer(result: &Result<Option<Snapshot>>) -> String {
        match result {
            Ok(Some(snapshot)) => snapshot.encode().unwrap().0,
            Ok(None) => "none".into(),
            Err(error) => format!("refused: {error:#}"),
        }
    }

    /// The batch and the single reads agree on every session.
    async fn answers(store: &Store, ids: &[&str]) -> Vec<String> {
        let batch: Vec<_> = store
            .frozen_policies(ids)
            .await
            .iter()
            .map(answer)
            .collect();
        for (id, batch) in ids.iter().zip(&batch) {
            assert_eq!(&answer(&store.frozen_policy(id).await), batch, "{id}");
        }
        batch
    }

    /// PostgreSQL takes one statement at a time.
    async fn execute_all(store: &Store, statements: &[&str]) {
        for statement in statements {
            execute(store, statement).await;
        }
    }

    const MIXED: [&str; 7] = ["a", "bad", "unbound", "pending", "legacy", "z", "unknown"];

    /// `unlink` lets an intent stand without the Agent that it names.
    async fn bad_row_contract(store: &Store, unlink: &str) {
        let good = answers(store, &MIXED).await;
        assert_eq!(good[6], "none");
        assert!(good[..6].iter().all(|row| !row.contains(' ')), "{good:?}");
        execute_all(store, &[
            "UPDATE session_agents SET policy_snapshot=policy_snapshot||' ' WHERE session_id='bad'",
            "UPDATE session_agents SET state='retired' WHERE session_id='unbound'",
            "UPDATE sessions SET required_policy_schema=NULL WHERE id='legacy'",
            unlink,
            "INSERT INTO session_policy_intents(session_id,owner_user_id,agent_id,agent_revision,inputs,required_policy_schema) VALUES('pending','root','agent',1,'[]',1)",
        ])
        .await;
        let mixed = answers(store, &MIXED).await;
        assert!(mixed[1].starts_with("refused: "), "{mixed:?}");
        assert_eq!(mixed[2], "refused: missing policy binding");
        assert_eq!(mixed[3], "refused: pending_policy_intent");
        assert_eq!(mixed[4], "none");
        assert_eq!((&mixed[0], &mixed[5]), (&good[0], &good[5]));
    }

    async fn second_agent_contract(store: &Store) {
        let ids = ["a", "bad", "z"];
        let good = answers(store, &ids).await;
        execute_all(
            store,
            &[
                "DROP INDEX session_agents_active_idx",
                "CREATE TABLE second_agent AS SELECT * FROM session_agents WHERE session_id='bad'",
                "UPDATE second_agent SET agent_no=2, policy_snapshot='{}'",
                "INSERT INTO session_agents SELECT * FROM second_agent",
            ],
        )
        .await;
        let twice = answers(store, &ids).await;
        assert_eq!((&twice[0], &twice[2]), (&good[0], &good[2]));
    }

    #[tokio::test]
    async fn a_bad_row_refuses_only_its_own_session() {
        let (_dir, store) = store(&MIXED[..6]).await;
        bad_row_contract(&store, "PRAGMA foreign_keys=OFF").await;
    }

    #[tokio::test]
    async fn a_second_active_agent_is_answered_like_the_single_read() {
        let (_dir, store) = store(&MIXED[..6]).await;
        second_agent_contract(&store).await;
    }

    #[tokio::test]
    #[ignore = "requires isolated PostgreSQL fixture; just test-postgres"]
    async fn postgres_batch_answers_like_the_single_reads() {
        const UNLINK: &str = "DO $$ DECLARE c record; BEGIN FOR c IN SELECT conname FROM pg_constraint WHERE conrelid='session_policy_intents'::regclass AND contype='f' LOOP EXECUTE format('ALTER TABLE session_policy_intents DROP CONSTRAINT %I', c.conname); END LOOP; END $$";
        let url = std::env::var("MATRIX_TEST_POSTGRES_URL").unwrap();
        let (_dir, store) = store_at(&url, &MIXED[..6]).await;
        // Startup reads the same rows through the policy check.
        store.load_startup_sessions(&HashSet::new()).await.unwrap();
        second_agent_contract(&store).await;
        execute(&store, "DELETE FROM session_agents WHERE agent_no=2").await;
        bad_row_contract(&store, UNLINK).await;
        let pins = HashSet::new();
        let refused = store.load_startup_sessions(&pins).await.err().unwrap();
        assert_eq!(refused.to_string(), "pending_policy_intent");
        execute(&store, "DELETE FROM session_policy_intents").await;
        assert!(store.load_startup_sessions(&pins).await.is_err());
    }

    #[tokio::test]
    async fn a_row_that_does_not_decode_refuses_only_its_own_session() {
        let ids = ["a", "damaged", "z"];
        let (_dir, store) = store(&ids).await;
        let good = answers(&store, &ids).await;
        execute(
            &store,
            "UPDATE session_agents SET policy_snapshot=X'ff00' WHERE session_id='damaged'",
        )
        .await;
        let mixed = answers(&store, &ids).await;
        assert!(mixed[1].starts_with("refused: "), "{mixed:?}");
        assert_eq!((&mixed[0], &mixed[2]), (&good[0], &good[2]));
    }
}

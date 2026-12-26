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
        // A marked session must give a refusal even if there is no legacy policy.
        const PENDING: &str = concat!(
            "SELECT session_id FROM session_policy_intents i WHERE ",
            main_session_state!("i.session_id"),
            " UNION SELECT substr(key,length('session_ledger:state:')+1) FROM settings WHERE key GLOB 'session_ledger:state:*'"
        );
        let (pending, evidences) = {
            let mut tx = sql::begin(&self.sqlite().pool).await?;
            let pending: Vec<String> = sql::query_scalar(PENDING).fetch_all(&mut *tx).await?;
            let rows: Vec<Evidence> = sql::query_as(evidence!("s.created_at_ms", all))
                .fetch_all(&mut *tx)
                .await?;
            sql::rollback(tx).await?;
            (pending, rows)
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
            let (placement, incarnation): (String, i64) =
                sql::query_as("SELECT machine_id, created_at_ms FROM sessions WHERE id = $1")
                    .bind(id)
                    .fetch_one(&store.sqlite().pool)
                    .await
                    .unwrap();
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
    #[tokio::test]
    async fn state_startup_skips_marked_policy_and_pending_intent() -> Result<()> {
        let (_dir, s) = store(&["marked", "plain"]).await;
        for id in ["marked", "absent"] {
            execute(
                &s,
                &format!(
                    "INSERT INTO settings(key,value) VALUES('{}{id}','1')",
                    crate::store::session_marks::STATE_MARK
                ),
            )
            .await;
        }
        execute_all(&s,&[
          "PRAGMA foreign_keys=OFF",
          "INSERT INTO session_policy_intents(session_id,owner_user_id,agent_id,agent_revision,inputs,required_policy_schema) VALUES('absent','example','agent',1,'[]',1),('marked','example','agent',1,'[]',1),('old','example','agent',1,'[]',1)",
          "UPDATE session_agents SET policy_snapshot='broken' WHERE session_id='marked'",
        ]).await;
        s.migrate().await?;
        let ids: Vec<String> =
            sql::query_scalar("SELECT session_id FROM session_policy_intents ORDER BY session_id")
                .fetch_all(&s.sqlite().pool)
                .await?;
        assert_eq!(ids, ["absent", "marked"]);
        let answers = s.frozen_policies(&["marked", "plain"]).await;
        assert!(answers[0].is_err());
        assert!(matches!(answers[1], Ok(Some(_))));
        Ok(())
    }
}

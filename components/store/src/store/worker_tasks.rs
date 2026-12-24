use crate::store::observed_sql as sql;
use anyhow::Result;
use matrix_wire::worker_task::{Report, Source};

use super::{
    PostgresStorage, SqliteStorage, StorageBackend, Store,
    managed_calls::ledger::{CallTables, reads},
    tasks::{TaskTables, commands},
};

#[derive(Clone, Debug, sqlx::FromRow)]
struct Row {
    worker_incarnation: String,
    source_rev: i64,
    source_kind: String,
    worker_exited: bool,
    observations_json: String,
}

#[derive(Clone, Debug)]
pub struct Observation {
    pub worker_incarnation: String,
    pub source_rev: i64,
    pub worker_exited: bool,
    pub report: Report,
}

fn stored_report(report: &Report) -> serde_json::Result<String> {
    if report.source == Source::RemoteClaudeKeeper {
        // Keep the JSON readable by Controllers that only know the previous
        // sources. They treat this report as observation-only. The indexed
        // source_kind retains the exact keeper identity for newer readers.
        return serde_json::to_string(&Report {
            source: Source::DirectNativeObserved,
            ..report.clone()
        });
    }
    serde_json::to_string(report)
}

const RETIRE_SUPERSEDED: &str = "UPDATE session_worker_task_observations SET worker_exited = TRUE
    WHERE session_id = $1 AND NOT worker_exited AND (worker_incarnation <> $2 OR $2 IS NULL)";

impl Store {
    pub async fn active_task_session_ids(&self) -> Result<Vec<String>> {
        // The old rows of what has moved do not end any more. In the order of the
        // move, and both are held until the end.
        let calls = self.stay::<CallTables>().await?;
        let tasks = self.stay::<TaskTables>().await?;
        let here = (tasks.home().is_none(), calls.home().is_none());
        let mut ids = match &self.backend {
            StorageBackend::Postgres(db) => db.active_task_session_ids(here).await,
            StorageBackend::Sqlite(db) => db.active_task_session_ids(here).await,
        }?;
        if let Some(home) = calls.home() {
            ids.extend(home.read::<CallTables, _>(reads::busy_parents).await?);
        }
        if let Some(home) = tasks.home() {
            ids.extend(
                home.read::<TaskTables, _>(commands::active_sessions)
                    .await?,
            );
        }
        ids.sort_unstable();
        ids.dedup();
        Ok(ids)
    }

    pub async fn observe_worker_tasks(
        &self,
        session: &str,
        worker: &str,
        revision: u64,
        report: &Report,
    ) -> Result<bool> {
        self.observe_current_worker_tasks(session, worker, revision, report, || true)
            .await
    }

    /// A retiring runtime may have been replaced while waiting for the
    /// session's write lock. Check ownership inside the serialized write,
    /// before an accepted report can retire another incarnation.
    pub async fn observe_current_worker_tasks(
        &self,
        session: &str,
        worker: &str,
        revision: u64,
        report: &Report,
        is_current: impl FnOnce() -> bool + Send,
    ) -> Result<bool> {
        anyhow::ensure!(!report.owner.is_empty() && report.owner.len() <= 256);
        anyhow::ensure!(report.tasks.len() <= 256);
        let revision = i64::try_from(revision)?;
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.observe_worker_tasks(session, worker, revision, report, is_current)
                    .await
            }
            StorageBackend::Sqlite(db) => {
                db.observe_worker_tasks(session, worker, revision, report, is_current)
                    .await
            }
        }
    }

    /// Retire observations without comparing revisions across incarnations.
    /// None means the session no longer has a worker.
    pub async fn retire_superseded_worker_tasks(
        &self,
        session: &str,
        active_worker_incarnation: Option<&str>,
    ) -> Result<u64> {
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.retire_superseded_worker_tasks(session, active_worker_incarnation)
                    .await
            }
            StorageBackend::Sqlite(db) => {
                db.retire_superseded_worker_tasks(session, active_worker_incarnation)
                    .await
            }
        }
    }

    /// Retire only an incarnation already observed to be gone. A passive
    /// observer's snapshot cannot authorize retiring an unseen incarnation
    /// that may have reported between the polling read and this write.
    pub async fn retire_worker_task_incarnation(&self, session: &str, worker: &str) -> Result<u64> {
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.retire_worker_task_incarnation(session, worker).await
            }
            StorageBackend::Sqlite(db) => db.retire_worker_task_incarnation(session, worker).await,
        }
    }

    pub async fn worker_task_observations(&self, session: &str) -> Result<Vec<Observation>> {
        let rows = match &self.backend {
            StorageBackend::Postgres(db) => db.worker_task_observations(session).await,
            StorageBackend::Sqlite(db) => db.worker_task_observations(session).await,
        }?;
        rows.into_iter()
            .map(|row| {
                let mut report: Report = serde_json::from_str(&row.observations_json)?;
                if row.source_kind == Source::RemoteClaudeKeeper.as_str() {
                    report.source = Source::RemoteClaudeKeeper;
                }
                Ok(Observation {
                    worker_incarnation: row.worker_incarnation,
                    source_rev: row.source_rev,
                    worker_exited: row.worker_exited,
                    report,
                })
            })
            .collect()
    }

    pub async fn observe_worker_tasks_exit(
        &self,
        session: &str,
        worker: &str,
        revision: u64,
    ) -> Result<()> {
        let revision = i64::try_from(revision)?;
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.observe_worker_tasks_exit(session, worker, revision)
                    .await
            }
            StorageBackend::Sqlite(db) => {
                db.observe_worker_tasks_exit(session, worker, revision)
                    .await
            }
        }
    }
}

macro_rules! queries {
    ($backend:ty, $deleted:literal, $begin:literal, $lock:literal) => {
        impl $backend {
            async fn active_task_session_ids(&self, (tasks, calls): (bool, bool)) -> Result<Vec<String>> {
                Ok(sql::query_scalar(concat!(
                    "SELECT session_id FROM background_commands WHERE $1 AND state IN ('starting','running','stopping')
                     UNION SELECT parent_session_id FROM subagent_sessions WHERE state IN ('starting','running')
                     UNION SELECT parent_session_id FROM managed_agent_calls WHERE $2 AND state IN ('queued','starting','running','waiting_input','stopping')
                     UNION SELECT observation.session_id FROM session_worker_task_observations observation
                     JOIN sessions s ON s.id = observation.session_id
                     LEFT JOIN session_widget_clears c ON c.session_id = s.id
                     WHERE NOT observation.worker_exited AND s.", $deleted, " IS NULL
                       AND COALESCE(c.generation, 0) = observation.clear_generation"
                )).bind(tasks).bind(calls).fetch_all(&self.pool).await?)
            }

            async fn observe_worker_tasks(
                &self, session: &str, worker: &str, revision: i64, report: &Report,
                is_current: impl FnOnce() -> bool + Send,
            ) -> Result<bool> {
                // Serialize accepted observations for a session, including
                // first reports from different incarnations. Otherwise two
                // concurrent inserts could each miss retiring the other.
                let mut tx = sql::labeled_begin(&self.pool, $begin, "worker_tasks::observe_worker_tasks").await?;
                let present: Option<String> = sql::query_scalar(concat!(
                    "SELECT id FROM sessions WHERE id = $1 AND ", $deleted, " IS NULL", $lock
                )).bind(session).fetch_optional(&mut *tx).await?;
                if present.is_none() || !is_current() {
                    sql::rollback(tx).await?;
                    return Ok(false);
                }
                let write = sql::query(concat!(
                    "INSERT INTO session_worker_task_observations (session_id, worker_incarnation,
                       source_rev, source_kind, owner_acp_session_id, clear_generation, observations_json)
                     SELECT s.id, $2, $3, $4, $5, COALESCE(c.generation, 0), $6
                     FROM sessions s LEFT JOIN session_widget_clears c ON c.session_id = s.id
                     WHERE s.id = $1 AND s.", $deleted, " IS NULL
                       AND NOT EXISTS (SELECT 1 FROM session_worker_task_observations old
                         WHERE old.session_id = s.id AND old.worker_incarnation = $2
                           AND (old.clear_generation <> COALESCE(c.generation, 0) OR old.worker_exited))
                     ON CONFLICT (session_id, worker_incarnation, source_kind, owner_acp_session_id)
                     DO UPDATE SET source_rev = excluded.source_rev,
                       observations_json = excluded.observations_json
                     WHERE session_worker_task_observations.source_rev < excluded.source_rev
                       AND session_worker_task_observations.clear_generation = excluded.clear_generation
                       AND NOT session_worker_task_observations.worker_exited"
                ))
                .bind(session).bind(worker).bind(revision).bind(report.source.as_str()).bind(&report.owner)
                .bind(stored_report(report)?).execute(&mut *tx).await?;
                let accepted = write.rows_affected() == 1;
                if accepted {
                    sql::query(RETIRE_SUPERSEDED)
                        .bind(session).bind(Some(worker)).execute(&mut *tx).await?;
                }
                sql::commit(tx).await?;
                Ok(accepted)
            }

            async fn retire_superseded_worker_tasks(&self, session: &str, active: Option<&str>) -> Result<u64> {
                Ok(sql::query(RETIRE_SUPERSEDED)
                    .bind(session).bind(active).execute(&self.pool).await?.rows_affected())
            }

            async fn retire_worker_task_incarnation(&self, session: &str, worker: &str) -> Result<u64> {
                Ok(sql::query(
                    "UPDATE session_worker_task_observations SET worker_exited = TRUE
                     WHERE session_id = $1 AND worker_incarnation = $2 AND NOT worker_exited"
                ).bind(session).bind(worker).execute(&self.pool).await?.rows_affected())
            }

            async fn worker_task_observations(&self, session: &str) -> Result<Vec<Row>> {
                Ok(sql::query_as(concat!(
                    "SELECT observation.worker_incarnation, observation.source_rev, observation.source_kind, observation.worker_exited,
                       observation.observations_json
                     FROM session_worker_task_observations observation
                     JOIN sessions s ON s.id = observation.session_id
                     LEFT JOIN session_widget_clears c ON c.session_id = s.id
                     WHERE s.id = $1 AND s.", $deleted, " IS NULL
                       AND COALESCE(c.generation, 0) = observation.clear_generation"
                )).bind(session).fetch_all(&self.pool).await?)
            }

            async fn observe_worker_tasks_exit(&self, session: &str, worker: &str, revision: i64) -> Result<()> {
                sql::query(
                    "UPDATE session_worker_task_observations SET worker_exited = TRUE, source_rev = $3
                     WHERE session_id = $1 AND worker_incarnation = $2 AND source_rev <= $3"
                ).bind(session).bind(worker).bind(revision).execute(&self.pool).await?;
                Ok(())
            }
        }
    };
}

queries!(PostgresStorage, "deleted_at", "BEGIN", " FOR UPDATE");
queries!(SqliteStorage, "deleted_at_ms", "BEGIN IMMEDIATE", "");

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_wire::worker_task::{EntityType, Status, Task, TaskKind};
    use serde_json::json;

    #[test]
    fn worker_tasks_legacy_and_extended_observations_json() {
        // Simulate a reader with only the legacy task fields.
        #[derive(serde::Deserialize)]
        struct LegacyTask {
            task_id: String,
            status: Status,
        }
        let legacy_json = json!({
            "source": "direct_native_observed",
            "owner": "native",
            "tasks": [{
                "entity_type": "tool", "task_id": "timer", "status": "running",
                "title": "Timer", "assignment_generation": null, "outcome": null
            }],
            "observed_at_ms": 100,
            "fresh": true
        });
        let mut report: Report = serde_json::from_value(legacy_json.clone()).unwrap();
        assert_eq!(serde_json::to_value(&report).unwrap(), legacy_json);
        let task = &mut report.tasks[0];
        assert_eq!(
            (
                task.task_kind,
                task.started_at_ms,
                task.due_at_ms,
                &task.detail
            ),
            (None, None, None, &None)
        );
        task.task_kind = Some(TaskKind::Timer);
        task.started_at_ms = Some(90);
        task.due_at_ms = Some(200);
        task.detail = Some("Reminder".into());
        task.background_confirmed = true;
        task.ended_at_ms = Some(160);
        let mut extended: serde_json::Value =
            serde_json::from_str(&stored_report(&report).unwrap()).unwrap();
        extended["tasks"][0]["future_field"] = json!("ignored");
        assert_eq!(
            serde_json::from_value::<Report>(extended.clone()).unwrap(),
            report
        );
        let old: LegacyTask = serde_json::from_value(extended["tasks"][0].clone()).unwrap();
        assert_eq!(old.task_id, "timer");
        assert_eq!(old.status, Status::Running);
    }

    async fn fixture_session(store: &Store, id: &str) {
        store
            .insert_session(
                &serde_json::from_value(json!({
                    "id": id, "provider": "antigravity", "machine_id": "hawk", "cwd": "/tmp",
                    "title": "task fixture", "origin": "api", "status": "running"
                }))
                .unwrap(),
            )
            .await
            .unwrap();
    }

    fn running_report() -> Report {
        Report {
            source: Source::DirectNativeObserved,
            owner: "native".into(),
            tasks: vec![Task {
                entity_type: EntityType::Tool,
                task_id: "timer".into(),
                assignment_generation: Some(2),
                can_cancel_terminal: false,
                status: Status::Running,
                title: "Timer".into(),
                outcome: None,
                task_kind: Some(TaskKind::Timer),
                background_confirmed: false,
                ended_at_ms: None,
                started_at_ms: Some(90),
                due_at_ms: Some(200),
                detail: Some("Inspect the fixture".into()),
            }],
            observed_at_ms: 100,
            fresh: true,
        }
    }

    async fn durable_observations(url: &str) {
        let root = tempfile::tempdir().unwrap();
        let id = format!("tasks-{}", uuid::Uuid::new_v4());
        let store = Store::connect(url, root.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        fixture_session(&store, &id).await;
        let mut report = running_report();
        report.tasks.push(Task {
            entity_type: EntityType::Terminal,
            task_id: "daemon".into(),
            assignment_generation: None,
            can_cancel_terminal: false,
            status: Status::Running,
            title: "Preview server".into(),
            outcome: None,
            task_kind: Some(TaskKind::Daemon),
            background_confirmed: false,
            ended_at_ms: None,
            started_at_ms: Some(90),
            due_at_ms: None,
            detail: None,
        });
        assert!(
            store
                .observe_worker_tasks(&id, "worker", 3, &report)
                .await
                .unwrap()
        );
        drop(store);
        let restored = Store::connect(url, root.path().join("artifacts"))
            .await
            .unwrap();
        let rows = restored.worker_task_observations(&id).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].report, report);
        report.tasks[0].status = Status::Done;
        assert!(
            restored
                .observe_worker_tasks(&id, "worker", 4, &report)
                .await
                .unwrap()
        );
        report.tasks[0].status = Status::Running;
        assert!(
            !restored
                .observe_worker_tasks(&id, "worker", 3, &report)
                .await
                .unwrap()
        );
        assert_eq!(
            restored.worker_task_observations(&id).await.unwrap()[0]
                .report
                .tasks[0]
                .status,
            Status::Done
        );
        restored
            .clear_conversation(&id, 110, None, None, None)
            .await
            .unwrap();
        assert!(
            restored
                .worker_task_observations(&id)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            !restored
                .active_task_session_ids()
                .await
                .unwrap()
                .contains(&id)
        );
        assert!(
            !restored
                .observe_worker_tasks(&id, "worker", 5, &report)
                .await
                .unwrap()
        );
        verify_keeper_compatibility(&restored, &id, report).await;
    }

    async fn verify_keeper_compatibility(restored: &Store, id: &str, report: Report) {
        let keeper = Report {
            source: Source::RemoteClaudeKeeper,
            tasks: vec![Task {
                entity_type: EntityType::Terminal,
                can_cancel_terminal: true,
                task_kind: None,
                background_confirmed: false,
                ended_at_ms: None,
                due_at_ms: None,
                ..report.tasks[0].clone()
            }],
            ..report
        };
        assert!(
            restored
                .observe_worker_tasks(id, "next-worker", 1, &keeper)
                .await
                .unwrap()
        );
        let persisted = match &restored.backend {
            StorageBackend::Postgres(db) => db.worker_task_observations(id).await,
            StorageBackend::Sqlite(db) => db.worker_task_observations(id).await,
        }
        .unwrap();
        assert_eq!(persisted.len(), 1);
        assert_eq!(persisted[0].source_kind, "remote_claude_keeper");
        let compatible: Report = serde_json::from_str(&persisted[0].observations_json).unwrap();
        assert_eq!(compatible.source, Source::DirectNativeObserved);
        assert_eq!(
            restored.worker_task_observations(id).await.unwrap()[0].report,
            keeper
        );
        assert!(
            !restored
                .observe_worker_tasks(id, "worker", 6, &keeper)
                .await
                .unwrap()
        );
        assert!(!restored.worker_task_observations(id).await.unwrap()[0].worker_exited);
    }

    async fn retirement_contract(url: &str) {
        let root = tempfile::tempdir().unwrap();
        let store = Store::connect(url, root.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let id = "retirement";
        let other = "unrelated";
        fixture_session(&store, id).await;
        fixture_session(&store, other).await;
        let report = running_report();
        verify_retire_on_report(&store, id, other, &report).await;
        verify_rejected_reports(&store, id, &report).await;
        verify_explicit_retirement(&store, id, other, &report).await;
        verify_concurrent_retirement(&store, &report).await;
    }

    async fn observe(
        store: &Store,
        session: &str,
        worker: &str,
        revision: u64,
        report: &Report,
    ) -> bool {
        store
            .observe_worker_tasks(session, worker, revision, report)
            .await
            .unwrap()
    }

    async fn observations(store: &Store, session: &str) -> Vec<Observation> {
        store.worker_task_observations(session).await.unwrap()
    }

    async fn verify_retire_on_report(store: &Store, id: &str, other: &str, report: &Report) {
        let child = Report {
            owner: "child".into(),
            ..report.clone()
        };
        for (session, worker, revision, observation) in [
            (id, "old", 100, report),
            (id, "old", 200, &child),
            (other, "old", 5, report),
            (id, "current", 2, report),
        ] {
            assert!(observe(store, session, worker, revision, observation).await);
        }
        let rows = observations(store, id).await;
        assert_eq!(rows.len(), 3);
        for row in rows {
            let (revision, original) =
                match (row.worker_incarnation.as_str(), row.report.owner.as_str()) {
                    ("old", "native") => (100, report),
                    ("old", "child") => (200, &child),
                    ("current", "native") => (2, report),
                    _ => panic!("unexpected observation: {row:?}"),
                };
            assert_eq!(row.worker_exited, row.worker_incarnation == "old");
            assert_eq!(row.source_rev, revision);
            assert_eq!(&row.report, original);
        }
        assert!(!observations(store, other).await[0].worker_exited);
        assert!(!observe(store, id, "old", 300, report).await);
        let late = Report {
            owner: "late-child".into(),
            ..report.clone()
        };
        assert!(!observe(store, id, "old", 301, &late).await);
        assert!(observe(store, id, "current", 3, &child).await);
        let rows = observations(store, id).await;
        assert_eq!(
            rows.iter()
                .filter(|row| !row.worker_exited)
                .map(|row| row.worker_incarnation.as_str())
                .collect::<Vec<_>>(),
            vec!["current", "current"]
        );
    }

    async fn verify_rejected_reports(store: &Store, id: &str, report: &Report) {
        // Recreate the legacy state left by a missed exit. A rejected report
        // must not change it, even when the other incarnation is unretired.
        store
            .execute_for_test(
                "UPDATE session_worker_task_observations SET worker_exited = FALSE
             WHERE session_id = 'retirement' AND worker_incarnation = 'old'",
            )
            .await
            .unwrap();
        assert!(!observe(store, id, "current", 1, report).await);
        assert!(
            !store
                .observe_current_worker_tasks(id, "unexpected", 1, report, || false)
                .await
                .unwrap()
        );
        assert!(
            observations(store, id)
                .await
                .iter()
                .all(|row| !row.worker_exited)
        );
    }

    async fn verify_explicit_retirement(store: &Store, id: &str, other: &str, report: &Report) {
        assert_eq!(
            store
                .retire_superseded_worker_tasks(id, Some("current"))
                .await
                .unwrap(),
            2
        );
        assert_eq!(
            store
                .retire_superseded_worker_tasks(id, Some("current"))
                .await
                .unwrap(),
            0
        );
        let active: Vec<_> = observations(store, id)
            .await
            .into_iter()
            .filter(|row| !row.worker_exited)
            .collect();
        assert_eq!(active.len(), 2);
        assert!(active.iter().all(|row| row.worker_incarnation == "current"));

        // A newer report can arrive between a passive poll and retirement.
        // Exact-incarnation retirement must never fence that unseen worker.
        assert!(observe(store, id, "next", 1, report).await);
        assert_eq!(
            store
                .retire_worker_task_incarnation(id, "current")
                .await
                .unwrap(),
            0
        );
        store
            .execute_for_test(
                "UPDATE session_worker_task_observations SET worker_exited = FALSE
             WHERE session_id = 'retirement' AND worker_incarnation = 'current'",
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .retire_worker_task_incarnation(id, "current")
                .await
                .unwrap(),
            2
        );
        assert_eq!(
            store
                .retire_worker_task_incarnation(id, "current")
                .await
                .unwrap(),
            0
        );
        assert!(observe(store, id, "next", 2, report).await);
        assert_eq!(
            store
                .retire_superseded_worker_tasks(id, None)
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            store
                .retire_superseded_worker_tasks(id, None)
                .await
                .unwrap(),
            0
        );
        assert_eq!(
            store.active_task_session_ids().await.unwrap(),
            vec![other.to_owned()]
        );

        store.delete_session(other).await.unwrap();
        assert!(!observe(store, other, "next", 1, report).await);
        assert_eq!(
            store
                .retire_superseded_worker_tasks(other, None)
                .await
                .unwrap(),
            1
        );
    }

    async fn verify_concurrent_retirement(store: &Store, report: &Report) {
        let id = "concurrent-retirement";
        fixture_session(store, id).await;
        let (first, second) = tokio::join!(
            store.observe_worker_tasks(id, "first", 100, report),
            store.observe_worker_tasks(id, "second", 1, report)
        );
        assert!(first.unwrap());
        assert!(second.unwrap());
        let rows = store.worker_task_observations(id).await.unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows.iter().filter(|row| !row.worker_exited).count(), 1);
    }

    #[tokio::test]
    async fn sqlite_worker_task_observations_survive_restart() {
        let dir = tempfile::tempdir().unwrap();
        durable_observations(&format!(
            "sqlite://{}",
            dir.path().join("store.db").display()
        ))
        .await;
    }

    #[tokio::test]
    #[ignore = "run nix develop -c just test-postgres"]
    async fn postgres_worker_task_observations_survive_restart() {
        durable_observations(&std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap()).await;
    }

    #[tokio::test]
    async fn sqlite_worker_tasks_retire_superseded_incarnations() {
        let dir = tempfile::tempdir().unwrap();
        retirement_contract(&format!(
            "sqlite://{}",
            dir.path().join("store.db").display()
        ))
        .await;
    }

    #[tokio::test]
    #[ignore = "run nix develop -c just test-postgres"]
    async fn postgres_worker_tasks_retire_superseded_incarnations() {
        retirement_contract(&std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap()).await;
    }
}

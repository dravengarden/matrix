//! Fixtures shared by the store's tests and the base crate's Hub tests.

use sqlx::postgres::PgPool;

use super::{StorageBackend, Store};

use crate::agent_model::Status;
use crate::model::{SessionMeta, SessionOrigin};

tokio::task_local! {
    static SQLITE_WRITE_LATCH: std::sync::Arc<SqliteWriteLatch>;
}

/// A one-shot checkpoint in an actual SQLite Store operation.
pub struct SqliteWriteLatch {
    site: &'static str,
    armed: std::sync::atomic::AtomicBool,
    panic_on_release: std::sync::atomic::AtomicBool,
    reached: tokio::sync::Notify,
    release: tokio::sync::Notify,
    exited: tokio::sync::Notify,
}

impl SqliteWriteLatch {
    pub fn new(site: &'static str) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            site,
            armed: true.into(),
            panic_on_release: false.into(),
            reached: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
            exited: tokio::sync::Notify::new(),
        })
    }

    pub async fn reached(&self) {
        self.reached.notified().await;
    }

    pub async fn exited(&self) {
        self.exited.notified().await;
    }

    pub fn panic_on_release(&self) {
        self.panic_on_release
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn release(&self) {
        self.release.notify_one();
    }

    pub(crate) fn current() -> Option<std::sync::Arc<Self>> {
        SQLITE_WRITE_LATCH.try_with(std::sync::Arc::clone).ok()
    }

    pub async fn scope<T>(self: &std::sync::Arc<Self>, work: impl Future<Output = T>) -> T {
        SQLITE_WRITE_LATCH.scope(self.clone(), work).await
    }

    pub(crate) async fn scope_optional<T>(
        latch: Option<std::sync::Arc<Self>>,
        work: impl Future<Output = T>,
    ) -> T {
        match latch {
            Some(latch) => SQLITE_WRITE_LATCH.scope(latch, work).await,
            None => work.await,
        }
    }

    pub(crate) async fn pause(site: &'static str) {
        if let Some(latch) = Self::current()
            && latch.site == site
            && latch.armed.swap(false, std::sync::atomic::Ordering::AcqRel)
        {
            let _exit = LatchExit(&latch.exited);
            latch.reached.notify_one();
            latch.release.notified().await;
            assert!(
                !latch
                    .panic_on_release
                    .load(std::sync::atomic::Ordering::Relaxed),
                "fixture panicked inside SQLite writer"
            );
        }
    }
}

struct LatchExit<'a>(&'a tokio::sync::Notify);

impl Drop for LatchExit<'_> {
    fn drop(&mut self) {
        self.0.notify_one();
    }
}

pub use sqlite_observe::{ErrorCounters, PoolLane};

/// A Web session on Machine `hawk` in workspace `cowboy`.
#[must_use]
pub fn session(id: &str) -> SessionMeta {
    SessionMeta {
        active_agent_no: 1,
        agent_count: 1,
        continued_from: None,
        handoff_resumed: false,
        forked_from: None,
        parent_session_id: None,
        sidebar_parent_id: None,
        trashed_with: None,
        parent_relation: None,
        delegation_task_id: None,
        startup_failed: false,
        history_unavailable: None,
        sidebar_detached: false,
        trigger: None,
        id: id.to_owned(),
        created_at_ms: None,
        provider: "codex".to_owned(),
        provider_version: String::new(),
        provider_generation_digest: String::new(),
        provider_account_id: crate::provider_account::ProviderAccountId::default(),
        provider_auth_generation: None,
        provider_behavior: None,
        machine_id: "hawk".to_owned(),
        workspace_id: Some("cowboy".to_owned()),
        workspace_name: Some("Cowboy".to_owned()),
        workspace_source_path: Some("/tmp/cowboy".to_owned()),
        execution_binding: None,
        cwd: "/tmp/cowboy-worktree".to_owned(),
        title: "Storage contract".to_owned(),
        status: Status::Starting,
        origin: SessionOrigin::Web,
        agent_session_id: None,
        paused: false,
        closing: false,
        system: false,
        subagent_parent_id: None,
        subagent_policy: None,
        swarm_id: None,
        swarm_coordinator_id: None,
        swarm_member_id: None,
        swarm_member_name: None,
        swarm_policy: None,
        workflow_id: None,
        workflow_parent_id: None,
        workflow_agent_id: None,
        workflow_agent_policy: None,
        context_used: 0,
        context_size: 0,
        usage: None,
        awaiting: None,
        attention: crate::model::SessionAttention::default(),
        background_tasks: 0,
        passive_background_tasks: 0,
        worker_pinned: false,
        supports_current_turn: false,
        btw: None,
        wrap_up_steering: false,
        recoverable_live_worker: false,
        provider_update: None,
        provider_update_available: None,
        resource_wait: None,
        next_schedule_ms: None,
        owner_user_id: None,
        owner_username: None,
        trashed_at_ms: None,
    }
}

/// The connection pool behind a store, for crates whose tests seed or inspect
/// rows directly (the base crate's Hub contracts).
pub enum TestPool<'a> {
    Postgres(&'a PgPool),
    Sqlite(&'a sqlx::SqlitePool),
}

impl Store {
    #[must_use]
    pub fn test_pool(&self) -> TestPool<'_> {
        match &self.backend {
            StorageBackend::Postgres(db) => TestPool::Postgres(&db.pool),
            StorageBackend::Sqlite(db) => TestPool::Sqlite(&db.pool),
        }
    }

    /// Take the transcript of `id` away to a ledger this process does not
    /// have, or bring it back.
    pub async fn hide_transcript(&self, id: &str, hidden: bool) -> anyhow::Result<()> {
        if hidden {
            self.mark_transcript(id, true).await
        } else {
            self.unmark_transcript(id).await
        }
    }
}

/// Advance a dormant fixture using the R1 journal and confirmed synthetic
/// exit proof. This module is excluded from ordinary product builds.
pub async fn advance_agent(
    store: &Store,
    id: &str,
    agent_no: u32,
    provider: &str,
    account: &str,
    native: Option<&str>,
) {
    try_advance_agent(store, id, agent_no, provider, account, native)
        .await
        .unwrap();
}

pub async fn try_advance_agent(
    store: &Store,
    id: &str,
    agent_no: u32,
    provider: &str,
    account: &str,
    native: Option<&str>,
) -> anyhow::Result<()> {
    use super::session_agents::advance::{AgentRef, ExitProof, Target};
    use crate::session_agent_key::SessionAgentKey;
    let old = store
        .load_restore_index()
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.meta.id == id)
        .unwrap()
        .meta;
    let key = SessionAgentKey::new(id, old.active_agent_no);
    let from = AgentRef {
        agent_no: old.active_agent_no,
        provider: old.provider,
        provider_account_id: old.provider_account_id.as_str().to_owned(),
    };
    let to = AgentRef {
        agent_no,
        provider: provider.into(),
        provider_account_id: account.into(),
    };
    let op = uuid::Uuid::new_v4().to_string();
    store
        .plan_agent_advance(&key, &op, &from, &to)
        .await
        .unwrap();
    store
        .phase_agent_advance(&key, &op, "planned", "stop_requested", None)
        .await
        .unwrap();
    store
        .phase_agent_advance(
            &key,
            &op,
            "stop_requested",
            "machine_advanced",
            Some(&ExitProof {
                tree_exited: true,
                stops_settled: true,
                admission_released: true,
            }),
        )
        .await
        .unwrap();
    store
        .commit_agent_advance(
            &key,
            &op,
            &Target {
                identity: to,
                version: "fixture".into(),
                digest: "fixture-digest".into(),
                auth_generation: Some(2),
                behavior: None,
                preferences: serde_json::json!({}),
                binding: None,
                native: native.map(str::to_owned),
            },
        )
        .await
}

/// Real file-backed WAL admission fixture: one write transaction owns the
/// lock and every other prewarmed main connection attempts a write. Readers
/// must prove progress while this guard is retained, not after a timeout
/// happens to release the writer. This helper is test-support only.
pub struct SqliteMainContention {
    pool: sqlx::SqlitePool,
    holder: sqlx::Transaction<'static, sqlx::Sqlite>,
    writers: tokio::task::JoinSet<()>,
}

impl SqliteMainContention {
    pub async fn hold(store: &Store) -> Self {
        use super::observed_sql as sql;
        let TestPool::Sqlite(pool) = store.test_pool() else {
            panic!("WAL fixture requires SQLite");
        };
        let cap = pool.options().get_max_connections();
        assert!(cap > 1, "WAL fixture requires a file database");
        let mut warmed = Vec::new();
        for _ in 0..cap {
            warmed.push(sql::acquire(pool).await.unwrap());
        }
        drop(warmed);
        let holder = sql::immediate(pool, "fixture::holder").await.unwrap();
        let mut waiting = Vec::new();
        for _ in 1..cap {
            waiting.push(sql::acquire(pool).await.unwrap());
        }
        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(cap as usize));
        let mut writers = tokio::task::JoinSet::new();
        for mut conn in waiting {
            let barrier = barrier.clone();
            writers.spawn(async move {
                barrier.wait().await;
                let waiter = sql::immediate_conn(&mut conn, "fixture::waiter")
                    .await
                    .unwrap();
                sql::rollback(waiter).await.unwrap();
            });
        }
        barrier.wait().await;
        let mut guard = Self {
            pool: pool.clone(),
            holder,
            writers,
        };
        guard.assert_held();
        guard
    }

    pub fn assert_held(&mut self) {
        assert_eq!(self.pool.size(), self.pool.options().get_max_connections());
        assert_eq!(self.pool.num_idle(), 0);
        assert!(
            self.writers.try_join_next().is_none(),
            "waiting writer finished before holder"
        );
    }

    pub async fn release(mut self) {
        self.assert_held();
        super::observed_sql::rollback(self.holder).await.unwrap();
        while let Some(writer) = self.writers.join_next().await {
            writer.unwrap();
        }
    }
}

#[cfg(test)]
/// A random transcript in which the notices echo, once or more, between
/// prompts, steers, answers, turn ends and stopped workers.
pub(crate) fn random_notice_echoes(
    rng: &mut rand::rngs::StdRng,
    session: &str,
    cmids: &[String],
) -> Vec<crate::model::Envelope> {
    use crate::agent_model::{Event, Status};
    use rand::Rng as _;
    let chunk = |kind: &str, steer: bool| {
        let mut update =
            serde_json::json!({"sessionUpdate": kind, "content": {"type": "text", "text": "x"}});
        if steer {
            update["_meta"] = serde_json::json!({"cowboyDelivery": "current_turn"});
        }
        Event::Update { update }
    };
    let end = |reason: &str| Event::TurnEnd {
        stop_reason: reason.into(),
        usage: None,
    };
    let stop = |status| Event::Lifecycle {
        status,
        detail: None,
    };
    (0..30)
        .map(|seq| {
            let pick = rng.gen_range(0..cmids.len());
            let notice = || Some(cmids[pick].clone());
            let (cmid, event) = match rng.gen_range(0..20) {
                0..=5 => (notice(), chunk("user_message_chunk", false)),
                6 => (notice(), chunk("user_message_chunk", true)),
                7 => (
                    Some(format!("user-{seq}")),
                    chunk("user_message_chunk", false),
                ),
                8 => (
                    Some(format!("steer-{seq}")),
                    chunk("user_message_chunk", true),
                ),
                9..=11 => (None, chunk("user_message_chunk", false)),
                12..=13 => (None, chunk("agent_message_chunk", false)),
                14..=16 => (None, end("end_turn")),
                17 => (None, end("cancelled")),
                18 => (None, stop(Status::Crashed)),
                _ => (None, stop(Status::Running)),
            };
            crate::model::Envelope {
                session_id: session.to_owned(),
                seq,
                cmid,
                event,
            }
        })
        .collect()
}

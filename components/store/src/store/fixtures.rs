//! Fixtures shared by the store's tests and the base crate's Hub tests.

pub(super) mod template;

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

    pub fn current() -> Option<std::sync::Arc<Self>> {
        SQLITE_WRITE_LATCH.try_with(std::sync::Arc::clone).ok()
    }

    pub async fn scope<T>(self: &std::sync::Arc<Self>, work: impl Future<Output = T>) -> T {
        SQLITE_WRITE_LATCH.scope(self.clone(), work).await
    }

    pub async fn scope_optional<T>(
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
        trash_kept: false,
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
        resource_wait_kind: None,
        resource_wait_action: None,
        prompts_held_mark: None,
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

    /// The first column of a query of a SQLite Store, as text.
    pub async fn texts(&self, query: &str) -> Vec<String> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            panic!("a SQLite Store");
        };
        let query = super::observed_sql::query_scalar::<sqlx::Sqlite, _>(query);
        query.fetch_all(&db.pool).await.unwrap()
    }

    /// Where the facts of turns are.
    #[must_use]
    pub fn facts_pool(&self) -> TestPool<'_> {
        TestPool::Sqlite(self.eval_ledger().unwrap().writer())
    }

    /// The same as [`Self::texts`], of the facts.
    pub async fn fact_texts(&self, query: &str) -> Vec<String> {
        let TestPool::Sqlite(pool) = self.facts_pool() else {
            panic!("a SQLite Store");
        };
        let query = super::observed_sql::query_scalar::<sqlx::Sqlite, _>(query);
        query.fetch_all(pool).await.unwrap()
    }

    /// Change the facts.
    pub async fn execute_facts(&self, statement: &str) {
        match self.facts_pool() {
            TestPool::Postgres(pool) => {
                let query = super::observed_sql::query(statement);
                query.execute(pool).await.unwrap();
            }
            TestPool::Sqlite(pool) => {
                let query = super::observed_sql::query(statement);
                query.execute(pool).await.unwrap();
            }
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
    store.plan_agent_advance(&key, &op, &from, &to).await?;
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

/// Take all main connections but one, until the answer is dropped. Work that
/// needs a second one while it holds the first then fails.
///
/// # Panics
/// Without a SQLite file.
pub async fn leave_one_connection(store: &Store) -> impl Send + use<> {
    let TestPool::Sqlite(pool) = store.test_pool() else {
        panic!("needs SQLite");
    };
    let mut taken = Vec::new();
    for _ in 1..pool.options().get_max_connections() {
        taken.push(super::observed_sql::acquire(pool).await.unwrap());
    }
    taken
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

/// Give a session of a closed Store so many more rows of about so many bytes.
pub fn fill_transcript(file: &std::path::Path, id: &str, rows: i64, bytes: i64) {
    let db = rusqlite::Connection::open(file).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    db.execute(
        "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i+1 FROM n WHERE i+1<?2)
         INSERT INTO events(session_id,seq,ts_ms,payload)
         SELECT id,next_seq+i,1,json_object('kind','update','update',json_object(
             'sessionUpdate','agent_thought_chunk',
             'content',json_object('type','text','text',hex(randomblob(?3/2)))))
         FROM sessions,n WHERE id=?1",
        rusqlite::params![id, rows, bytes],
    )
    .unwrap();
    db.execute(
        "UPDATE sessions SET next_seq=next_seq+?2 WHERE id=?1",
        rusqlite::params![id, rows],
    )
    .unwrap();
}

/// What a release checks that moves transcripts, with its floor in `dir`.
///
/// # Panics
/// When the file cannot be written.
#[must_use]
pub fn transcript_gate(dir: &std::path::Path) -> crate::transcript::import::Gate {
    let floor = dir.join("floor.json");
    let reader = crate::ledger_format::TRANSCRIPTS;
    let text = format!(r#"{{"schema":1,"readerSchema":{reader}}}"#);
    std::fs::write(&floor, text).unwrap();
    // The second has an account in a whole Controller without a login.
    crate::transcript::import::Gate::new(floor).moving(&["codex", "matrix-pi-openai"])
}

/// A Home ledger that keeps transcripts, as a later release will use it.
pub struct TranscriptHome {
    pub ledger: crate::actor_ledger::Ledger,
    dir: tempfile::TempDir,
}

impl TranscriptHome {
    /// Open the ledger and tell `store` where it is.
    pub async fn new(store: &Store) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = Self {
            ledger: Self::open(dir.path()),
            dir,
        };
        home.serve(store).await;
        home
    }

    /// Tell another Store of the same database where the ledger is.
    pub async fn serve(&self, store: &Store) {
        store.locate_transcripts(self.path()).await.unwrap();
        store.hold_fork_rows_in(self.ledger.clone());
    }

    fn open(home: &std::path::Path) -> crate::actor_ledger::Ledger {
        use crate::actor_ledger::{HomeWriter, Ledger, RecoveryEvidence, Startup};
        let evidence = RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        };
        let mut writer = HomeWriter::open(home, 10, 1_000, Startup::Live, evidence).unwrap();
        writer
            .install_core::<crate::transcript::sqlite::TranscriptTables>()
            .unwrap();
        Ledger::start(writer)
    }

    #[must_use]
    pub fn path(&self) -> std::path::PathBuf {
        self.dir.path().to_owned()
    }

    /// What a release checks that moves transcripts.
    #[must_use]
    pub fn gate(&self) -> crate::transcript::import::Gate {
        transcript_gate(self.dir.path())
    }

    /// Move the transcript of `id`, with the last worker events that the main
    /// Store has taken.
    pub async fn take(&self, store: &Store, id: &str, positions: &[(&str, u64)]) {
        use crate::transcript::import::{Handover, finish};
        use crate::transcript::position::Position;
        let positions = positions.iter().map(|(epoch, durable)| Position {
            worker_epoch: (*epoch).to_owned(),
            durable: *durable,
        });
        let handover = Handover {
            positions: positions.collect(),
            open_rows: Vec::new(),
        };
        finish(&self.gate(), store, &self.ledger, id, handover, 1)
            .await
            .unwrap();
    }

    /// Make every stored row older.
    pub fn age(&self, by_ms: i64) {
        let db = rusqlite::Connection::open(self.dir.path().join("home.sqlite3")).unwrap();
        db.execute(
            "UPDATE core_transcript_rows SET created_at_ms=created_at_ms-?1,
                 updated_at_ms=updated_at_ms-?1",
            [by_ms],
        )
        .unwrap();
    }

    /// Commit events to the ledger as the Hub's writer does, without their
    /// effects in the main Store.
    pub async fn append(&self, id: &str, events: Vec<crate::model::Envelope>) {
        let step = crate::transcript::writer::Decided {
            events,
            ..Default::default()
        };
        assert!(self.step(id, step).await);
    }

    /// The commit of `append`, for a caller that stores it.
    pub async fn commit_of(
        &self,
        id: &str,
        events: Vec<crate::model::Envelope>,
    ) -> crate::transcript::record::Commit {
        let step = crate::transcript::writer::Decided {
            events,
            ..Default::default()
        };
        let (mut writer, _) = self.decided(id, step).await;
        writer.prepare(now_ms()).unwrap()
    }

    /// The same for a freeze or a Clear. False if it was done before.
    pub async fn change(&self, id: &str, change: crate::transcript::writer::Change) -> bool {
        let step = crate::transcript::writer::Decided {
            change: Some(change),
            ..Default::default()
        };
        self.step(id, step).await
    }

    async fn step(&self, id: &str, step: crate::transcript::writer::Decided) -> bool {
        let (mut writer, new) = self.decided(id, step).await;
        while let Some(commit) = writer.prepare(now_ms()) {
            crate::transcript::sqlite::store(&self.ledger, std::sync::Arc::new(commit))
                .await
                .unwrap();
            writer.settled();
        }
        new
    }

    async fn decided(
        &self,
        id: &str,
        step: crate::transcript::writer::Decided,
    ) -> (crate::transcript::writer::TranscriptWriter, bool) {
        use crate::transcript::sqlite;
        use crate::transcript::writer::{TranscriptWriter, WriterPolicy};
        let (ledger, session) = (self.ledger.clone(), id.to_owned());
        let load = move || ledger.read(|db| sqlite::load(db, ledger.cas(), &session));
        let stored = tokio::task::spawn_blocking(load).await.unwrap().unwrap();
        let mut writer = TranscriptWriter::new(WriterPolicy::default());
        writer.open(id, stored.unwrap()).unwrap();
        let new = writer.decided(id, step, now_ms(), |_| None).unwrap();
        writer.flush();
        (writer, new)
    }

    /// Move the incidents of `store` into this ledger.
    pub async fn take_incidents(&self, store: &Store) -> anyhow::Result<()> {
        let floor = self.dir.path().join("incidents.json");
        let reader = crate::ledger_format::INCIDENTS;
        let text = format!(r#"{{"schema":1,"readerSchema":{reader}}}"#);
        std::fs::write(&floor, text).unwrap();
        store
            .move_incidents_for_test(&self.path(), &self.ledger, &floor)
            .await
    }

    /// The first two columns of a query of the ledger, as text.
    pub fn pairs(&self, query: &str) -> Vec<(String, String)> {
        let db = rusqlite::Connection::open(self.dir.path().join("home.sqlite3")).unwrap();
        let mut query = db.prepare(query).unwrap();
        let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)));
        rows.unwrap().map(Result::unwrap).collect()
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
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

use crate::managed_calls::{
    Request,
    lifecycle::{CallError, Placement, Record, State},
};

/// A review that nobody has started yet. `parent`, `call`, `child` and `request`
/// are IDs.
///
/// # Panics
/// When these make no valid request.
#[must_use]
pub fn managed_call(
    [parent, call, child, request]: [&str; 4],
    instruction: &str,
    notify: bool,
    now_ms: i64,
) -> (Record, Request) {
    let mut labels = serde_json::json!({});
    if notify {
        labels["notify"] = "parent".into();
    }
    let request = serde_json::json!({
        "schema": 1, "request_id": request, "purpose": "review", "instruction": instruction,
        "context": {"scope": "current-worktree"}, "access": "read-only",
        "conversation": {"mode": "fresh"}, "labels": labels,
    });
    let request = Request::parse(request.to_string().as_bytes()).expect("a valid request");
    let record = Record {
        schema: 1,
        call_id: call.into(),
        request_id: request.request_id.clone(),
        request_digest: request.digest(),
        provider: "codex".into(),
        purpose: request.purpose,
        access: request.access,
        labels: request.labels.clone(),
        placement: Placement {
            service_id: "svc-1".into(),
            parent_session_id: parent.into(),
            parent_revision: "r1".into(),
            machine_id: session(parent).machine_id,
            workspace_id: "project".into(),
            cwd: "/workspace".into(),
        },
        child_session_id: child.into(),
        state: State::Queued,
        revision: 1,
        created_at_ms: now_ms,
        updated_at_ms: now_ms,
        started_at_ms: None,
        finished_at_ms: None,
        configuration: None,
        provider_account_id: None,
        input_revision: None,
        result: None,
        runtime_machine_id: None,
        provider_version: None,
        provider_generation_digest: None,
        child_cursor: None,
        input_files: Vec::new(),
        cancel_requested_at_ms: None,
        error: None,
        preset: None,
        selection: None,
    };
    (record, request)
}

/// The same call one step later. Whether it may go there is not checked.
#[must_use]
pub fn managed_call_in(record: &Record, state: State, now_ms: i64) -> Record {
    let mut next = record.clone();
    next.state = state;
    next.revision += 1;
    next.updated_at_ms = now_ms.max(record.updated_at_ms);
    if state.terminal() {
        next.finished_at_ms = Some(next.updated_at_ms);
    }
    match state {
        State::Running => {
            next.started_at_ms = next.started_at_ms.or(Some(next.updated_at_ms));
        }
        State::Completed => {
            next.input_revision = Some(format!("sha256:{}", "a".repeat(64)));
            next.result = Some(serde_json::json!({
                "text": "done",
                "structured": {"review_complete": now_ms % 2 == 0, "verdict": "approve", "findings": []},
            }));
        }
        State::Failed => next.error = Some(CallError::new("provider_error", None)),
        _ => {}
    }
    next
}

/// A script of this session on `host-b` whose agents run on `host-a`.
#[must_use]
pub fn workflow(id: &str, parent: &str, now_ms: i64) -> super::workflows::types::AdmitWorkflow {
    super::workflows::types::AdmitWorkflow {
        workflow_id: id.into(),
        run_incarnation: format!("run-{id}"),
        parent_session_id: parent.into(),
        owner_user_id: String::new(),
        provider_account_id: String::new(),
        runtime_machine_id: "host-a".into(),
        target_machine_id: "host-b".into(),
        operation_id: format!("op-{id}"),
        args_hash: "hash".into(),
        description: "what it does".into(),
        cwd: "/tmp".into(),
        script_path: None,
        admitted_mode_rev: 2,
        parent_cutoff_seq: 3,
        trajectory_snapshot_json: "[1]".into(),
        definitions_json: "{\"a\":1}".into(),
        sync_wait_reserved: false,
        sync_wait_owner: None,
        sync_wait_lease_until_ms: None,
        deadline_ms: now_ms + 99,
        now_ms,
    }
}

/// An agent of [`workflow`] whose first turn answers `rpc`.
#[must_use]
pub fn workflow_agent(
    id: &str,
    of: &super::workflows::types::AdmitWorkflow,
    rpc: &str,
    now_ms: i64,
) -> super::workflows::types::AdmitWorkflowAgentRun {
    super::workflows::types::AdmitWorkflowAgentRun {
        agent_id: id.into(),
        workflow_id: of.workflow_id.clone(),
        parent_session_id: of.parent_session_id.clone(),
        session_id: format!("child-{id}"),
        owner_user_id: String::new(),
        provider_account_id: String::new(),
        runtime_machine_id: of.runtime_machine_id.clone(),
        target_machine_id: of.target_machine_id.clone(),
        create_rpc_id: format!("create-{id}"),
        rpc_id: rpc.into(),
        phase_name: None,
        role: Some("reader".into()),
        type_name: "t".into(),
        workspace_mode: super::workflows::types::WorkflowAgentWorkspaceMode::Inherit,
        workspace_path: "/w".into(),
        branch_name: None,
        model: "m".into(),
        enable_write_tools: false,
        enable_mcp_tools: false,
        system_prompt: None,
        single_shot: false,
        turn_token: format!("token-{id}"),
        schema_json: None,
        now_ms,
    }
}

/// Model a previous request whose connection has not finished rolling back.
/// Opening a new connection can itself wait for the writer, so warm the pool
/// first. A deferred snapshot upgrade fails immediately during this interval.
#[cfg(test)]
pub(crate) async fn behind_writer<T>(store: &Store, work: impl Future<Output = T>) -> T {
    use super::observed_sql as sql;
    let TestPool::Sqlite(pool) = store.test_pool() else {
        panic!("needs SQLite");
    };
    let held = leave_one_connection(store).await;
    let tx = sql::immediate(pool, "fixture::behind_writer")
        .await
        .unwrap();
    drop(held);
    let release = async {
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        sql::rollback(tx).await.unwrap();
    };
    tokio::join!(work, release).0
}

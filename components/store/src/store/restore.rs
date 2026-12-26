//! Restore metadata and transcript tails have separate types. A cold session
//! never masquerades as a loaded session with an empty log.
use super::policy_profiles::fence::verify_sqlite_policies;
use super::*;
use sqlx::{Sqlite, pool::PoolConnection};

#[cfg(test)]
mod benchmark;
pub(super) mod columns;
mod history;
mod pins;

pub use columns::holds_session;
pub use history::{RestoreHistory, TranscriptUnavailable};

/// The first row of a native fork: its context already has a prompt.
pub(super) const FORK_ORIGIN: &str = "cowboy_fork_origin";

/// Persisted metadata needed for the phase-one Hub shell, with no events.
pub struct RestoreIndexRow {
    pub meta: SessionMeta,
    pub event_count: u64,
    pub next_seq: u64,
    pub queue: Vec<QueuedMessage>,
    pub drafts: Vec<QueuedMessage>,
    pub config_options: Option<serde_json::Value>,
    pub config_preferences: serde_json::Value,
    pub mobile_review_state: serde_json::Value,
    pub folder_id: Option<String>,
    pub last_event_at_ms: Option<i64>,
    /// Latest native-context boundary/evidence, read from a compact event index.
    pub context_marker: Option<String>,
    pub turn_control_evidence: bool,
    pub awaiting_provider_recovery: bool,
    pub first_event_seq: Option<u64>,
    pub last_event_seq: Option<u64>,
    /// Why the transcript cannot be read now. What this row says about it is
    /// then not known, and the session gets no tail.
    pub unavailable: Option<String>,
    /// The columns that have something else than this release can read. Here
    /// they look empty, so nothing may be stored over them.
    pub unreadable: Vec<&'static str>,
    /// It has a Provider behavior that this release cannot read.
    pub behavior_unreadable: bool,
}

impl Store {
    /// The sessions whose row says that a worker starts, or runs without a turn.
    pub async fn sessions_stored_as_started(&self) -> Result<Vec<String>> {
        macro_rules! read {
            ($db:expr, $deleted:literal) => {
                sql::query_scalar::<_, String>(concat!(
                    "SELECT id FROM sessions WHERE ",
                    $deleted,
                    " IS NULL AND status IN ('starting','running') ORDER BY id"
                ))
                .fetch_all(&$db.pool)
                .await?
            };
        }
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => read!(db, "deleted_at"),
            StorageBackend::Sqlite(db) => read!(db, "deleted_at_ms"),
        })
    }
}

/// A loaded bounded canonical transcript. An empty vector here really means
/// the read completed; it is not an unloaded marker.
pub struct RestoreTail {
    pub events: Vec<Envelope>,
    pub reached_start: bool,
    /// For a moved session, what the index says about the same moment.
    pub history: Option<RestoreHistory>,
}

/// Startup result; the optional tail explicitly distinguishes cold sessions.
pub struct StartupSession {
    pub index: RestoreIndexRow,
    pub tail: Option<RestoreTail>,
}

impl RestoreIndexRow {
    /// Additional pins (watches, call parents, wakeups and recovery work)
    /// are supplied from the durable authorities by the startup coordinator.
    pub fn requires_tail(&self, pinned: &HashSet<String>) -> bool {
        pinned.contains(&self.meta.id)
            || matches!(
                self.meta.status,
                Status::Starting | Status::Running | Status::Busy
            )
            || !self.queue.is_empty()
            || self.drafts.iter().any(|row| row.schedule.is_some())
            || (self.meta.status == Status::Crashed
                && self.awaiting_provider_recovery
                && self.meta.trashed_at_ms.is_none())
    }

    /// A durable marker supersedes inference from the bounded resident log.
    /// The indexed marker covers the entire canonical history; gaps alone
    /// cannot prove a user turn.
    pub fn context_has_user_message(&self) -> bool {
        self.history().context_has_user_message()
    }

    /// A first-launch proof uses complete durable sequence coverage (or the
    /// existing monotonic checkpoint), not just the bounded in-memory tail.
    /// Unknown, missing or turn-bearing history never proves an unused launch.
    pub fn startup_history_only(&self, checkpoint: Option<u64>) -> bool {
        self.history()
            .startup_history_only(self.meta.status, checkpoint)
    }

    fn with_tail(self, tail: RestoreTail) -> LoadedSession {
        LoadedSession {
            meta: self.meta,
            events: tail.events,
            event_count: self.event_count,
            reached_start: tail.reached_start,
            next_seq: self.next_seq,
            queue: self.queue,
            drafts: self.drafts,
            config_options: self.config_options,
            config_preferences: self.config_preferences,
            mobile_review_state: self.mobile_review_state,
            folder_id: self.folder_id,
            last_event_at_ms: self.last_event_at_ms,
        }
    }
}

/// Durable boundary of a particular automation command, independently of
/// how many events have accumulated since it was echoed.
pub struct AutomationTurnEvidence {
    pub echo_seq: Option<u64>,
    pub stop_reason: Option<String>,
    pub interrupted: bool,
}

impl Store {
    pub async fn automation_turn_evidence(
        &self,
        session: &str,
        cmid: Option<&str>,
    ) -> Result<AutomationTurnEvidence> {
        let mut rows = self.transcript(session).await?;
        let (echo_seq, boundary) = if let Some(cmid) = cmid {
            match rows.latest_echo(cmid).await? {
                Some(echo) => (Some(echo), rows.turn_boundary(echo, cmid).await?),
                None => (None, None),
            }
        } else {
            let latest = transcripts::Find {
                kinds: &[transcript_steps::TURN_END],
                order: transcripts::Order::Newest,
                limit: 1,
                ..transcripts::Find::default()
            };
            (None, rows.find(&latest).await?.pop())
        };
        let ended = boundary
            .as_ref()
            .map(|row| row.text("/kind") == Some("turn_end"));
        Ok(AutomationTurnEvidence {
            echo_seq,
            interrupted: ended == Some(false),
            stop_reason: boundary.and_then(|row| row.text("/stop_reason").map(str::to_owned)),
        })
    }
}

impl Store {
    /// Read session metadata independently of any transcript payload. This
    /// startup API assumes the Controller's normal quiescent restore window.
    pub async fn load_restore_index(&self) -> Result<Vec<RestoreIndexRow>> {
        let mut index = self.read_index().await?;
        self.complete_index(&mut index).await?;
        Ok(index)
    }

    async fn read_index(&self) -> Result<Vec<RestoreIndexRow>> {
        self.verify_policy_index().await?;
        match &self.backend {
            StorageBackend::Postgres(backend) => backend.load_restore_index().await,
            StorageBackend::Sqlite(backend) => backend.load_restore_index().await,
        }
    }

    /// The same index for Controller startup, where the disk is cold and
    /// nothing is served yet: SQLite reads its parts and the policy check side
    /// by side. A failed read fails startup, whichever it is.
    ///
    /// The second list has the rows of the sessions in `left_out`. Nothing else
    /// is read for them.
    async fn load_startup_index(
        &self,
        left_out: &HashSet<String>,
    ) -> Result<(Vec<RestoreIndexRow>, Vec<RestoreIndexRow>)> {
        let index = self.read_startup_index().await?;
        let (old, mut index): (Vec<_>, Vec<_>) = index
            .into_iter()
            .partition(|row| left_out.contains(&row.meta.id));
        self.complete_index(&mut index).await?;
        Ok((index, old))
    }

    async fn read_startup_index(&self) -> Result<Vec<RestoreIndexRow>> {
        if let StorageBackend::Sqlite(backend) = &self.backend {
            let policies =
                async |mut conn: PoolConnection<Sqlite>| verify_sqlite_policies(&mut conn).await;
            if let Some(index) = backend.load_restore_index_beside(policies).await? {
                return Ok(index);
            }
            tracing::info!("reading the restore index in sequence");
        }
        self.read_index().await
    }

    async fn complete_index(&self, index: &mut [RestoreIndexRow]) -> Result<()> {
        self.index_moved_transcripts(index).await?;
        self.arrange_sessions(index).await;
        self.place_restored(index).await?;
        Ok(())
    }

    /// Read the tail matching an index row. The caller must fence writes and
    /// deletion/reset between reading the index and installing this tail.
    pub async fn load_restore_tail(&self, id: &str, event_count: u64) -> Result<RestoreTail> {
        self.frozen_policy(id).await?;
        if let Some(tail) = self.moved_restore_tail(id).await? {
            return Ok(tail);
        }
        match &self.backend {
            StorageBackend::Postgres(backend) => backend.load_restore_tail(id, event_count).await,
            StorageBackend::Sqlite(backend) => backend.load_restore_tail(id, event_count).await,
        }
    }

    /// Read only live/pinned tails, preserving the stable metadata order.
    /// The caller supplies the complete additional durable pin set.
    pub async fn load_startup_sessions(
        &self,
        pinned: &HashSet<String>,
    ) -> Result<Vec<StartupSession>> {
        let all = self.load_startup_beside(pinned, &HashSet::new()).await?;
        Ok(all.0)
    }

    /// The same without the sessions in `left_out`. Of these the caller gets
    /// only the rows of the index, without what the transcript says.
    pub async fn load_startup_beside(
        &self,
        pinned: &HashSet<String>,
        left_out: &HashSet<String>,
    ) -> Result<(Vec<StartupSession>, Vec<RestoreIndexRow>)> {
        let (index, old) = self.load_startup_index(left_out).await?;
        let loaded = self.load_tails(index, |index| index.requires_tail(pinned));
        Ok((loaded.await?, old))
    }

    /// Compatibility API for callers that require all retained tails.
    pub async fn load_all(&self) -> Result<Vec<LoadedSession>> {
        let index = self.load_restore_index().await?;
        self.load_tails(index, |_| true)
            .await?
            .into_iter()
            .map(|session| {
                let tail = session
                    .tail
                    .context("eager restore must include every tail")?;
                Ok(session.index.with_tail(tail))
            })
            .collect()
    }

    async fn load_tails(
        &self,
        index: Vec<RestoreIndexRow>,
        needs_tail: impl Fn(&RestoreIndexRow) -> bool,
    ) -> Result<Vec<StartupSession>> {
        attach_selected_tails(index, needs_tail, |id, count| async move {
            self.load_restore_tail(&id, count).await
        })
        .await
    }
}

async fn attach_selected_tails<F, Fut>(
    index: Vec<RestoreIndexRow>,
    needs_tail: impl Fn(&RestoreIndexRow) -> bool,
    mut read: F,
) -> Result<Vec<StartupSession>>
where
    F: FnMut(String, u64) -> Fut,
    Fut: std::future::Future<Output = Result<RestoreTail>>,
{
    use futures::{StreamExt as _, TryStreamExt as _};
    futures::stream::iter(index.into_iter().map(|index| {
        let wanted = index.unavailable.is_none() && needs_tail(&index);
        let tail = wanted.then(|| read(index.meta.id.clone(), index.event_count));
        async move {
            let mut index = index;
            let tail = match tail {
                Some(read) => match read.await {
                    Ok(tail) => Some(tail),
                    // One damaged session does not stop the others.
                    Err(error) if error.is::<TranscriptUnavailable>() => {
                        index.unavailable = Some(format!("{error:#}"));
                        None
                    }
                    Err(error) => return Err(error),
                },
                None => None,
            };
            Ok(StartupSession { index, tail })
        }
    }))
    .buffered(4)
    .try_collect()
    .await
}

impl PostgresStorage {
    pub(super) async fn load_restore_index(&self) -> Result<Vec<RestoreIndexRow>> {
        let session_rows: Vec<SessionRow> = sql::query_as::<_, SessionRow>(&format!(
            "SELECT id, COALESCE((SELECT agent_no FROM session_agents WHERE session_id=sessions.id AND state='active'),1) AS active_agent_no, (SELECT COUNT(*) FROM session_agents WHERE session_id=sessions.id) AS agent_count, round(extract(epoch FROM created_at) * 1000)::bigint AS created_at_ms, provider, provider_version, provider_generation_digest, \
             provider_account_id, provider_auth_generation, provider_behavior, machine_id, workspace_id, workspace_name, workspace_source_path, \
             execution_binding, cwd, title, origin, status, agent_session_id, \
             system, next_seq, queue, drafts, \
             config_options, config_preferences, mobile_review_state, folder_id, trashed_at_ms, last_usage, \
             COALESCE(owner_user_id, CASE WHEN required_policy_schema=1 THEN 'local' END) AS owner_user_id, \
             (SELECT username FROM users WHERE users.id = sessions.owner_user_id) AS owner_username, \
             (SELECT count(*) FROM events WHERE session_id = sessions.id) AS event_count, \
             (SELECT min(seq) FROM events WHERE session_id = sessions.id) AS first_event_seq, \
             (SELECT max(seq) FROM events WHERE session_id = sessions.id) AS last_event_seq, \
             (SELECT CASE WHEN payload->'update'->>'sessionUpdate' = '{switch_marker}' AND payload->'update'->>'resumesNative' = 'true' THEN 'user_message_chunk' ELSE payload->'update'->>'sessionUpdate' END FROM events \
              WHERE session_id = sessions.id AND payload->>'kind' = 'update' \
                AND payload->'update'->>'sessionUpdate' IN ('user_message_chunk','cowboy_fork_origin',{boundaries}) \
              ORDER BY seq DESC LIMIT 1) AS context_marker, \
             EXISTS(SELECT 1 FROM events WHERE session_id = sessions.id AND ( \
                payload->>'kind' IS NULL \
                OR (payload->>'kind' = 'lifecycle' AND NOT COALESCE(payload->>'status' IN ('starting','running','exited','crashed'), FALSE)) \
                OR (payload->>'kind' = 'update' AND payload->'update'->>'sessionUpdate' IS NULL))) AS turn_control_evidence, \
             COALESCE((SELECT COALESCE(strpos(payload->>'detail', 'Provider authentication required - ') > 0, FALSE) \
              FROM events WHERE session_id = sessions.id AND (payload->>'kind' = 'turn_end' \
                OR (payload->>'kind' = 'lifecycle' AND payload->>'status' = 'crashed' AND payload->>'detail' IS NOT NULL)) \
                ORDER BY seq DESC LIMIT 1), FALSE) AS awaiting_provider_recovery, \
             (SELECT (extract(epoch FROM ts) * 1000)::bigint FROM events \
              WHERE session_id = sessions.id AND NOT (payload->>'kind' = 'lifecycle' \
                OR (payload->>'kind' = 'update' AND payload->'update'->>'sessionUpdate' IN ({}))) \
              ORDER BY seq DESC LIMIT 1) AS last_event_at_ms \
             FROM sessions WHERE deleted_at IS NULL ORDER BY position ASC NULLS LAST, created_at ASC",
            crate::model::NON_ACTIVITY_SESSION_UPDATES_SQL,
            boundaries = crate::context_rollover::boundary_updates_sql(),
            switch_marker = crate::context_rollover::AGENT_SWITCH_UPDATE,
        ))
        .fetch_all(&self.pool)
        .await
        .context("SELECT sessions")?;

        let mut out = Vec::with_capacity(session_rows.len());
        for mut row in session_rows {
            let id = row.id.clone();
            let Ok(account_id) = row.provider_account_id.clone().try_into() else {
                tracing::warn!(session_id = %id, "Skipping session with invalid Provider account identity");
                continue;
            };
            let event_count = u64::try_from(row.event_count).unwrap_or(0);
            let last_event_at_ms = row.last_event_at_ms;
            let next_seq = u64::try_from(row.next_seq).unwrap_or(0);
            let mut columns = columns::Columns::default();
            let queue = columns.messages("queue", Some(row.queue.take()));
            let drafts = columns.messages("drafts", Some(row.drafts.take()));
            let last_usage = columns.usage(row.last_usage.take());
            let config_options = row.config_options.clone();
            let config_preferences = if row.config_preferences.is_object() {
                row.config_preferences.clone()
            } else {
                serde_json::json!({})
            };
            let mobile_review_state = row.mobile_review_state.clone();
            let folder_id = row.folder_id.clone();
            out.push(RestoreIndexRow {
                context_marker: row.context_marker.clone(),
                turn_control_evidence: row.turn_control_evidence,
                awaiting_provider_recovery: row.awaiting_provider_recovery,
                first_event_seq: row.first_event_seq.and_then(|seq| u64::try_from(seq).ok()),
                last_event_seq: row.last_event_seq.and_then(|seq| u64::try_from(seq).ok()),
                behavior_unreadable: session_metadata::is_behavior_unreadable(
                    row.provider_behavior.as_ref(),
                ),
                meta: row.into_meta(account_id, last_usage),
                event_count,
                next_seq,
                queue,
                drafts,
                config_options,
                config_preferences,
                mobile_review_state,
                folder_id,
                last_event_at_ms,
                unavailable: None,
                unreadable: columns.unreadable(),
            });
        }
        Ok(out)
    }

    pub(super) async fn load_restore_tail(
        &self,
        id: &str,
        event_count: u64,
    ) -> Result<RestoreTail> {
        let event_rows: Vec<EventRow> = sql::query_as::<_, EventRow>(
            "WITH recent AS MATERIALIZED ( \
                     SELECT seq, payload FROM events \
                     WHERE session_id = $1 ORDER BY seq DESC LIMIT $2 \
                 ), sized AS ( \
                     SELECT seq, payload, \
                            row_number() OVER (ORDER BY seq DESC) AS recent_rank, \
                            sum(octet_length(payload::text) + $4) \
                                OVER (ORDER BY seq DESC) AS cumulative_bytes \
                     FROM recent \
                 ) \
                 SELECT sized.seq, sized.payload \
                 FROM sized \
                 WHERE sized.recent_rank = 1 OR sized.cumulative_bytes <= $3 \
                 ORDER BY sized.seq DESC",
        )
        .bind(id)
        .bind(i64::try_from(crate::model::HOT_TAIL).unwrap_or(i64::MAX))
        .bind(i64::try_from(crate::model::HOT_TAIL_MAX_BYTES).unwrap_or(i64::MAX))
        .bind(i64::try_from(id.len().saturating_add(64)).unwrap_or(i64::MAX))
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("SELECT events for {id}"))?;

        let mut reached_start = event_count <= u64::try_from(event_rows.len()).unwrap_or(u64::MAX);
        let mut events = Vec::with_capacity(event_rows.len());
        for er in event_rows.into_iter().rev() {
            let seq_for_log = er.seq;
            // Degrade a single undecodable event to a SKIP (with a warn), not a
            // hard error: one corrupt/legacy row must not fail the whole
            // `load_all` and so block the daemon from starting at all (that
            // bricks EVERY session — a blank UI for the user). Same
            // "tolerate one bad row" philosophy as queue/drafts
            // below. The skipped seq leaves a gap, which the client tolerates.
            let mut payload = er.payload;
            // The echoed prompt's cmid survives a restart so the restored
            // Hub can refuse a resent submit and a reloaded client can retire
            // its outbox entry from the snapshot.
            let cmid = crate::persistence::take_persisted_cmid(&mut payload);
            let event: Event = match serde_json::from_value(payload) {
                Ok(ev) => ev,
                Err(e) => {
                    tracing::warn!(
                        error = %e,
                        session = %id,
                        seq = seq_for_log,
                        "skipping undecodable event during restore",
                    );
                    continue;
                }
            };
            let seq = u64::try_from(er.seq).unwrap_or(0);
            events.push(Envelope {
                session_id: id.to_owned(),
                seq,
                event,
                cmid,
            });
        }
        if crate::persistence::bound_restored_hot_log(&mut events) {
            reached_start = false;
        }
        Ok(RestoreTail {
            events,
            reached_start,
            history: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn seed_sessions(store: &Store) {
        let mut all_events = Vec::new();
        let mut highwaters = HashMap::new();
        for (id, status) in [
            ("cold", Status::Exited),
            ("busy", Status::Busy),
            ("running", Status::Running),
            ("starting", Status::Starting),
            ("queued", Status::Exited),
            ("scheduled", Status::Exited),
            ("watch", Status::Exited),
            ("cold-crashed", Status::Crashed),
            ("cold-missing-id", Status::Exited),
            ("auth-recovery", Status::Crashed),
        ] {
            let mut meta = fixtures::session(id);
            meta.status = status;
            meta.agent_session_id = (id != "cold-missing-id").then(|| format!("native-{id}"));
            store.insert_session(&meta).await.unwrap();
            store
                .update_agent_session_id(id, meta.agent_session_id.as_deref())
                .await
                .unwrap();
            all_events.push(Envelope {
                session_id: id.to_owned(),
                seq: 0,
                cmid: Some(format!("cmid-{id}")),
                event: if id == "auth-recovery" {
                    Event::Lifecycle { status: Status::Crashed, detail: Some(format!("{}credentials changed", crate::provider_behavior::PROVIDER_AUTH_REQUIRED_PREFIX)) }
                } else {
                    Event::Update {
                        update: serde_json::json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":id}}),
                    }
                },
            });
            highwaters.insert(id.to_owned(), 1);
        }
        let queued: QueuedMessage =
            serde_json::from_value(serde_json::json!({"id":"qid-a","text":"queued"})).unwrap();
        let scheduled: QueuedMessage = serde_json::from_value(
            serde_json::json!({"id":"qid-b","text":"scheduled","schedule":{"fire_at_ms":12345}}),
        )
        .unwrap();
        store
            .update_pending("queued", &[queued], &[])
            .await
            .unwrap();
        store
            .update_pending("scheduled", &[], &[scheduled])
            .await
            .unwrap();
        store
            .upsert_event_batch(&all_events, &highwaters)
            .await
            .unwrap();

        store.upsert_wakeup("watch", 12345, "wake").await.unwrap();
    }

    #[tokio::test]
    async fn selective_restore_loads_only_live_and_explicitly_pinned_tails() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        seed_sessions(&store).await;
        let pins = store.load_restore_recovery_pins().await.unwrap();
        assert_eq!(pins, HashSet::from(["watch".to_owned()]));
        let index = store.load_restore_index().await.unwrap();
        let mut read_ids = HashSet::new();
        let selected = attach_selected_tails(
            index,
            |row| row.requires_tail(&pins),
            |id, count| {
                read_ids.insert(id.clone());
                let store = &store;
                async move { store.load_restore_tail(&id, count).await }
            },
        )
        .await
        .unwrap();
        assert_eq!(
            read_ids,
            HashSet::from(
                [
                    "busy",
                    "running",
                    "starting",
                    "queued",
                    "scheduled",
                    "watch",
                    "auth-recovery"
                ]
                .map(str::to_owned)
            )
        );
        let production = store.load_startup_sessions(&pins).await.unwrap();
        assert_eq!(
            production
                .iter()
                .map(|row| (&row.index.meta.id, row.tail.is_some()))
                .collect::<Vec<_>>(),
            selected
                .iter()
                .map(|row| (&row.index.meta.id, row.tail.is_some()))
                .collect::<Vec<_>>(),
        );
        assert_eq!(selected.len(), 10);
        for session in selected {
            let id = &session.index.meta.id;
            assert_eq!(session.index.event_count, 1);
            assert_eq!(session.index.next_seq, 1);
            assert_eq!(
                session.index.last_event_at_ms.is_some(),
                id != "auth-recovery"
            );
            assert_eq!(session.tail.is_some(), !id.starts_with("cold"), "{id}");
            let tail = match session.tail {
                Some(tail) => tail,
                None => store
                    .load_restore_tail(id, session.index.event_count)
                    .await
                    .unwrap(),
            };
            assert!(tail.reached_start);
            assert_eq!(tail.events.len(), 1);
            assert_eq!(
                tail.events[0].cmid.as_deref(),
                Some(format!("cmid-{id}").as_str())
            );
            assert_eq!(tail.events[0].seq, 0);
        }
    }

    #[tokio::test]
    async fn durable_projection_proves_context_and_startup_without_cold_tail() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let mut meta = fixtures::session("legacy-failure");
        meta.status = Status::Crashed;
        store.insert_session(&meta).await.unwrap();
        let mut context = fixtures::session("context");
        context.status = Status::Exited;
        store.insert_session(&context).await.unwrap();
        let mut gaps = fixtures::session("canonical-gap");
        gaps.status = Status::Exited;
        store.insert_session(&gaps).await.unwrap();
        let rows = [
            Envelope {
                session_id: meta.id.clone(),
                seq: 0,
                cmid: None,
                event: Event::Lifecycle {
                    status: Status::Crashed,
                    detail: Some("failed before work".into()),
                },
            },
            Envelope {
                session_id: context.id.clone(),
                seq: 0,
                cmid: None,
                event: Event::Update {
                    update: serde_json::json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"hello"}}),
                },
            },
            Envelope {
                session_id: gaps.id.clone(),
                seq: 8,
                cmid: None,
                event: Event::Lifecycle {
                    status: Status::Exited,
                    detail: None,
                },
            },
        ];
        let mut highwaters = HashMap::from([
            (meta.id.clone(), 1),
            (context.id.clone(), 1),
            (gaps.id.clone(), 9),
        ]);
        store.upsert_event_batch(&rows, &highwaters).await.unwrap();
        let selected = store.load_startup_sessions(&HashSet::new()).await.unwrap();
        assert!(selected.iter().all(|row| row.tail.is_none()));
        let gap = selected
            .iter()
            .find(|row| row.index.meta.id == gaps.id)
            .unwrap();
        assert!(!gap.index.context_has_user_message());
        let failed = selected
            .iter()
            .find(|row| row.index.meta.id == meta.id)
            .unwrap();
        assert!(failed.index.startup_history_only(None));
        assert!(!failed.index.context_has_user_message());
        let used = selected
            .iter()
            .find(|row| row.index.meta.id == context.id)
            .unwrap();
        assert!(used.index.context_has_user_message());
        assert!(!used.index.startup_history_only(None));

        highwaters.insert(context.id.clone(), 2);
        let cleared = Envelope {
            session_id: context.id.clone(),
            seq: 1,
            cmid: None,
            event: Event::Update {
                update: serde_json::json!({"sessionUpdate":"context_cleared"}),
            },
        };
        store
            .upsert_event_batch(&[cleared], &highwaters)
            .await
            .unwrap();
        let index = store.load_restore_index().await.unwrap();
        let used = index.iter().find(|row| row.meta.id == context.id).unwrap();
        assert!(!used.context_has_user_message());
        assert!(!used.startup_history_only(None));
    }
}

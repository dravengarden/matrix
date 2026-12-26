//! Phase-one bounded-tail admission. Metadata shells retain all existing
//! identity and queue-repair semantics; only their transcript is deferred.
mod transcript_view;
pub use transcript_view::TranscriptView;

use super::context_rollover::BoundaryEvents as _;
use super::{
    Hub, QueuedMessage, RestoredSession, Session, context_rollover, hub_dispatch_origin,
    restored_owner_turn, session_attention,
};
use anyhow::Context as _;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Default)]
pub(super) struct Metrics {
    hydrations: parking_lot::Mutex<BTreeMap<&'static str, u64>>,
    joined: AtomicU64,
    errors: AtomicU64,
    elapsed_ms: AtomicU64,
    compatibility_reads: AtomicU64,
}

/// Small durable list inputs needed before a cold transcript is opened.
#[derive(Debug, Clone, Copy, Default)]
pub struct ColdRestoreProjection {
    pub context_has_user_message: bool,
    pub startup_history_only: bool,
    pub awaiting_provider_recovery: bool,
    /// The history could not be read, so the rest is not known.
    pub history_unavailable: bool,
}

pub(super) struct ColdTail {
    flight: Arc<tokio::sync::Mutex<()>>,
    awaiting_provider_recovery: bool,
    pub(super) deferred_dispatches: Vec<crate::prompt_origin::PromptDispatchRecord>,
}

impl ColdTail {
    pub(super) fn new(projection: &ColdRestoreProjection) -> Self {
        Self {
            flight: Arc::new(tokio::sync::Mutex::new(())),
            awaiting_provider_recovery: projection.awaiting_provider_recovery,
            deferred_dispatches: Vec::new(),
        }
    }
}

impl Hub {
    /// Preserve global queue/draft ID repair order even for cold shells.
    pub(super) fn repair_restored_pending(
        &self,
        session_id: &str,
        queue: &mut Vec<QueuedMessage>,
        drafts: &mut Vec<QueuedMessage>,
        seen: &mut HashSet<String>,
    ) -> (bool, bool) {
        use crate::agent_model::LEGACY_AUTO_CONTINUE_PREFIX;
        let mut healed = self.park_handed_off_rows(session_id, queue, drafts);
        healed |= self.holds_cancels(session_id);
        let queue_len = queue.len();
        let drafts_len = drafts.len();
        queue.retain(|message| {
            !message
                .cmid
                .as_deref()
                .is_some_and(|cmid| cmid.starts_with(LEGACY_AUTO_CONTINUE_PREFIX))
        });
        drafts.retain(|message| {
            !message
                .cmid
                .as_deref()
                .is_some_and(|cmid| cmid.starts_with(LEGACY_AUTO_CONTINUE_PREFIX))
        });
        let removed_legacy_continuation = queue.len() != queue_len || drafts.len() != drafts_len;
        for m in queue.iter_mut().chain(drafts.iter_mut()) {
            if !seen.insert(m.id.clone()) {
                m.id = self.repaired_qid(&m.id);
                seen.insert(m.id.clone());
                healed = true;
            }
        }
        (healed, removed_legacy_continuation)
    }

    /// Restore shells alongside already-loaded live sessions. The coordinator
    /// must establish all live pins and admit every full-state ingress through
    /// ensure_resident before calling this startup path.
    pub fn restore_reconciling_runtime_with_cold_tails(
        &self,
        sessions: Vec<RestoredSession>,
        cold_projections: &HashMap<String, ColdRestoreProjection>,
    ) {
        self.restore_impl(sessions, &[], true, cold_projections);
    }

    /// A cold shell can be reconciled without its tail only when a terminal
    /// registry entry adds no new status, detail, or binding evidence.
    pub fn cold_terminal_matches(
        &self,
        worker: &crate::runtime_wire::WorkerSnapshot,
        status: super::Status,
    ) -> bool {
        self.inner
            .sessions
            .lock()
            .get(&worker.session_id)
            .is_some_and(|s| {
                s.cold_tail.is_some()
                    && s.meta.status == status
                    && worker.exit_detail.is_none()
                    && worker.config_options.is_none()
                    && worker.context_used.is_none()
                    && !worker.native_cycle_active
                    && worker
                        .agent_session_id
                        .as_ref()
                        .is_none_or(|id| s.meta.agent_session_id.as_ref() == Some(id))
                    && worker.launch.as_ref().is_none_or(|launch| {
                        launch.provider == s.meta.provider
                            && launch.provider_version == s.meta.provider_version
                            && launch.provider_auth_generation == s.meta.provider_auth_generation
                            && launch.provider_generation_digest
                                == s.meta.provider_generation_digest
                            && launch.provider_account_id == s.meta.provider_account_id
                            && launch.execution_binding == s.meta.execution_binding
                    })
            })
    }

    pub fn session_is_cold(&self, id: &str) -> bool {
        self.inner
            .sessions
            .lock()
            .get(id)
            .is_some_and(|s| s.cold_tail.is_some())
    }

    /// A restored Trash row can resume Provider-auth recovery once visible.
    pub fn cold_awaits_provider_recovery(&self, id: &str) -> bool {
        self.inner
            .sessions
            .lock()
            .get(id)
            .and_then(|session| session.cold_tail.as_ref())
            .is_some_and(|tail| tail.awaiting_provider_recovery)
    }

    /// Materialize a cold transcript once. A cancelled waiter or failed read
    /// leaves the marker intact, so another caller can retry. Never hold the
    /// sessions lock across a Store await.
    pub async fn ensure_resident(&self, id: &str, reason: &'static str) -> anyhow::Result<bool> {
        self.ensure_resident_by(id, reason, false).await
    }

    /// Only the focused HTTP bootstrap may own a flight on the content
    /// reservation. If a background flight already owns it, join that
    /// same flight (and its main-pool wait) rather than loading twice.
    pub async fn ensure_resident_for_bootstrap(&self, id: &str) -> anyhow::Result<bool> {
        self.ensure_resident_by(id, "session_bootstrap", true).await
    }

    async fn ensure_resident_by(
        &self,
        id: &str,
        reason: &'static str,
        foreground: bool,
    ) -> anyhow::Result<bool> {
        self.ensure_resident_with(id, reason, |count| async move {
            let store = self
                .inner
                .residency_store
                .lock()
                .clone()
                .context("cold session has no durable Store")?;
            if self.lacks_durable_output(id) {
                self.learn_durable_output(id, store.worker_positions(id).await?);
            }
            if foreground {
                store.content_reads().load_restore_tail(id, count).await
            } else {
                store.load_restore_tail(id, count).await
            }
        })
        .await
    }

    /// Compatibility bulk reads use a disposable bounded tail, never a
    /// resident lease. Recheck the cold watermark after the Store await so a
    /// concurrent Clear/admission cannot publish the old transcript.
    pub async fn read_client_snapshot(
        &self,
        id: &str,
    ) -> anyhow::Result<Option<(Vec<super::Envelope>, bool)>> {
        let (flight, count, seq, status) = {
            let sessions = self.inner.sessions.lock();
            let Some(session) = sessions.get(id) else {
                return Ok(None);
            };
            let Some(cold) = &session.cold_tail else {
                return Ok(Some(bounded_snapshot(&session.log, session.reached_start)));
            };
            (
                Arc::clone(&cold.flight),
                session.event_count,
                session.next_seq,
                session.meta.status,
            )
        };
        let store = self
            .inner
            .residency_store
            .lock()
            .clone()
            .context("cold session has no durable Store")?;
        let mut tail = store.load_restore_tail(id, count).await?;
        self.inner
            .residency_metrics
            .compatibility_reads
            .fetch_add(1, Ordering::Relaxed);
        let sessions = self.inner.sessions.lock();
        let Some(session) = sessions.get(id) else {
            return Ok(None);
        };
        let Some(cold) = &session.cold_tail else {
            return Ok(Some(bounded_snapshot(&session.log, session.reached_start)));
        };
        anyhow::ensure!(
            Arc::ptr_eq(&flight, &cold.flight)
                && session.event_count == count
                && session.next_seq == seq
                && session.meta.status == status,
            "session changed during snapshot read"
        );
        session_attention::prepare_restored_log(
            &mut tail.events,
            status,
            self.inner.store_tx.is_some(),
            &mut tail.reached_start,
        );
        Ok(Some(bounded_snapshot(&tail.events, tail.reached_start)))
    }

    /// Install the read authority before publishing any cold metadata shell.
    pub fn set_residency_store(&self, store: crate::store::Store) {
        *self.inner.residency_store.lock() = Some(store);
    }

    /// Return the installed durable Store handle, if configured.
    #[must_use]
    pub fn residency_store(&self) -> Option<crate::store::Store> {
        self.inner.residency_store.lock().clone()
    }

    pub(super) async fn ensure_resident_with<F, Fut>(
        &self,
        id: &str,
        reason: &'static str,
        read: F,
    ) -> anyhow::Result<bool>
    where
        F: FnOnce(u64) -> Fut,
        Fut: std::future::Future<Output = anyhow::Result<crate::store::RestoreTail>>,
    {
        let flight = {
            let sessions = self.inner.sessions.lock();
            let Some(session) = sessions.get(id) else {
                return Ok(false);
            };
            let Some(cold) = &session.cold_tail else {
                return Ok(true);
            };
            Arc::clone(&cold.flight)
        };
        let metrics = &self.inner.residency_metrics;
        let _guard = match flight.try_lock() {
            Ok(guard) => guard,
            Err(_) => {
                metrics.joined.fetch_add(1, Ordering::Relaxed);
                flight.lock().await
            }
        };
        let (count, next_seq, status) = {
            let sessions = self.inner.sessions.lock();
            let Some(session) = sessions.get(id) else {
                return Ok(false);
            };
            let Some(cold) = &session.cold_tail else {
                return Ok(true);
            };
            anyhow::ensure!(
                Arc::ptr_eq(&cold.flight, &flight),
                "session residency generation changed"
            );
            (session.event_count, session.next_seq, session.meta.status)
        };
        let started = std::time::Instant::now();
        let tail = match read(count).await {
            Ok(tail) => tail,
            Err(error) => {
                metrics.errors.fetch_add(1, Ordering::Relaxed);
                if error.is::<crate::store::TranscriptUnavailable>() {
                    self.hold_for_history(id);
                }
                return Err(error);
            }
        };
        let mut sessions = self.inner.sessions.lock();
        let Some(session) = sessions.get_mut(id) else {
            return Ok(false);
        };
        let Some(cold) = &session.cold_tail else {
            // Clear can supersede the load; the cleared resident is current.
            return Ok(true);
        };
        anyhow::ensure!(
            Arc::ptr_eq(&cold.flight, &flight)
                && session.event_count == count
                && session.next_seq == next_seq
                && session.meta.status == status,
            "session changed during tail admission"
        );
        self.install_restored_tail(id, session, tail);
        *metrics.hydrations.lock().entry(reason).or_default() += 1;
        metrics.elapsed_ms.fetch_add(
            u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
        tracing::debug!(
            reason,
            elapsed_ms = started.elapsed().as_millis(),
            "hydrated cold session tail"
        );
        Ok(true)
    }

    /// Successful installations, excluding transient compatibility reads.
    #[must_use]
    pub fn hydration_count(&self) -> u64 {
        self.inner
            .residency_metrics
            .hydrations
            .lock()
            .values()
            .sum()
    }

    /// Counts use no session identity labels; hydration time is a cumulative sum.
    pub fn residency_prometheus(&self) -> String {
        let (cold, resident) = {
            let sessions = self.inner.sessions.lock();
            let cold = sessions
                .values()
                .filter(|session| session.cold_tail.is_some())
                .count();
            (cold, sessions.len() - cold)
        };
        let metrics = &self.inner.residency_metrics;
        let mut output = format!(
            "# TYPE cowboy_hub_residency gauge\ncowboy_hub_residency{{tier=\"cold\"}} {cold}\ncowboy_hub_residency{{tier=\"resident\"}} {resident}\n# TYPE cowboy_hub_hydrate_joins_total counter\ncowboy_hub_hydrate_joins_total {}\n# TYPE cowboy_hub_hydration_errors_total counter\ncowboy_hub_hydration_errors_total {}\n# TYPE cowboy_hub_hydration_milliseconds_total counter\ncowboy_hub_hydration_milliseconds_total {}\n",
            metrics.joined.load(Ordering::Relaxed),
            metrics.errors.load(Ordering::Relaxed),
            metrics.elapsed_ms.load(Ordering::Relaxed),
        );
        use std::fmt::Write as _;
        let _ = writeln!(
            output,
            "# TYPE cowboy_hub_compatibility_snapshot_reads_total counter\ncowboy_hub_compatibility_snapshot_reads_total {}",
            metrics.compatibility_reads.load(Ordering::Relaxed)
        );
        output.push_str("# TYPE cowboy_hub_hydrations_total counter\n");
        let hydrations = metrics.hydrations.lock();
        if hydrations.is_empty() {
            output.push_str("cowboy_hub_hydrations_total{reason=\"none\"} 0\n");
        }
        for (reason, count) in hydrations.iter() {
            let _ = writeln!(
                output,
                "cowboy_hub_hydrations_total{{reason=\"{reason}\"}} {count}"
            );
        }
        output
    }

    fn install_restored_tail(
        &self,
        id: &str,
        session: &mut Session,
        tail: crate::store::RestoreTail,
    ) {
        let crate::store::RestoreTail {
            mut events,
            mut reached_start,
            history,
        } = tail;
        if session.history_unavailable
            && let Some(history) = history
        {
            let key = super::startup_failure::checkpoint_key(id);
            let checkpoint = self.setting(&key).and_then(|value| value.as_u64());
            session.learn_history(&history, checkpoint);
        }
        session.history_boundary =
            context_rollover::HistoryBoundary::from_log(&events, reached_start);
        session.log_bytes = session_attention::prepare_restored_log(
            &mut events,
            session.meta.status,
            self.inner.store_tx.is_some(),
            &mut reached_start,
        );
        session.owner_turn_seq = restored_owner_turn(&events, reached_start);
        session.exit_flags = self.restored_exit_flags(id, session.meta.status, &events);
        {
            let mut reducer = self.inner.history_reducer.lock();
            for envelope in &events {
                let _ = reducer.reduce(envelope.clone());
            }
        }
        if reached_start || events.iter().any(|event| super::is_user_message_chunk(event) || crate::context_rollover::is_context_boundary(event) || matches!(&event.event, super::Event::Update { update } if super::session_fork::is_fork_origin(update))) {
            session.restored_context_has_user_message = None;
        }
        session.log = events;
        session.reached_start = reached_start;
        let cold = session.cold_tail.take().expect("cold tail admission");
        hub_dispatch_origin::arm_restored_dispatches(session, cold.deferred_dispatches);
    }
}

pub(super) fn bounded_snapshot(
    log: &[super::Envelope],
    reached_start: bool,
) -> (Vec<super::Envelope>, bool) {
    let len = log.len();
    let count_start = len.saturating_sub(super::SNAPSHOT_TAIL);
    let mut start = len;
    let mut serialized_bytes = 0usize;
    for index in (count_start..len).rev() {
        let event_bytes = serde_json::to_vec(&log[index]).map_or(0, |event| event.len());
        if serialized_bytes > 0
            && serialized_bytes.saturating_add(event_bytes) > super::SNAPSHOT_MAX_BYTES
        {
            break;
        }
        start = index;
        serialized_bytes = serialized_bytes.saturating_add(event_bytes);
    }
    // A rich user prompt is echoed as one consecutive event per ACP
    // content block (typically image, then text). The byte budget may
    // otherwise cut between those blocks, making the fresh client show
    // only the text while the image remains stranded in the previous
    // history page. Keep the prompt atomic at the snapshot boundary;
    // one user attachment is allowed to exceed the soft bootstrap
    // budget so the transcript never misrepresents what was sent.
    if log.get(start).is_some_and(super::is_user_message_chunk) {
        while start > count_start && super::is_user_message_chunk(&log[start - 1]) {
            start -= 1;
        }
    }
    (log[start..].to_vec(), reached_start && start == 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Envelope, Event, Status};
    use std::sync::atomic::AtomicUsize;

    #[tokio::test]
    async fn cold_first_touch_matches_eager_and_shares_one_read() {
        let id = "cold";
        let mut eager = super::super::runtime_reconciliation_tests::restored_busy(id);
        eager.meta.status = Status::Exited;
        let event = Envelope {
            session_id: id.to_owned(),
            seq: 0,
            cmid: Some("client-cmid".into()),
            event: Event::Update {
                update: serde_json::json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"hello"}}),
            },
        };
        eager.log = vec![event.clone()];
        eager.event_count = 1;
        eager.next_seq = 1;
        eager.reached_start = true;
        let expected = Hub::new();
        expected.restore_reconciling_runtime(vec![eager]);

        let hub = Hub::new();
        let mut cold = super::super::runtime_reconciliation_tests::restored_busy(id);
        cold.meta.status = Status::Exited;
        cold.log.clear();
        cold.event_count = 1;
        cold.next_seq = 1;
        cold.reached_start = false;
        hub.restore_reconciling_runtime_with_cold_tails(
            vec![cold],
            &HashMap::from([(
                id.into(),
                ColdRestoreProjection {
                    context_has_user_message: true,
                    startup_history_only: false,
                    awaiting_provider_recovery: false,
                    history_unavailable: false,
                },
            )]),
        );
        assert_eq!(hub.session_info(id).unwrap().event_count, 1);
        assert!(hub.snapshot(id).is_none());

        let reads = AtomicUsize::new(0);
        let read = |_| async {
            reads.fetch_add(1, Ordering::Relaxed);
            tokio::task::yield_now().await;
            Ok(crate::store::RestoreTail {
                events: vec![event.clone()],
                reached_start: true,
                history: None,
            })
        };
        let (one, two) = tokio::join!(
            hub.ensure_resident_with(id, "test", read),
            hub.ensure_resident_with(id, "test", read),
        );
        assert!(one.unwrap() && two.unwrap());
        assert_eq!(reads.load(Ordering::Relaxed), 1);
        assert!(hub.is_cmid_known_in_hub(id, "client-cmid"));
        assert_eq!(
            hub.inner
                .residency_metrics
                .hydrations
                .lock()
                .values()
                .sum::<u64>(),
            1
        );
        assert_eq!(
            hub.inner.residency_metrics.joined.load(Ordering::Relaxed),
            1
        );
        let actual = hub.snapshot(id).unwrap();
        let expected = expected.snapshot(id).unwrap();
        assert_eq!(actual.1, expected.1);
        assert_eq!(
            serde_json::to_value(actual.0).unwrap(),
            serde_json::to_value(expected.0).unwrap()
        );
    }

    fn cold_hub(id: &str) -> Hub {
        let hub = Hub::new();
        let mut cold = super::super::runtime_reconciliation_tests::restored_busy(id);
        cold.meta.status = Status::Exited;
        cold.log.clear();
        cold.event_count = 0;
        cold.next_seq = 0;
        cold.reached_start = true;
        hub.restore_reconciling_runtime_with_cold_tails(
            vec![cold],
            &HashMap::from([(id.into(), ColdRestoreProjection::default())]),
        );
        hub
    }

    fn empty_tail() -> crate::store::RestoreTail {
        crate::store::RestoreTail {
            events: Vec::new(),
            reached_start: true,
            history: None,
        }
    }

    #[tokio::test]
    async fn bootstrap_joins_an_already_owned_background_flight() {
        let id = "cold";
        let hub = cold_hub(id);
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let background = async {
            hub.ensure_resident_with(id, "recovery", |_| async {
                started_tx.send(()).unwrap();
                release_rx.await.unwrap();
                Ok(empty_tail())
            })
            .await
        };
        let foreground = async {
            started_rx.await.unwrap();
            let mut read = std::pin::pin!(hub.ensure_resident_for_bootstrap(id));
            assert!(
                tokio::time::timeout(std::time::Duration::from_millis(80), &mut read)
                    .await
                    .is_err()
            );
            release_tx.send(()).unwrap();
            read.await
        };
        let (background, foreground) = tokio::join!(background, foreground);
        assert!(background.unwrap() && foreground.unwrap());
        assert_eq!(
            hub.inner.residency_metrics.joined.load(Ordering::Relaxed),
            1
        );
    }

    #[tokio::test]
    async fn failed_or_cancelled_hydration_can_retry_and_delete_fences_install() {
        let id = "cold";
        let hub = cold_hub(id);
        assert!(
            hub.ensure_resident_with(id, "test", |_| async { anyhow::bail!("read failed") })
                .await
                .is_err()
        );
        assert!(hub.snapshot(id).is_none());
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let mut load = Box::pin(hub.ensure_resident_with(id, "test", |_| async {
            started_tx.send(()).unwrap();
            std::future::pending::<anyhow::Result<crate::store::RestoreTail>>().await
        }));
        tokio::select! {
            result = &mut load => panic!("load unexpectedly completed: {}", result.is_ok()),
            result = started_rx => result.unwrap(),
        }
        drop(load);
        assert!(
            hub.ensure_resident_with(id, "test", |_| async { Ok(empty_tail()) })
                .await
                .unwrap()
        );
        assert!(hub.snapshot(id).is_some());

        let hub = cold_hub(id);
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let (loaded, ()) = tokio::join!(
            hub.ensure_resident_with(id, "test", |_| async {
                started_tx.send(()).unwrap();
                release_rx.await.unwrap();
                Ok(empty_tail())
            }),
            async {
                started_rx.await.unwrap();
                assert!(hub.delete_session(id));
                release_tx.send(()).unwrap();
            }
        );
        assert!(!loaded.unwrap());
        assert!(hub.session_info(id).is_none());
    }

    #[tokio::test]
    async fn cold_admission_does_not_override_trash_or_allow_clear() {
        let id = "cold";
        let hub = cold_hub(id);
        let row: QueuedMessage =
            serde_json::from_value(serde_json::json!({"id":"qid-kept","text":"keep"})).unwrap();
        hub.inner
            .sessions
            .lock()
            .get_mut(id)
            .unwrap()
            .queue
            .push(row);
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let (loaded, pending) = tokio::join!(
            hub.ensure_resident_with(id, "test", |_| async {
                started_tx.send(()).unwrap();
                release_rx.await.unwrap();
                Ok(empty_tail())
            }),
            async {
                started_rx.await.unwrap();
                let pending = hub
                    .reserve_trash_items(
                        &crate::session_folders::FolderActor::local(),
                        &[],
                        &[id.to_owned()],
                        1,
                    )
                    .unwrap();
                release_tx.send(()).unwrap();
                pending
            }
        );
        assert!(loaded.unwrap());
        assert!(hub.begin_clear_conversation(id).is_err());
        assert!(!hub.remove_queued(id, "qid-kept"));
        hub.commit_reserved_trash(pending, false);
        assert!(hub.begin_clear_conversation(id).is_err());
        hub.submit(
            id,
            "new".into(),
            vec![],
            None,
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert_eq!(
            hub.queue_and_drafts(id, |_| true).unwrap().0[0].id,
            "qid-kept"
        );
    }

    #[test]
    fn cold_mutations_are_refused_without_panics_or_binding_writes() {
        let id = "cold";
        let hub = cold_hub(id);
        let before = hub.session_info(id).unwrap().meta;
        hub.push(
            id,
            Event::Lifecycle {
                status: Status::Running,
                detail: None,
            },
        );
        assert!(!hub.set_status_if_revision(id, None, Status::Running, None));
        let behavior = crate::provider_behavior::legacy_behavior(&before.provider);
        assert!(
            hub.begin_provider_reload(&before, "next", "digest", &behavior, false, None)
                .is_err()
        );
        assert_eq!(
            serde_json::to_value(hub.session_info(id).unwrap().meta).unwrap(),
            serde_json::to_value(before).unwrap()
        );
        assert!(hub.snapshot(id).is_none());
    }

    #[test]
    fn cold_drafts_still_take_part_in_global_id_repair() {
        let mut live = super::super::runtime_reconciliation_tests::restored_busy("live");
        let mut cold = super::super::runtime_reconciliation_tests::restored_busy("cold");
        cold.meta.status = Status::Exited;
        cold.log.clear();
        let draft: crate::core::QueuedMessage =
            serde_json::from_value(serde_json::json!({"id":"qid-duplicate","text":"draft"}))
                .unwrap();
        live.drafts = vec![draft.clone()];
        cold.drafts = vec![draft];
        let hub = Hub::new();
        hub.restore_reconciling_runtime_with_cold_tails(
            vec![live, cold],
            &HashMap::from([("cold".into(), ColdRestoreProjection::default())]),
        );
        let (_, live) = hub.queue_and_drafts("live", |_| true).unwrap();
        let (_, cold) = hub.queue_and_drafts("cold", |_| true).unwrap();
        assert_eq!(live[0].id, "qid-duplicate");
        assert_ne!(live[0].id, cold[0].id);
        assert!(hub.snapshot("cold").is_none());
    }
}

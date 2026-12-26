//! Finite, caller-selected committed-read ports. Ordinary Store operations
//! continue to use the primary pool; no generic SQL or transaction executor
//! escapes these ports.

use super::transcript_anchors::AnchoredRow;
use super::{
    MachineRecord, ProductApiToken, ProductDevice, ProductUser, ProductUserSession, RestoreTail,
    SqliteStorage, StorageBackend, Store,
};
use anyhow::Context as _;
use anyhow::Result;
use sqlite_observe::{Observer, PoolLane};
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use std::{borrow::Cow, future::Future, path::Path, sync::Arc, time::Duration};

/// Credential, policy and exact Machine connection checks.
pub struct ControlReads<'a>(ReadView<'a>);

/// Focused bootstrap and lookup reads.
pub struct ContentReads<'a> {
    view: ReadView<'a>,
    primary: &'a Store,
}

/// There is deliberately no public Store/pool accessor. Even inside the
/// Store the selected view cannot recursively select a different reserve.
struct ReadView<'a> {
    store: Cow<'a, Store>,
    lane: PoolLane,
}

impl<'a> ReadView<'a> {
    fn primary(store: &'a Store) -> Self {
        Self {
            store: Cow::Borrowed(store),
            lane: PoolLane::Main,
        }
    }

    fn reserved(store: &'a Store, lane: PoolLane) -> Self {
        let db = store.sqlite();
        let Some(reservations) = &db.reservations else {
            return Self::primary(store);
        };
        let reader = match lane {
            PoolLane::ControlRead => &reservations.control,
            PoolLane::ContentRead => &reservations.content,
            _ => unreachable!("read port must select a read lane"),
        };
        // Construct only the selected view, not a transient clone of all
        // three pools. Keep its own observer lifetime and the original
        // separate passkey binding.
        let view = Store {
            backend: StorageBackend::Sqlite(SqliteStorage {
                pool: reader.pool.clone(),
                runtime_policy: db.runtime_policy.clone(),
                reservations: None,
                artifacts: db.artifacts.clone(),
                #[cfg(any(test, feature = "test-support"))]
                seeded: false,
                database_path: None,
                usage: db.usage.clone(),
                auth: db.auth.clone(),
                _observe_lifeline: Some(reader.lifeline.clone()),
            }),
            passkey_storage: Arc::clone(&store.passkey_storage),
            portolan: store.portolan.clone(),
            library: store.library.clone(),
            agent_use: store.agent_use.clone(),
            cardea_v4_subject: store.cardea_v4_subject.clone(),
            project_environment_floor: store.project_environment_floor.clone(),
            origins: store.origins.clone(),
            reset_timers: store.reset_timers.clone(),
            ledger_images: store.ledger_images.clone(),
            transcripts: store.transcripts.clone(),
            translations: store.translations.clone(),
            acknowledgements: store.acknowledgements.clone(),
            incidents: store.incidents.clone(),
            widgets: store.widgets.clone(),
            moved: store.moved.clone(),
            plugin_journals: store.plugin_journals.clone(),
            quota_admission: store.quota_admission.clone(),
            #[cfg(any(test, feature = "test-support"))]
            advance_policy: store.advance_policy.clone(),
            observed_storage_metrics: Arc::clone(&store.observed_storage_metrics),
        };
        Self {
            store: Cow::Owned(view),
            lane,
        }
    }

    async fn run<T>(&self, read: impl Future<Output = T>) -> T {
        if self.lane == PoolLane::Main {
            read.await
        } else {
            self.lane.scope(read).await
        }
    }
}

pub(super) struct ReadReservations {
    control: Reader,
    content: Reader,
}

struct Reader {
    pool: SqlitePool,
    lifeline: Arc<()>,
}

impl Reader {
    async fn open(path: &Path, namespace: String) -> Result<Self> {
        let observer = Observer::new_reader(namespace);
        let installer = observer.clone();
        let return_observer = observer.clone();
        let checkout_observer = observer.clone();
        // Fresh options, NEVER clone the writer's journal, synchronous or
        // auto-vacuum setup. Both initial open and replacement must succeed
        // while another handle owns the WAL write lock.
        let options = SqliteConnectOptions::new()
            .filename(path)
            .read_only(true)
            .create_if_missing(false)
            .pragma("query_only", "ON")
            .busy_timeout(Duration::from_secs(15));
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .acquire_timeout(Duration::from_secs(15))
            .after_connect(move |conn, _| {
                let observer = installer.clone();
                Box::pin(async move {
                    observer.install(conn).await;
                    Ok(())
                })
            })
            .before_acquire(move |_, _| {
                checkout_observer.observe_reader_checkout();
                Box::pin(std::future::ready(Ok(true)))
            })
            .after_release(move |_, _| {
                return_observer.observe_reader_return();
                Box::pin(std::future::ready(Ok(true)))
            })
            .connect_with(options)
            .await
            .context("opening committed SQLite read reservation")?;
        let lifeline = observer.start_reader_sampler(pool.clone());
        Ok(Self { pool, lifeline })
    }
}

impl ReadReservations {
    pub(super) async fn open(path: &Path, namespace: &str) -> Result<Arc<Self>> {
        let control = Reader::open(path, format!("{namespace}::control_read")).await?;
        let content = Reader::open(path, format!("{namespace}::content_read")).await?;
        Ok(Arc::new(Self { control, content }))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) async fn close(&self) {
        tokio::join!(self.control.pool.close(), self.content.pool.close());
    }
}

impl Store {
    pub fn control_reads(&self) -> ControlReads<'_> {
        ControlReads(ReadView::reserved(self, PoolLane::ControlRead))
    }

    /// Shared decoding for callers that do not qualify for reserved admission.
    pub fn primary_control_reads(&self) -> ControlReads<'_> {
        ControlReads(ReadView::primary(self))
    }

    pub fn content_reads(&self) -> ContentReads<'_> {
        ContentReads {
            view: ReadView::reserved(self, PoolLane::ContentRead),
            primary: self,
        }
    }

    pub fn primary_content_reads(&self) -> ContentReads<'_> {
        ContentReads {
            view: ReadView::primary(self),
            primary: self,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn close_control_reads_for_test(&self) {
        let db = self.sqlite();
        db.reservations
            .as_ref()
            .expect("file-backed read reservations")
            .control
            .pool
            .close()
            .await;
    }
}

impl ControlReads<'_> {
    pub async fn browser_device_key(
        &self,
        cookie: &str,
        token_hash: &str,
        now_ms: i64,
    ) -> Result<Option<String>> {
        self.0
            .run(self.0.store.browser_device_key(cookie, token_hash, now_ms))
            .await
    }

    pub async fn user_by_id(&self, id: &str) -> Result<Option<ProductUser>> {
        self.0.run(self.0.store.user_by_id(id)).await
    }

    pub async fn user_session_by_token_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<ProductUserSession>> {
        self.0
            .run(self.0.store.user_session_by_token_hash(token_hash))
            .await
    }

    pub async fn user_api_token_by_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<ProductApiToken>> {
        self.0
            .run(self.0.store.user_api_token_by_hash(token_hash))
            .await
    }

    pub async fn user_passkey_policy(
        &self,
        user_id: &str,
    ) -> Result<Option<crate::passkey::PasskeyPolicy>> {
        self.0.run(self.0.store.user_passkey_policy(user_id)).await
    }

    pub async fn list_user_devices_for_user(&self, user_id: &str) -> Result<Vec<ProductDevice>> {
        self.0
            .run(self.0.store.list_user_devices_for_user(user_id))
            .await
    }

    pub async fn list_machines(&self) -> Result<Vec<MachineRecord>> {
        self.0.run(self.0.store.list_machines()).await
    }

    pub async fn machine_connection_is_current(
        &self,
        machine_id: &str,
        connection_epoch: &str,
    ) -> Result<bool> {
        self.0
            .run(
                self.0
                    .store
                    .machine_connection_is_current(machine_id, connection_epoch),
            )
            .await
    }
}

impl ContentReads<'_> {
    pub async fn load_restore_tail(
        &self,
        session_id: &str,
        event_count: u64,
    ) -> Result<RestoreTail> {
        self.view
            .run(self.view.store.load_restore_tail(session_id, event_count))
            .await
    }

    pub async fn backfill_subagent_anchors(&self, session_id: &str) -> Result<Option<usize>> {
        if self.view.lane == PoolLane::Main {
            return self.primary.backfill_subagent_anchors(session_id).await;
        }
        if self
            .view
            .run(self.view.store.has_sqlite_backfill_marker(session_id))
            .await?
        {
            return Ok(None);
        }
        // No write or writer admission inside the reserved scope. The
        // original backfill transaction rechecks this possibly stale marker.
        self.primary
            .backfill_missing_subagent_anchors(session_id)
            .await
    }

    pub async fn subagent_anchor_rows(
        &self,
        session_id: &str,
        keep: impl Fn(&AnchoredRow) -> bool,
    ) -> Result<Vec<AnchoredRow>> {
        self.view
            .run(self.view.store.subagent_anchor_rows(session_id, keep))
            .await
    }

    pub async fn subagent_anchor_rows_for(
        &self,
        session_id: &str,
        children: &[String],
    ) -> Result<Vec<AnchoredRow>> {
        self.view
            .run(
                self.view
                    .store
                    .subagent_anchor_rows_for(session_id, children),
            )
            .await
    }

    pub async fn task_acknowledgements(
        &self,
        owner: &str,
        session_id: &str,
    ) -> Result<Vec<(String, String)>> {
        self.view
            .run(self.view.store.task_acknowledgements(owner, session_id))
            .await
    }
}

#[cfg(test)]
mod tests;

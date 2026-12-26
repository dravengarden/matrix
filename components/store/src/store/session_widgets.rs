//! Authoritative widget documents (docs/widgets.md §6.3). Validation and the
//! transcript projection live with the Agent API writer; this module only
//! stores, compares revisions and tombstones.
use super::{StorageBackend, Store};
use crate::store::observed_sql as sql;

pub mod clears;
pub(in crate::store) mod delivery;
pub mod home;
pub mod interactions;
pub mod moving;
pub mod order;
pub mod rules;
#[cfg(any(test, feature = "test-support"))]
#[allow(clippy::unwrap_used)]
pub mod sequence;
use anyhow::Result;
use order::OrderedWidgetWrite;
use serde_json::Value;

/// Open (not closed) widgets a session may hold at once.
pub const OPEN_WIDGETS_PER_SESSION: i64 = 200;
/// Widgets a session may hold in total, closed included.
pub const WIDGETS_PER_SESSION: i64 = 500;

#[derive(Debug, Clone, PartialEq)]
pub struct StoredWidget {
    pub widget_id: String,
    pub handle: String,
    pub revision: i64,
    pub state_version: i64,
    pub closed: bool,
    pub document: Value,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, PartialEq)]
pub enum PublishOutcome {
    Committed(StoredWidget),
    Exists(StoredWidget),
    Limit,
    /// The transcript was cleared after the write was admitted.
    Cleared,
    /// An artifact the document references could not be stored; nothing
    /// was committed.
    Unstored,
}

/// What a widget write runs besides storing its document.
#[derive(Default)]
pub struct WriteExtras<'a> {
    /// Runs once, inside the transaction, after every predicate the write
    /// depends on passed and before commit: installs the artifacts (images)
    /// the document references, so a refused write installs nothing. An
    /// error rolls the write back as [`PublishOutcome::Unstored`] /
    /// [`UpdateOutcome::Unstored`]. When the commit itself fails afterwards,
    /// what it installed is unreferenced and the collector removes it after
    /// its grace period.
    pub before_commit: Option<&'a mut (dyn FnMut() -> Result<()> + Send)>,
}

/// What an update changes; validation happened before.
#[derive(Debug)]
pub enum WidgetWrite {
    Document(Value),
    Close(Option<String>),
}

#[derive(Debug, PartialEq)]
pub enum UpdateOutcome {
    Committed(StoredWidget),
    Conflict(i64),
    Unknown,
    Closed,
    /// The transcript was cleared after the write was admitted.
    Cleared,
    /// An artifact the document references could not be stored; nothing
    /// was committed.
    Unstored,
}

pub(super) type Row = (String, String, i64, i64, bool, String, i64, i64);

pub(super) fn widget(row: Row) -> Result<StoredWidget> {
    let (
        widget_id,
        handle,
        revision,
        state_version,
        closed,
        document,
        created_at_ms,
        updated_at_ms,
    ) = row;
    Ok(StoredWidget {
        widget_id,
        handle,
        revision,
        state_version,
        closed,
        document: serde_json::from_str(&document)?,
        created_at_ms,
        updated_at_ms,
    })
}

pub(super) const COLUMNS: &str =
    "widget_id, handle, revision, state_version, closed, document, created_at_ms, updated_at_ms";

/// Inside a widget write's transaction: take the session row and then its
/// generation row (the lock order Clear follows) and compare the generation
/// with the one the write was admitted under. `Some(Err)` when the session
/// is gone, `Some(Ok(()))` when a Clear committed since admission (the write
/// is `cleared`), `None` to go on.
macro_rules! lock_admitted {
    ($tx:expr, $lock:expr, $session:expr, $admitted:expr) => {{
        if sql::query($lock)
            .bind($session)
            .fetch_optional(&mut *$tx)
            .await?
            .is_none()
        {
            Some(Err(anyhow::anyhow!("session {} does not exist", $session)))
        } else {
            let (generation,): (i64,) =
                sql::query_as($crate::store::session_widgets::clears::LOCK_GENERATION)
                    .bind($session)
                    .fetch_one(&mut *$tx)
                    .await?;
            (generation != $admitted).then_some(Ok(()))
        }
    }};
}
pub(in crate::store) use lock_admitted;

impl Store {
    /// A live (not cleared) widget of the session.
    pub async fn session_widget(
        &self,
        session_id: &str,
        widget_id: &str,
    ) -> Result<Option<StoredWidget>> {
        let sql = format!(
            "SELECT {COLUMNS} FROM session_widgets WHERE session_id = $1 AND widget_id = $2 AND cleared = FALSE"
        );
        macro_rules! read {
            ($db:expr) => {
                sql::query_as::<_, Row>(&sql)
                    .bind(session_id)
                    .bind(widget_id)
                    .fetch_optional(&$db.pool)
                    .await?
            };
        }
        let row = match &self.backend {
            StorageBackend::Postgres(db) => read!(db),
            StorageBackend::Sqlite(db) => read!(db),
        };
        row.map(widget).transpose()
    }

    /// Live widgets of the session ordered by `widget_id` after `after`.
    pub async fn session_widgets(
        &self,
        session_id: &str,
        after: Option<&str>,
        include_closed: bool,
        limit: i64,
    ) -> Result<Vec<StoredWidget>> {
        let sql = format!(
            "SELECT {COLUMNS} FROM session_widgets WHERE session_id = $1 AND cleared = FALSE              AND ($2 IS NULL OR widget_id > $2) AND ($3 OR closed = FALSE) ORDER BY widget_id LIMIT $4"
        );
        macro_rules! read {
            ($db:expr) => {
                sql::query_as::<_, Row>(&sql)
                    .bind(session_id)
                    .bind(after)
                    .bind(include_closed)
                    .bind(limit)
                    .fetch_all(&$db.pool)
                    .await?
            };
        }
        let rows = match &self.backend {
            StorageBackend::Postgres(db) => read!(db),
            StorageBackend::Sqlite(db) => read!(db),
        };
        rows.into_iter().map(widget).collect()
    }

    /// Insert revision 1 of a widget, or report the existing one: the one
    /// publish path. Every predicate a refusal depends on (the transcript
    /// generation `write` was admitted under, an existing or tombstoned id,
    /// the open and total caps) is decided inside the transaction so a
    /// refused write leaves nothing behind.
    pub async fn publish_session_widget(
        &self,
        write: &OrderedWidgetWrite,
        widget_id: &str,
        document: &Value,
        now_ms: i64,
        extras: WriteExtras<'_>,
    ) -> Result<PublishOutcome> {
        let WriteExtras { mut before_commit } = extras;
        let session_id = write.session_id();
        let admitted = write.generation();
        let encoded = serde_json::to_string(document)?;
        let select = format!(
            "SELECT {COLUMNS} FROM session_widgets WHERE session_id = $1 AND widget_id = $2"
        );
        macro_rules! publish { ($db:expr, $begin:expr, $lock:expr) => {{
            let mut tx = sql::begin(&$db.pool).await?;
            sql::query($begin).execute(&mut *tx).await?;
            if let Some(refused) = lock_admitted!(tx, $lock, session_id, admitted) {
                sql::rollback(tx).await?;
                return refused.map(|()| PublishOutcome::Cleared);
            }
            if let Some(row) = sql::query_as::<_, Row>(&select).bind(session_id).bind(widget_id).fetch_optional(&mut *tx).await? {
                sql::rollback(tx).await?;
                return Ok(PublishOutcome::Exists(widget(row)?));
            }
            let (total, open): (i64, i64) = sql::query_as(
                "SELECT COUNT(*), COALESCE(SUM(CASE WHEN closed = FALSE AND cleared = FALSE THEN 1 ELSE 0 END), 0)                  FROM session_widgets WHERE session_id = $1",
            )
            .bind(session_id).fetch_one(&mut *tx).await?;
            if total >= WIDGETS_PER_SESSION || open >= OPEN_WIDGETS_PER_SESSION {
                sql::rollback(tx).await?;
                return Ok(PublishOutcome::Limit);
            }
            let handle = format!("w{}", total + 1);
            sql::query(
                "INSERT INTO session_widgets (session_id, widget_id, handle, revision, state_version, closed, cleared, document, created_at_ms, updated_at_ms)                  VALUES ($1, $2, $3, 1, 1, FALSE, FALSE, $4, $5, $5)",
            )
            .bind(session_id).bind(widget_id).bind(&handle).bind(&encoded).bind(now_ms)
            .execute(&mut *tx).await?;
            if let Some(install) = before_commit.as_mut()
                && let Err(error) = install()
            {
                tracing::warn!(%session_id, %error, "widget artifacts not stored");
                sql::rollback(tx).await?;
                return Ok(PublishOutcome::Unstored);
            }
            sql::commit(tx).await?;
            handle
        }}; }
        let handle = match &self.backend {
            StorageBackend::Postgres(db) => {
                publish!(db, BEGIN_WRITE_PG, LOCK_SESSION_PG)
            }
            StorageBackend::Sqlite(db) => {
                publish!(db, BEGIN_WRITE_SQLITE, LOCK_SESSION_SQLITE)
            }
        };
        Ok(PublishOutcome::Committed(StoredWidget {
            widget_id: widget_id.to_owned(),
            handle,
            revision: 1,
            state_version: 1,
            closed: false,
            document: document.clone(),
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        }))
    }

    /// Update a live, open widget only if its revision matches
    /// `expected_revision` and no Clear committed since `write` was admitted.
    pub async fn update_session_widget(
        &self,
        write: &OrderedWidgetWrite,
        widget_id: &str,
        expected_revision: i64,
        change: WidgetWrite,
        now_ms: i64,
        extras: WriteExtras<'_>,
    ) -> Result<UpdateOutcome> {
        let WriteExtras { mut before_commit } = extras;
        let session_id = write.session_id();
        let admitted = write.generation();
        let Some(current) = self.session_widget(session_id, widget_id).await? else {
            // A widget a Clear since admission tombstoned is `cleared`.
            return Ok(
                if self.session_widget_generation(session_id).await? == admitted {
                    UpdateOutcome::Unknown
                } else {
                    UpdateOutcome::Cleared
                },
            );
        };
        if current.closed {
            return Ok(UpdateOutcome::Closed);
        }
        if current.revision != expected_revision {
            return Ok(UpdateOutcome::Conflict(current.revision));
        }
        let (document, closed, revision) = match change {
            WidgetWrite::Document(document) => (document, false, current.revision + 1),
            WidgetWrite::Close(summary) => {
                let mut document = current.document.clone();
                if let Some(summary) = summary {
                    document["summary"] = Value::String(summary);
                }
                (document, true, current.revision)
            }
        };
        let encoded = serde_json::to_string(&document)?;
        macro_rules! update { ($db:expr, $begin:expr, $lock:expr) => {{
            let mut tx = sql::begin(&$db.pool).await?;
            sql::query($begin).execute(&mut *tx).await?;
            if let Some(refused) = lock_admitted!(tx, $lock, session_id, admitted) {
                sql::rollback(tx).await?;
                return refused.map(|()| UpdateOutcome::Cleared);
            }
            let affected = sql::query(
                "UPDATE session_widgets SET document = $1, revision = $2, state_version = state_version + 1, closed = $3, updated_at_ms = $4                  WHERE session_id = $5 AND widget_id = $6 AND revision = $7 AND closed = FALSE AND cleared = FALSE",
            )
            .bind(&encoded).bind(revision).bind(closed).bind(now_ms)
            .bind(session_id).bind(widget_id).bind(expected_revision)
            .execute(&mut *tx).await?.rows_affected();
            if affected == 1
                && let Some(install) = before_commit.as_mut()
                && let Err(error) = install()
            {
                tracing::warn!(%session_id, %error, "widget artifacts not stored");
                sql::rollback(tx).await?;
                return Ok(UpdateOutcome::Unstored);
            }
            sql::commit(tx).await?;
            affected
        }}; }
        let affected = match &self.backend {
            StorageBackend::Postgres(db) => {
                update!(db, BEGIN_WRITE_PG, LOCK_SESSION_PG)
            }
            StorageBackend::Sqlite(db) => {
                update!(db, BEGIN_WRITE_SQLITE, LOCK_SESSION_SQLITE)
            }
        };
        if affected != 1 {
            // A concurrent write won; report what is there now.
            return Ok(match self.session_widget(session_id, widget_id).await? {
                None => UpdateOutcome::Unknown,
                Some(widget) if widget.closed => UpdateOutcome::Closed,
                Some(widget) => UpdateOutcome::Conflict(widget.revision),
            });
        }
        Ok(UpdateOutcome::Committed(StoredWidget {
            revision,
            state_version: current.state_version + 1,
            closed,
            document,
            updated_at_ms: now_ms,
            ..current
        }))
    }
}

/// Pin READ COMMITTED on PostgreSQL so generation checks always observe
/// committed Clears regardless of role defaults.
const BEGIN_WRITE_PG: &str = "SET TRANSACTION ISOLATION LEVEL READ COMMITTED";
/// Reserves the SQLite writer before the first SELECT: upgrading a deferred
/// read transaction fails at once with `SQLITE_BUSY` when another writer
/// commits first, instead of honoring `busy_timeout`. It changes no rows.
const BEGIN_WRITE_SQLITE: &str = "UPDATE session_widgets SET revision = revision WHERE FALSE";

/// Every widget write takes the session row first (in a mode that conflicts
/// with Clear's `FOR UPDATE`), then the generation row, then widget rows:
/// the order Clear follows, so the two never wait on each other in a cycle.
pub(super) const LOCK_SESSION_PG: &str = "SELECT 1 FROM sessions WHERE id = $1 FOR KEY SHARE";
/// SQLite has one writer, reserved by the first statement; this only checks
/// that the session exists.
pub(super) const LOCK_SESSION_SQLITE: &str = "SELECT 1 FROM sessions WHERE id = $1";

/// Clearing a transcript drops its anchors (leaving the backfill sentinel) and
/// tombstones its widgets, which are never published or updated again
/// (docs/widgets.md §6.3). Runs inside the Clear transaction.
pub(super) async fn clear_transcript_projections_pg(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    session_id: &str,
) -> Result<()> {
    use anyhow::Context as _;
    // First, so a publish holding the generation row commits before the
    // tombstone below reads the widgets.
    sql::query(clears::BUMP_GENERATION)
        .bind(session_id)
        .execute(&mut **tx)
        .await
        .with_context(|| format!("advance widget generation for {session_id}"))?;
    sql::query("DELETE FROM transcript_anchors WHERE session_id = $1")
        .bind(session_id)
        .execute(&mut **tx)
        .await
        .with_context(|| format!("DELETE transcript anchors for {session_id}"))?;
    sql::query(
        "INSERT INTO transcript_anchors(session_id, anchor_key, seq, created_at_ms, agent_no) VALUES ($1, $2, 0, $3, COALESCE((SELECT agent_no FROM session_agents WHERE session_id=$1 AND state='active'),1))",
    )
    .bind(session_id)
    .bind(crate::transcript_anchors::BACKFILL_SENTINEL)
    .bind(chrono::Utc::now().timestamp_millis())
    .execute(&mut **tx)
    .await
    .with_context(|| format!("INSERT anchor sentinel for {session_id}"))?;
    sql::query("UPDATE session_widgets SET cleared = TRUE WHERE session_id = $1")
        .bind(session_id)
        .execute(&mut **tx)
        .await
        .with_context(|| format!("tombstone widgets for {session_id}"))?;
    Ok(())
}

pub(super) async fn clear_transcript_projections_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_id: &str,
) -> Result<()> {
    use anyhow::Context as _;
    sql::query(clears::BUMP_GENERATION)
        .bind(session_id)
        .execute(&mut **tx)
        .await
        .with_context(|| format!("advance SQLite widget generation for {session_id}"))?;
    sql::query("DELETE FROM transcript_anchors WHERE session_id = ?1")
        .bind(session_id)
        .execute(&mut **tx)
        .await
        .with_context(|| format!("DELETE SQLite transcript anchors for {session_id}"))?;
    sql::query(
        "INSERT INTO transcript_anchors(session_id, anchor_key, seq, created_at_ms, agent_no) VALUES (?1, ?2, 0, ?3, COALESCE((SELECT agent_no FROM session_agents WHERE session_id=?1 AND state='active'),1))",
    )
    .bind(session_id)
    .bind(crate::transcript_anchors::BACKFILL_SENTINEL)
    .bind(chrono::Utc::now().timestamp_millis())
    .execute(&mut **tx)
    .await
    .with_context(|| format!("INSERT SQLite anchor sentinel for {session_id}"))?;
    sql::query("UPDATE session_widgets SET cleared = TRUE WHERE session_id = ?1")
        .bind(session_id)
        .execute(&mut **tx)
        .await
        .with_context(|| format!("tombstone SQLite widgets for {session_id}"))?;
    Ok(())
}

/// The artifact references of live (not cleared) widget documents, parsed
/// in Rust for the collector. Documents are TEXT; a database JSON cast
/// would refuse valid JSON such as an escaped NUL in opaque app props and
/// fail every sweep. A row that does not parse (none should: every write is
/// validated) is scanned as text, so it still roots what it names.
macro_rules! collect_live_widget_references {
    ($pool:expr, $referenced:expr) => {{
        use futures::TryStreamExt as _;
        let mut rows = sql::query_as::<_, (String,)>(
            "SELECT document FROM session_widgets WHERE cleared = FALSE",
        )
        .fetch($pool);
        while let Some((document,)) = rows.try_next().await? {
            collect_document_references(&document, $referenced);
        }
        Ok(())
    }};
}

fn collect_document_references(document: &str, referenced: &mut std::collections::HashSet<String>) {
    const PREFIX: &str = "/api/artifacts/";
    if let Ok(value) = serde_json::from_str::<Value>(document) {
        crate::artifacts::collect_references(&value, referenced);
        return;
    }
    let mut rest = document;
    while let Some(at) = rest.find(PREFIX) {
        let tail = &rest[at..];
        let end = tail[PREFIX.len()..]
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '.'))
            .map_or(tail.len(), |end| end + PREFIX.len());
        crate::artifacts::collect_references(&Value::String(tail[..end].to_owned()), referenced);
        rest = &tail[PREFIX.len()..];
    }
}

/// [`collect_live_widget_references!`] on PostgreSQL.
pub(in crate::store) async fn collect_live_widget_references_pg(
    pool: &sqlx::PgPool,
    referenced: &mut std::collections::HashSet<String>,
) -> Result<()> {
    collect_live_widget_references!(pool, referenced)
}

/// [`collect_live_widget_references!`] on SQLite.
pub(in crate::store) async fn collect_live_widget_references_sqlite(
    pool: &sqlx::SqlitePool,
    referenced: &mut std::collections::HashSet<String>,
) -> Result<()> {
    collect_live_widget_references!(pool, referenced)
}

impl Store {
    pub(in crate::store) async fn home_widget_images(
        &self,
        referenced: &mut std::collections::HashSet<String>,
    ) -> Result<()> {
        let stay = self.stay::<home::WidgetTables>().await?;
        if let Some(owner) = stay.home() {
            let documents = owner
                .read::<home::WidgetTables, _>(|db| home::live_documents(db, &moving::cas(db)?))
                .await?;
            for document in documents {
                collect_document_references(&document, referenced);
            }
        }
        Ok(())
    }
}

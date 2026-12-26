//! Widget interaction records (docs/widgets.md §8). The decision travels as an
//! ordinary user prompt; this table only remembers which input, revision and
//! option labels it answered, keyed by that prompt's client message id.
use super::super::{StorageBackend, Store};
use super::{
    StoredWidget,
    home::{self, WidgetTables},
    moving,
    order::WidgetAdmission,
};
use crate::store::observed_sql as sql;
use crate::store::transcripts::Find;
use anyhow::Result;
use serde::{Deserialize, Serialize};

/// A recovered click older than this needs an explicit send by its owner.
pub const RECOVERY_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

/// Schema of the documents that widget interactions refer to.
pub(super) const DOCUMENT_SCHEMA: &str = "cowboy.widget/1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredInteraction {
    pub cmid: String,
    pub revision: i64,
    pub node_id: String,
    /// The node's `group`, or its id when it has none: one decision per key.
    pub group_key: String,
    /// Digest of what the person saw (labels and options); a later revision
    /// that changes it asks again.
    pub signature: String,
    pub labels: Vec<String>,
    pub message: String,
    pub created_at_ms: i64,
}

type Row = (String, i64, String, String, String, String, String, i64);

fn interaction(row: Row) -> Result<StoredInteraction> {
    let (cmid, revision, node_id, group_key, signature, labels, message, created_at_ms) = row;
    Ok(StoredInteraction {
        cmid,
        revision,
        node_id,
        group_key,
        signature,
        labels: serde_json::from_str(&labels)?,
        message,
        created_at_ms,
    })
}

const COLUMNS: &str =
    "cmid, revision, node_id, group_key, signature, labels, message, created_at_ms";

// Only a confirmed absence permits recovery. An uncertain click stays pending.
fn needs_delivery(session: &str, delivered: Result<bool>) -> bool {
    match delivered {
        Ok(found) => !found,
        Err(error) => {
            tracing::warn!(
                error = %format_args!("{error:#}"),
                session,
                "cannot tell whether a widget decision arrived"
            );
            false
        }
    }
}

impl Store {
    /// The widget's decisions, newest first: `active` keeps only those no
    /// update retired (the authoritative decided state, unbounded because at
    /// most one per input group stays active); otherwise the newest `limit`.
    pub async fn widget_interactions(
        &self,
        session_id: &str,
        widget_id: &str,
        active: bool,
        limit: i64,
    ) -> Result<Vec<StoredInteraction>> {
        let sql = format!(
            "SELECT {COLUMNS} FROM session_widget_interactions \
             WHERE session_id = $1 AND widget_id = $2 AND ($3 = FALSE OR retired = FALSE) \
             ORDER BY created_at_ms DESC, cmid LIMIT $4"
        );
        macro_rules! read {
            ($db:expr) => {
                sql::query_as::<_, Row>(&sql)
                    .bind(session_id)
                    .bind(widget_id)
                    .bind(active)
                    .bind(limit)
                    .fetch_all(&$db.pool)
                    .await?
            };
        }
        let rows = match &self.backend {
            StorageBackend::Postgres(db) => read!(db),
            StorageBackend::Sqlite(db) => read!(db),
        };
        rows.into_iter().map(interaction).collect()
    }

    /// The decision recorded under `cmid`, whatever its widget.
    pub async fn widget_interaction(
        &self,
        session_id: &str,
        cmid: &str,
    ) -> Result<Option<StoredInteraction>> {
        let sql = format!(
            "SELECT {COLUMNS} FROM session_widget_interactions WHERE session_id = $1 AND cmid = $2"
        );
        macro_rules! read {
            ($db:expr) => {
                sql::query_as::<_, Row>(&sql)
                    .bind(session_id)
                    .bind(cmid)
                    .fetch_optional(&$db.pool)
                    .await?
            };
        }
        let row = match &self.backend {
            StorageBackend::Postgres(db) => read!(db),
            StorageBackend::Sqlite(db) => read!(db),
        };
        row.map(interaction).transpose()
    }

    /// Whether the person's prompt recorded under `cmid` may be queued now,
    /// by a write ordered under `write`: no Clear committed since `write`
    /// was admitted, the record was made in the current transcript
    /// generation (a record from before this column existed, or written by
    /// a predecessor, falls back to its widget's tombstone), it is not
    /// retired and its widget is not cleared. Startup recovery and every
    /// retried send ask this, under the session's widget write order, right
    /// before they queue; Clear holds that order from its commit until the
    /// Hub has reset, so a cleared prompt is never queued again.
    pub async fn widget_prompt_deliverable(
        &self,
        write: &super::order::OrderedWidgetWrite,
        cmid: &str,
    ) -> Result<bool> {
        let stay = self.stay::<WidgetTables>().await?;
        let movement = write.admission.movement.clone();
        if let Some(owner) = stay.home() {
            let session = write.session_id().to_owned();
            let admitted = write.generation();
            let id = cmid.to_owned();
            return owner
                .read::<WidgetTables, _>(move |db| {
                    let current: String =
                        db.query_row("SELECT generation FROM core_widgets_moved", [], |row| {
                            row.get(0)
                        })?;
                    if movement.as_ref() != Some(&current) {
                        return Ok(false);
                    }
                    home::check_documents(db, &moving::cas(db)?, &session)?;
                    home::deliverable(db, &session, admitted, &id)
                })
                .await;
        }
        if movement.is_some() {
            return Ok(false);
        }
        let sql = "SELECT COUNT(*) FROM session_widget_interactions i \
             JOIN session_widgets w ON w.session_id = i.session_id AND w.widget_id = i.widget_id \
             WHERE i.session_id = $1 AND i.cmid = $2 AND i.retired = FALSE AND i.delivery_settled = FALSE AND w.cleared = FALSE \
             AND COALESCE((SELECT c.generation FROM session_widget_clears c WHERE c.session_id = $1), 0) = $3 \
             AND (i.generation IS NULL OR i.generation = $3)";
        macro_rules! read {
            ($db:expr) => {
                sql::query_as::<_, (i64,)>(sql)
                    .bind(write.session_id())
                    .bind(cmid)
                    .bind(write.generation())
                    .fetch_one(&$db.pool)
                    .await?
            };
        }
        let (rows,) = match &self.backend {
            StorageBackend::Postgres(db) => read!(db),
            StorageBackend::Sqlite(db) => read!(db),
        };
        Ok(rows > 0)
    }

    /// Retire decisions an update made obsolete; they never settle again.
    /// Runs under the update's order.
    pub async fn retire_widget_interactions(
        &self,
        write: &super::order::OrderedWidgetWrite,
        widget_id: &str,
        cmids: &[String],
    ) -> Result<()> {
        let session_id = write.session_id();
        for cmid in cmids {
            let sql = "UPDATE session_widget_interactions SET retired = TRUE \
                       WHERE session_id = $1 AND widget_id = $2 AND cmid = $3";
            macro_rules! retire {
                ($db:expr) => {
                    sql::query(sql)
                        .bind(session_id)
                        .bind(widget_id)
                        .bind(cmid)
                        .execute(&$db.pool)
                        .await?
                        .rows_affected()
                };
            }
            match &self.backend {
                StorageBackend::Postgres(db) => retire!(db),
                StorageBackend::Sqlite(db) => retire!(db),
            };
        }
        Ok(())
    }

    /// Whether the session's stored transcript holds the user echo of
    /// `cmid`: the durable proof that the prompt reached the conversation.
    pub async fn prompt_echoed(&self, session_id: &str, cmid: &str) -> Result<bool> {
        let echo = Find {
            cmid: Some(cmid),
            limit: 1,
            ..Find::default()
        };
        let mut rows = self.transcript(session_id).await?;
        Ok(!rows.outline(&echo).await?.is_empty())
    }

    /// Active decisions since `since_ms` on live widgets whose prompt has no
    /// stored echo, oldest first: each with the admission it was recorded
    /// under (its transcript generation), so recovery queues it only through
    /// [`Self::widget_prompt_deliverable`] under the session's order.
    pub async fn undelivered_widget_decisions(
        &self,
        since_ms: i64,
    ) -> Result<Vec<(super::order::WidgetAdmission, String, String)>> {
        self.pending_decisions(since_ms, since_ms).await
    }

    /// Main can only requeue recent clicks. The Home actor can also preserve
    /// older ones as recovery drafts, so it needs every pending click.
    pub async fn widget_decisions_for_recovery(
        &self,
        since_ms: i64,
    ) -> Result<Vec<(WidgetAdmission, String, String)>> {
        self.pending_decisions(since_ms, i64::MIN).await
    }

    async fn pending_decisions(
        &self,
        since_ms: i64,
        home_since_ms: i64,
    ) -> Result<Vec<(WidgetAdmission, String, String)>> {
        let stay = self.stay::<WidgetTables>().await?;
        if let Some(owner) = stay.home() {
            let (movement, clicks) = owner
                .read::<WidgetTables, _>(move |db| {
                    let movement: String =
                        db.query_row("SELECT generation FROM core_widgets_moved", [], |row| {
                            row.get(0)
                        })?;
                    Ok((movement, home::undelivered(db, home_since_ms)?))
                })
                .await?;
            let mut pending = Vec::new();
            for click in clicks {
                let delivered = self
                    .already_delivered(owner, &click.session, &click.cmid)
                    .await;
                if !needs_delivery(&click.session, delivered) {
                    continue;
                }
                let mut admission = WidgetAdmission::recorded(click.session, click.generation);
                admission.movement = Some(movement.clone());
                pending.push((admission, click.cmid, click.message));
            }
            return Ok(pending);
        }
        let select = "SELECT i.session_id, i.cmid, i.message, i.generation FROM session_widget_interactions i \
             JOIN session_widgets w ON w.session_id = i.session_id AND w.widget_id = i.widget_id \
             WHERE i.retired = FALSE AND i.delivery_settled = FALSE AND w.cleared = FALSE AND i.created_at_ms >= $1 \
             ORDER BY i.created_at_ms";
        macro_rules! read {
            ($db:expr) => {
                sql::query_as(select)
                    .bind(since_ms)
                    .fetch_all(&$db.pool)
                    .await?
            };
        }
        let rows: Vec<(String, String, String, Option<i64>)> = match &self.backend {
            StorageBackend::Postgres(db) => read!(db),
            StorageBackend::Sqlite(db) => read!(db),
        };
        let mut pending = Vec::with_capacity(rows.len());
        for (session_id, cmid, message, generation) in rows {
            if !needs_delivery(&session_id, self.prompt_echoed(&session_id, &cmid).await) {
                continue;
            }
            // A record without a generation predates it: it was admitted in
            // the generation current now unless a Clear tombstoned its widget,
            // which the query already excludes.
            let generation = match generation {
                Some(generation) => generation,
                None => self.session_widget_generation(&session_id).await?,
            };
            pending.push((
                super::order::WidgetAdmission::recorded(session_id, generation),
                cmid,
                message,
            ));
        }
        Ok(pending)
    }

    /// Record a decision once per `cmid`, under the transcript generation
    /// `write` was admitted in, and advance the widget's state version so
    /// every client redraws the input as decided. Returns the widget after
    /// the change, or `None` when the record already existed, the widget is
    /// gone, or a Clear committed since the write was admitted.
    pub async fn record_widget_interaction(
        &self,
        write: &super::order::OrderedWidgetWrite,
        widget_id: &str,
        record: &StoredInteraction,
    ) -> Result<Option<StoredWidget>> {
        let session_id = write.session_id();
        let admitted = write.generation();
        let labels = serde_json::to_string(&record.labels)?;
        macro_rules! record {
            ($db:expr, $lock:expr) => {{
                let mut tx = sql::begin(&$db.pool).await?;
                // Reserve the writer first (SQLite deferred-upgrade rule).
                sql::query("UPDATE session_widgets SET revision = revision WHERE FALSE")
                    .execute(&mut *tx)
                    .await?;
                if let Some(refused) =
                    super::lock_admitted!(tx, $lock, session_id, admitted)
                {
                    sql::rollback(tx).await?;
                    return refused.map(|()| None);
                }
                let bumped = sql::query(
                    "UPDATE session_widgets SET state_version = state_version + 1, updated_at_ms = $3 \
                     WHERE session_id = $1 AND widget_id = $2 AND cleared = FALSE",
                )
                .bind(session_id)
                .bind(widget_id)
                .bind(record.created_at_ms)
                .execute(&mut *tx)
                .await?
                .rows_affected();
                if bumped != 1 {
                    sql::rollback(tx).await?;
                    return Ok(None);
                }
                let inserted = sql::query(
                    "INSERT INTO session_widget_interactions \
                     (session_id, widget_id, cmid, revision, node_id, group_key, signature, labels, message, created_at_ms, generation) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) ON CONFLICT DO NOTHING",
                )
                .bind(session_id)
                .bind(widget_id)
                .bind(&record.cmid)
                .bind(record.revision)
                .bind(&record.node_id)
                .bind(&record.group_key)
                .bind(&record.signature)
                .bind(&labels)
                .bind(&record.message)
                .bind(record.created_at_ms)
                .bind(admitted)
                .execute(&mut *tx)
                .await?
                .rows_affected();
                if inserted != 1 {
                    sql::rollback(tx).await?;
                    return Ok(None);
                }
                sql::commit(tx).await?;
            }};
        }
        match &self.backend {
            StorageBackend::Postgres(db) => record!(db, super::LOCK_SESSION_PG),
            StorageBackend::Sqlite(db) => record!(db, super::LOCK_SESSION_SQLITE),
        }
        self.session_widget(session_id, widget_id).await
    }
}

#[cfg(test)]
mod tests {
    use super::super::WriteExtras;
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn a_decision_is_recorded_once_and_bumps_the_state_version() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", directory.path().to_owned())
            .await
            .unwrap();
        store.migrate().await.unwrap();
        store
            .insert_session(&super::super::super::storage_contract_tests::session("s1"))
            .await
            .unwrap();
        let document = json!({"schema":DOCUMENT_SCHEMA,"title":"t","root":{"type":"divider"}});
        store
            .publish_session_widget(
                &store.widget_write_now("s1").await.unwrap(),
                "w",
                &document,
                1,
                WriteExtras::default(),
            )
            .await
            .unwrap();
        let record = StoredInteraction {
            cmid: "widget-abc".into(),
            revision: 1,
            node_id: "ok".into(),
            group_key: "ok".into(),
            signature: "sig".into(),
            labels: vec!["Approve".into()],
            message: "Widget #w1 (revision 1): Approve".into(),
            created_at_ms: 5,
        };
        let widget = store
            .record_widget_interaction(&store.widget_write_now("s1").await.unwrap(), "w", &record)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(widget.state_version, 2);
        assert!(
            store
                .record_widget_interaction(
                    &store.widget_write_now("s1").await.unwrap(),
                    "w",
                    &record
                )
                .await
                .unwrap()
                .is_none(),
            "a retried decision records nothing new"
        );
        assert_eq!(
            store
                .widget_interactions("s1", "w", true, i64::MAX)
                .await
                .unwrap(),
            vec![record.clone()]
        );
        assert!(
            store
                .record_widget_interaction(
                    &store.widget_write_now("s1").await.unwrap(),
                    "missing",
                    &StoredInteraction {
                        cmid: "widget-other".into(),
                        ..record.clone()
                    }
                )
                .await
                .unwrap()
                .is_none()
        );
    }
}

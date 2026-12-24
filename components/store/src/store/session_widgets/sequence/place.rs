//! The questions of a run, asked of the main Store or of the rows in the ledger.
//! Sessions, transcripts and the count of Clears are in the main Store in both.
use std::collections::HashSet;

use anyhow::{Result, ensure};
use serde_json::Value;

use super::super::{
    PublishOutcome, StoredWidget, UpdateOutcome, WidgetWrite, WriteExtras,
    home::{self, WidgetTables},
    interactions::StoredInteraction,
    order::{OrderedWidgetWrite, WidgetAdmission},
};
use crate::{
    actor_ledger::{Connection, CoreTx, Ledger, LocalCas, WriteClass},
    session_rows::Body,
    store::{StorageBackend, Store, observed_sql as sql},
};

#[derive(Clone, Copy)]
pub struct Place<'a> {
    pub store: &'a Store,
    /// None: the widgets are in the main Store.
    pub ledger: Option<&'a Ledger>,
}

async fn write<T: Send + 'static>(
    ledger: &Ledger,
    work: impl FnOnce(&CoreTx<'_, WidgetTables>, &LocalCas) -> Result<T> + Send + 'static,
) -> Result<T> {
    let cas = ledger.cas().clone();
    ledger
        .core::<WidgetTables, _>(WriteClass::Control, move |tx| work(tx, &cas))
        .await
}

fn read<T>(ledger: &Ledger, ask: impl FnOnce(&Connection, &LocalCas) -> Result<T>) -> Result<T> {
    ledger.read(|db| ask(db, ledger.cas()))
}

/// The documents of a run are small. Every other one is an Object nevertheless.
fn body(cas: &LocalCas, document: &Value, now_ms: i64) -> Result<Body> {
    let text = serde_json::to_string(document)?;
    if now_ms % 2 == 0 {
        return Ok(Body::Object(cas.stage(text.as_bytes())?));
    }
    Body::stage(cas, text)
}

/// The actor of a purged session is gone, and so are its answers.
async fn exists(store: &Store, session: &str) -> Result<()> {
    let missing = store.missing_sessions(vec![session.to_owned()]).await?;
    ensure!(
        missing.purged.is_empty() && missing.unknown.is_empty(),
        "session {session} does not exist"
    );
    Ok(())
}

impl Place<'_> {
    pub async fn publish(
        &self,
        order: &OrderedWidgetWrite,
        id: &str,
        document: &Value,
        now_ms: i64,
        mut extras: WriteExtras<'_>,
    ) -> Result<PublishOutcome> {
        let Some(ledger) = self.ledger else {
            let store = self.store;
            return store
                .publish_session_widget(order, id, document, now_ms, extras)
                .await;
        };
        let (session, admitted) = (order.session_id().to_owned(), order.generation());
        exists(self.store, &session).await?;
        let planned = read(ledger, |db, _| {
            home::plan_publish(db, &session, admitted, id)
        })?;
        if planned.is_ok()
            && let Some(install) = extras.before_commit.as_mut()
            && install().is_err()
        {
            return Ok(PublishOutcome::Unstored);
        }
        let body = body(ledger.cas(), document, now_ms)?;
        let id = id.to_owned();
        write(ledger, move |tx, cas| {
            home::publish(tx, cas, (&session, admitted), &id, body, now_ms)
        })
        .await
    }

    pub async fn update(
        &self,
        order: &OrderedWidgetWrite,
        id: &str,
        expected: i64,
        change: WidgetWrite,
        now_ms: i64,
        mut extras: WriteExtras<'_>,
    ) -> Result<UpdateOutcome> {
        let Some(ledger) = self.ledger else {
            let store = self.store;
            return store
                .update_session_widget(order, id, expected, change, now_ms, extras)
                .await;
        };
        let (session, admitted) = (order.session_id().to_owned(), order.generation());
        let close = matches!(change, WidgetWrite::Close(_));
        let planned = read(ledger, |db, _| {
            home::plan_update(db, &session, admitted, id, expected, close)
        })?;
        if let Err(refusal) = planned {
            return Ok(refusal.into());
        }
        let document = match change {
            WidgetWrite::Document(document) => document,
            WidgetWrite::Close(summary) => {
                let last = self.widget(&session, id).await?;
                let mut document = last.map_or(Value::Null, |widget| widget.document);
                if let Some(summary) = summary {
                    document["summary"] = Value::String(summary);
                }
                document
            }
        };
        if let Some(install) = extras.before_commit.as_mut()
            && install().is_err()
        {
            return Ok(UpdateOutcome::Unstored);
        }
        let body = body(ledger.cas(), &document, now_ms)?;
        let id = id.to_owned();
        write(ledger, move |tx, cas| {
            let (whose, which) = ((session.as_str(), admitted), (id.as_str(), expected));
            home::update(tx, cas, whose, which, (body, close), now_ms)
        })
        .await
    }

    pub async fn click(
        &self,
        order: &OrderedWidgetWrite,
        id: &str,
        record: &StoredInteraction,
    ) -> Result<Option<StoredWidget>> {
        let Some(ledger) = self.ledger else {
            let store = self.store;
            return store.record_widget_interaction(order, id, record).await;
        };
        let (session, admitted) = (order.session_id().to_owned(), order.generation());
        exists(self.store, &session).await?;
        let (id, record) = (id.to_owned(), record.clone());
        write(ledger, move |tx, cas| {
            home::click(tx, cas, (&session, admitted), &id, &record)
        })
        .await
    }

    pub async fn deliverable(&self, order: &OrderedWidgetWrite, cmid: &str) -> Result<bool> {
        let Some(ledger) = self.ledger else {
            return self.store.widget_prompt_deliverable(order, cmid).await;
        };
        let (session, admitted) = (order.session_id(), order.generation());
        read(ledger, |db, _| {
            home::deliverable(db, session, admitted, cmid)
        })
    }

    pub async fn retire(
        &self,
        order: &OrderedWidgetWrite,
        id: &str,
        clicks: &[String],
    ) -> Result<()> {
        let Some(ledger) = self.ledger else {
            let store = self.store;
            return store.retire_widget_interactions(order, id, clicks).await;
        };
        let (session, id) = (order.session_id().to_owned(), id.to_owned());
        let clicks = clicks.to_vec();
        write(ledger, move |tx, _| {
            home::retire(tx, &session, &id, &clicks)
        })
        .await
    }

    /// What a commit of `managed_calls/notice_delivery.rs` does to the click.
    pub async fn settle(&self, session: &str, cmid: &str) -> Result<u64> {
        const SETTLE: &str = "UPDATE session_widget_interactions SET delivery_settled = TRUE \
             WHERE session_id = $1 AND cmid = $2";
        if let Some(ledger) = self.ledger {
            let (session, cmid) = (session.to_owned(), cmid.to_owned());
            let settled = write(ledger, move |tx, _| home::settle(tx, &session, &cmid));
            return Ok(settled.await?.into());
        }
        macro_rules! settle {
            ($db:expr) => {
                sql::query(SETTLE)
                    .bind(session)
                    .bind(cmid)
                    .execute(&$db.pool)
                    .await?
                    .rows_affected()
            };
        }
        Ok(match &self.store.backend {
            StorageBackend::Postgres(db) => settle!(db),
            StorageBackend::Sqlite(db) => settle!(db),
        })
    }

    /// The main Store commits the Clear and counts it. The ledger hears the
    /// number, here twice, as after a restart.
    pub async fn clear(&self, session: &str) -> Result<Option<i64>> {
        self.store.clear_events(session, 0).await?;
        let clears = self.store.settled_widget_generation(session).await?;
        if let (Some(ledger), Some(clears)) = (self.ledger, clears) {
            // The last one comes from an older copy of the main Store.
            for clears in [clears, clears, clears - 1] {
                let session = session.to_owned();
                write(ledger, move |tx, _| home::cleared(tx, &session, clears)).await?;
            }
        }
        Ok(clears)
    }

    /// The purge of a session has passed. Said twice.
    pub async fn forget(&self, sessions: impl Iterator<Item = &String>) -> Result<()> {
        let Some(ledger) = self.ledger else {
            return Ok(());
        };
        let missing = self.store.missing_sessions(sessions.cloned().collect());
        let purged = missing.await?.purged;
        for _ in 0..2 {
            for session in &purged {
                let session = session.clone();
                write(ledger, move |tx, _| home::forget(tx, &session)).await?;
            }
        }
        Ok(())
    }

    pub async fn widget(&self, session: &str, id: &str) -> Result<Option<StoredWidget>> {
        match self.ledger {
            None => self.store.session_widget(session, id).await,
            Some(ledger) => read(ledger, |db, cas| home::widget(db, cas, session, id)),
        }
    }

    pub async fn widgets(
        &self,
        session: &str,
        after: Option<&str>,
        include_closed: bool,
        limit: i64,
    ) -> Result<Vec<StoredWidget>> {
        let Some(ledger) = self.ledger else {
            let store = self.store;
            return store
                .session_widgets(session, after, include_closed, limit)
                .await;
        };
        read(ledger, |db, cas| {
            home::widgets(db, cas, session, after, include_closed, limit)
        })
    }

    pub async fn interactions(
        &self,
        session: &str,
        id: &str,
        active: bool,
        limit: i64,
    ) -> Result<Vec<StoredInteraction>> {
        let Some(ledger) = self.ledger else {
            let store = self.store;
            return store.widget_interactions(session, id, active, limit).await;
        };
        read(ledger, |db, _| {
            home::interactions(db, session, id, active, limit)
        })
    }

    pub async fn interaction(
        &self,
        session: &str,
        cmid: &str,
    ) -> Result<Option<StoredInteraction>> {
        match self.ledger {
            None => self.store.widget_interaction(session, cmid).await,
            Some(ledger) => read(ledger, |db, _| home::interaction(db, session, cmid)),
        }
    }

    pub async fn undelivered(&self) -> Result<Vec<(WidgetAdmission, String, String)>> {
        let Some(ledger) = self.ledger else {
            return self.store.undelivered_widget_decisions(0).await;
        };
        let mut open = Vec::new();
        for one in read(ledger, |db, _| home::undelivered(db, 0))? {
            if !self.store.prompt_echoed(&one.session, &one.cmid).await? {
                let admission = WidgetAdmission::recorded(one.session, one.generation);
                open.push((admission, one.cmid, one.message));
            }
        }
        Ok(open)
    }

    pub async fn images(&self) -> Result<HashSet<String>> {
        let mut images = HashSet::new();
        if let Some(ledger) = self.ledger {
            for document in read(ledger, home::live_documents)? {
                super::super::collect_document_references(&document, &mut images);
            }
            return Ok(images);
        }
        match &self.store.backend {
            StorageBackend::Postgres(db) => {
                super::super::collect_live_widget_references_pg(&db.pool, &mut images).await?;
            }
            StorageBackend::Sqlite(db) => {
                super::super::collect_live_widget_references_sqlite(&db.pool, &mut images).await?;
            }
        }
        Ok(images)
    }
}

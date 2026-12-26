//! Notice delivery may observe a queued, drafted or withdrawn widget prompt.
//! Hold the owner through the conditional pending commit. On Main the click
//! shares that transaction. In Home the actor already settles a prompt with
//! its intake. The observation is idempotent, even if intake won the race.
use super::home::{self, WidgetTables};
use crate::{
    model::QueuedMessage,
    store::{
        StorageBackend, Store,
        ledger_place::{Home, Stay},
        observed_sql as sql,
    },
};
use anyhow::{Result, bail};

pub(in crate::store) struct Delivery<'a> {
    owner: Option<Stay<'a>>,
    clicks: Vec<String>,
}

impl<'a> Delivery<'a> {
    pub(in crate::store) async fn pending(
        store: &'a Store,
        queue: &[QueuedMessage],
        drafts: &[QueuedMessage],
        retired: &[String],
    ) -> Result<Self> {
        let clicks: Vec<_> = queue
            .iter()
            .chain(drafts)
            .filter_map(|row| row.cmid.as_ref())
            .chain(retired)
            .filter(|id| id.starts_with("widget-"))
            .cloned()
            .collect();
        let owner = if clicks.is_empty() {
            None
        } else {
            Some(store.stay::<WidgetTables>().await?)
        };
        Ok(Self { owner, clicks })
    }

    pub(in crate::store) fn main(&self) -> &[String] {
        if self.owner.as_ref().and_then(Stay::home).is_some() {
            &[]
        } else {
            &self.clicks
        }
    }

    pub(in crate::store) async fn committed(self, session: &str, applied: bool) -> bool {
        if applied && let Some(owner) = self.owner.as_ref().and_then(Stay::home) {
            settle(owner, session, self.clicks).await;
        }
        applied
    }
}

// Main has committed already. A failed acknowledgement must never look like a
// failed queue commit. Recovery checks the durable result before offering a click.
async fn settle(owner: &Home, session: &str, clicks: Vec<String>) {
    let id = session.to_owned();
    let result = owner
        .write::<WidgetTables, _>(move |tx| {
            for cmid in clicks {
                home::settle(tx, &id, &cmid)?;
            }
            Ok(())
        })
        .await;
    if let Err(error) = result {
        tracing::warn!(session, %error, "widget delivery committed, recovery will retry settlement");
    }
}

impl Store {
    /// A pending commit may have survived without the corresponding Home write.
    pub(super) async fn already_delivered(
        &self,
        owner: &Home,
        session: &str,
        cmid: &str,
    ) -> Result<bool> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("only SQLite widgets move")
        };
        let found: (bool,) = sql::query_as(
            "SELECT EXISTS(
                SELECT 1 FROM sessions s, json_each(s.queue) q
                WHERE s.id=?1 AND json_extract(q.value,'$.cmid')=?2
                UNION ALL SELECT 1 FROM sessions s, json_each(s.drafts) d
                WHERE s.id=?1 AND json_extract(d.value,'$.cmid')=?2
                UNION ALL SELECT 1 FROM prompt_dispatches
                WHERE session_id=?1 AND cmid=?2 AND undelivered_retired=1)",
        )
        .bind(session)
        .bind(cmid)
        .fetch_one(&db.pool)
        .await?;
        if found.0 || self.prompt_echoed(session, cmid).await? {
            settle(owner, session, vec![cmid.to_owned()]).await;
            return Ok(true);
        }
        Ok(false)
    }
}

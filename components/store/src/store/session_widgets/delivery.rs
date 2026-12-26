//! Notice delivery may observe a queued, drafted or withdrawn widget prompt.
//! Hold the owner through the conditional pending commit. On Main the click
//! shares that transaction. In Home the actor already settles a prompt with
//! its intake. The observation is idempotent, even if intake won the race.
use super::home::{self, WidgetTables};
use crate::{
    model::QueuedMessage,
    store::{Store, ledger_place::Stay},
};
use anyhow::Result;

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

    pub(in crate::store) async fn committed(self, session: &str, applied: bool) -> Result<bool> {
        if applied && let Some(owner) = self.owner.as_ref().and_then(Stay::home) {
            let session = session.to_owned();
            owner
                .write::<WidgetTables, _>(move |tx| {
                    for cmid in self.clicks {
                        home::settle(tx, &session, &cmid)?;
                    }
                    Ok(())
                })
                .await?;
        }
        Ok(applied)
    }
}

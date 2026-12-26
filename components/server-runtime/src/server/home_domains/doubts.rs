//! The holds of the accounts and the Machines, while nobody can say which store has them.
//! They are unavailable until a person has chosen here. This needs no open Home, because
//! the ledger can be what is missing.
use std::sync::Arc;

use anyhow::{Context as _, bail};
use serde_json::{Map, Value, json};

use super::Target;
use crate::{
    server::{AppState, provider_accounts::controls},
    store::{Keep, Store},
};

#[derive(Clone, Copy, Debug)]
pub enum Doubt {
    Holds,
    Machines,
    Usage,
    Outbox,
    #[cfg(test)]
    AccountRegistry,
}

/// What is in doubt now, by domain. Empty while everything is where it should be.
///
/// # Errors
/// When the main Store cannot be read.
pub async fn shown(store: &Store) -> anyhow::Result<Map<String, Value>> {
    let mut doubts = vec![
        #[cfg(test)]
        ("account_registry", store.account_registry_doubt().await?),
        ("holds", store.holds_doubt().await?),
        ("machines", store.machines_doubt().await?),
    ];
    if crate::ledger_format::READER >= crate::ledger_format::USAGE {
        doubts.push(("usage", store.usage_doubt().await?));
    }
    if cfg!(test) || crate::ledger_format::READER >= crate::ledger_format::OUTBOX {
        doubts.push(("outbox", store.outbox_difference().await?));
    }
    let doubts = doubts.into_iter().filter_map(|(name, difference)| {
        let shown = json!({"place": "in_doubt", "difference": difference?});
        Some((name.to_owned(), shown))
    });
    Ok(doubts.collect())
}

/// Go on with one side. It runs in a task of its own, so a caller who goes away does not
/// cut it in two.
///
/// # Errors
/// When nothing is in doubt, or `accept` is not what `shown` said. After any other failure
/// the domain stays unavailable.
pub async fn settle(
    state: Arc<AppState>,
    doubt: Doubt,
    target: Target,
    accept: Option<String>,
) -> anyhow::Result<()> {
    let Some(accept) = accept else {
        if matches!(doubt, Doubt::Outbox) {
            bail!("an outbox choice needs --accept");
        }
        bail!("this release moves neither holds nor Machines; a choice needs --accept");
    };
    let keep = match target {
        Target::Main => Keep::Main,
        Target::Home => Keep::Home,
    };
    let settled = tokio::spawn(async move {
        match doubt {
            Doubt::Holds => controls::settle_holds(&state.accounts, keep, &accept).await,
            Doubt::Usage => {
                state
                    .store
                    .as_ref()
                    .context("no store")?
                    .settle_usage(keep, &accept)
                    .await
            }
            #[cfg(test)]
            Doubt::AccountRegistry => {
                let store = state.store.as_ref().context("no store")?;
                store.settle_account_registry(keep, &accept).await
            }
            Doubt::Outbox => {
                let store = state.store.as_ref().context("no store")?;
                store.settle_outbox(keep, &accept).await
            }
            Doubt::Machines => {
                let store = state.store.as_ref().context("no store")?;
                store.settle_machines(keep, &accept).await
            }
        }
    });
    settled.await?
}

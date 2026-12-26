//! The actor owns the prompt queue. Send evidence stays in the ledger even
//! when the worker binding returns to Main. Neither is an independently
//! movable part, so their proof is the actor and binding generations.
use super::{At, Here, Location, Stay, Store};
use crate::{
    actor_ledger::{Connection, CoreTables, Ledger},
    file_origin::{Origins, has_table},
    session_binding::rows as binding,
    session_rows,
};
use anyhow::{Context as _, Result, ensure};
use std::{
    marker::PhantomData,
    sync::{Arc, OnceLock},
};

pub struct Sends;
impl CoreTables for Sends {
    const NAME: &'static str = "delivery";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_delivery_sends(
            effect TEXT PRIMARY KEY,
            command_id TEXT NOT NULL UNIQUE,
            session TEXT NOT NULL,
            owner INTEGER NOT NULL,
            epoch INTEGER NOT NULL,
            item TEXT NOT NULL,
            cmid TEXT,
            part INTEGER NOT NULL,
            revision INTEGER NOT NULL,
            worker TEXT NOT NULL,
            outcome TEXT NOT NULL CHECK(outcome IN ('unknown','refused','delivered')),
            result TEXT,
            CHECK((outcome='unknown')=(result IS NULL)),
            UNIQUE(session,owner,epoch)
        ) STRICT;
        CREATE INDEX core_delivery_item ON core_delivery_sends(session,item)
            WHERE outcome!='refused';
        CREATE UNIQUE INDEX core_delivery_message ON core_delivery_sends(session,cmid)
            WHERE outcome!='refused' AND cmid IS NOT NULL;
    "];
}

pub type PromptRows = Here<Sends>;

pub struct PromptAccess<'a> {
    _stay: Option<Stay<'a>>,
    pub here: PromptRows,
}

pub(super) struct Owner {
    generation: u64,
    origins: Option<Arc<Origins>>,
    direct: bool,
    part: OnceLock<binding::Part>,
}

impl Owner {
    pub(super) fn check(&self, db: &Connection, session: &str) -> Result<()> {
        let installed = has_table(db, "core_session_parts")?;
        if self.direct || installed || has_table(db, "core_delivery_sends")? {
            self.origins
                .as_ref()
                .context("no Home witness")?
                .check_open_ledger(db)?;
        }
        if installed {
            let part = binding::part(db, session)?;
            let expected = if self.direct {
                binding::Place::Actor
            } else {
                binding::Place::Main
            };
            ensure!(
                part.place == expected && self.part.get_or_init(|| part) == &part,
                "session binding moved"
            );
        } else {
            ensure!(!self.direct, "no session binding");
        }
        ensure!(
            session_rows::generation(db, session)? == Some(self.generation),
            "session changed owner"
        );
        Ok(())
    }
}

impl<'a> PromptAccess<'a> {
    /// Hold the shared move lock for the operation. Only the old bridge
    /// without moved rows can work without an observed Store.
    pub async fn acquire(
        store: Option<&'a Store>,
        ledger: &Ledger,
        session: &str,
        generation: u64,
        direct: bool,
    ) -> Self {
        let stay = match store {
            Some(store) => Some(store.sessions_stay().await),
            None => None,
        };
        let owner = Owner {
            generation,
            origins: store.map(|store| store.origins().clone()),
            direct,
            part: OnceLock::new(),
        };
        let at = At {
            session: session.to_owned(),
            ledger: ledger.clone(),
            location: Location::Prompt(owner),
        };
        Self {
            _stay: stay,
            here: Here {
                at: Arc::new(at),
                part: PhantomData,
            },
        }
    }
}

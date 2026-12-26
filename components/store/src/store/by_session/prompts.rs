//! The actor owns the prompt queue. Send evidence stays in the ledger even
//! when the worker binding returns to Main. Neither is an independently
//! movable part, so their proof is the actor and binding generations.
use super::{At, Here, Location, Stay, Store};
use crate::{
    actor_ledger::{Connection, CoreTables, Ledger},
    file_origin::{has_table, ledger_restored_since},
    session_binding::rows as binding,
    session_rows,
};
use anyhow::{Context as _, Result, ensure};
use std::{
    marker::PhantomData,
    path::PathBuf,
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

impl Sends {
    /// A connection remembers commands only until it disconnects. On every
    /// admission, including the first after startup, an unknown command holds
    /// the whole session until the actor has evidence for that exact prompt.
    /// A missing prompt row cannot release the hold. Even after `NoTrace`,
    /// only a person with a fresh message and effect may reuse a parked item.
    pub fn available(
        db: &Connection,
        session: &str,
        item: &str,
        cmid: Option<&str>,
        effect: &str,
        owner_request: bool,
    ) -> Result<bool> {
        Ok(db.query_row(
            "SELECT NOT EXISTS(
                SELECT 1 FROM core_delivery_sends s
                LEFT JOIN core_session_prompts p ON p.effect_id=s.effect
                   AND p.session_id=s.session AND p.generation=s.owner AND p.epoch=s.epoch
                   AND p.item_id=s.item AND p.cmid IS s.cmid
                WHERE s.session=?1 AND s.outcome!='refused'
                  AND (s.outcome='unknown' OR s.effect=?4 OR s.cmid=?3 OR s.item=?2)
                  AND (s.effect=?4 OR s.cmid=?3
                    OR (s.outcome='unknown' AND
                        (p.stage IS NULL OR p.stage NOT IN ('parked','delivered','ended')))
                    OR (s.item=?2 AND NOT (?5 AND ?3 IS NOT NULL AND p.stage IS 'parked'))))",
            (session, item, cmid, effect, owner_request),
            |row| row.get(0),
        )?)
    }
}

pub type PromptRows = Here<Sends>;

pub struct PromptAccess<'a> {
    _stay: Option<Stay<'a>>,
    pub here: PromptRows,
}

pub(super) struct Owner {
    generation: u64,
    observed: Option<(PathBuf, Option<i64>)>,
    direct: bool,
    part: OnceLock<binding::Part>,
}

impl Owner {
    pub(super) fn check(&self, db: &Connection, session: &str) -> Result<()> {
        let installed = has_table(db, "core_session_parts")?;
        if self.direct || installed || has_table(db, "core_delivery_sends")? {
            let (home, restored) = self.observed.as_ref().context("no Home witness")?;
            ensure!(
                !ledger_restored_since(db, home, *restored)?,
                "ledger copy changed"
            );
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
            ensure!(
                !self.direct && self.part.get().is_none(),
                "no session binding"
            );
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
            observed: store.and_then(|store| store.origins().observed_ledger()),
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

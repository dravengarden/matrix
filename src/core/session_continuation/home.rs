//! Fork and context receipts in the session's commit. The session lane owns
//! admission and the binding. These functions neither dispatch nor start work.
//! The two settings are classified as Settled by the queue import. The other
//! settings (carrier, override, consent) belong to session details.
use anyhow::{Context as _, Result, ensure};
use rusqlite::{Connection, OptionalExtension as _, params};
use serde_json::Value;

use crate::{
    actor_ledger::CoreTables,
    core::{ForkRecord, ForkState, settings_keys as keys},
    session_context::Context,
    session_rows::{self, Tx},
};

pub mod moving;
#[cfg(test)]
mod tests;

pub struct Tables;

impl CoreTables for Tables {
    const NAME: &'static str = "session_context";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_session_context_rows(
            session TEXT PRIMARY KEY,
            owner INTEGER NOT NULL,
            generation TEXT NOT NULL,
            place TEXT NOT NULL CHECK(place IN ('actor','leaving','main')),
            fork TEXT,
            context TEXT,
            initial INTEGER NOT NULL CHECK(initial IN (0,1) AND (initial=0 OR place='main')),
            CHECK(place <> 'main' OR (fork IS NULL AND context IS NULL))
        ) STRICT;
        CREATE UNIQUE INDEX core_session_context_operations ON core_session_context_rows(
            json_extract(fork,'$.source_session_id'),json_extract(fork,'$.operation')
        ) WHERE fork IS NOT NULL;
    "];
}

/// Keep even explicit nulls and unknown fields intact on a round trip.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rows {
    fork: Option<String>,
    context: Option<String>,
}

fn decode<T: serde::de::DeserializeOwned>(raw: Option<&str>) -> Result<Option<T>> {
    Ok(raw
        .map(serde_json::from_str::<Option<T>>)
        .transpose()?
        .flatten())
}

impl Rows {
    pub fn fork(&self) -> Result<Option<ForkRecord>> {
        let fork = decode::<ForkRecord>(self.fork.as_deref())?;
        if let Some(record) = &fork {
            ensure!(
                !record.source_session_id.is_empty() && !record.operation.is_empty(),
                "incomplete fork receipt"
            );
        }
        Ok(fork)
    }

    pub fn context(&self) -> Result<Context> {
        let context = decode::<Context>(self.context.as_deref())?.unwrap_or_default();
        context.validate().map_err(anyhow::Error::msg)?;
        Ok(context)
    }

    fn settled(&self) -> Result<()> {
        if let Some(record) = self.fork()? {
            ensure!(
                !matches!(record.state, ForkState::Staging | ForkState::Pending),
                "the native fork is open"
            );
        }
        ensure!(!self.context()?.pending(), "the context is open");
        Ok(())
    }
}

/// Both generations must come from the session lane, never from a stale view.
#[derive(Clone, Copy)]
pub struct At<'a> {
    pub session: &'a str,
    pub owner: u64,
    pub generation: &'a str,
}

impl At<'_> {
    fn check(self, db: &Connection) -> Result<()> {
        ensure!(
            !self.session.is_empty()
                && !self.generation.is_empty()
                && session_rows::generation(db, self.session)? == Some(self.owner),
            "the session changed hands"
        );
        Ok(())
    }

    pub fn read(self, db: &Connection) -> Result<Rows> {
        self.check(db)?;
        let rows = db
            .query_row(
                "SELECT fork,context FROM core_session_context_rows
             WHERE session=? AND owner=? AND generation=? AND place='actor'",
                params![self.session, self.owner, self.generation],
                |row| {
                    Ok(Rows {
                        fork: row.get(0)?,
                        context: row.get(1)?,
                    })
                },
            )
            .optional()?
            .context("no current context generation")?;
        rows.fork()?;
        rows.context()?;
        Ok(rows)
    }

    /// Compare the whole receipt. A carrier or renewal may change without
    /// changing the user's revision. The caller propagates errors out of the turn.
    pub fn change(self, tx: &Tx<'_>, before: &Rows, context: &Context) -> Result<()> {
        ensure!(self.read(tx)? == *before, "the context changed");
        context.validate().map_err(anyhow::Error::msg)?;
        let mut value = serde_json::to_value(context)?;
        if let Some(old) = decode::<Value>(before.context.as_deref())? {
            let known = serde_json::to_value(before.context()?)?;
            for (key, field) in old.as_object().context("invalid context")? {
                if known.get(key).is_none() && !field.is_null() && value.get(key).is_none() {
                    // Never silently drop a newer reader's fields.
                    value[key] = field.clone();
                }
            }
        }
        tx.execute(
            "UPDATE core_session_context_rows SET context=? WHERE session=?",
            params![value.to_string(), self.session],
        )?;
        Ok(())
    }
}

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
    const STEPS: &'static [&'static str] = &[
        "
        CREATE TABLE core_session_context_rows(
            session TEXT PRIMARY KEY,
            owner INTEGER NOT NULL,
            generation TEXT NOT NULL,
            place TEXT NOT NULL CHECK(place IN ('actor','leaving','main')),
            fork TEXT,
            context TEXT,
            initial INTEGER NOT NULL CHECK(initial IN (0,1) AND (initial=0 OR place='main')),
            returned BLOB,
            CHECK((returned IS NOT NULL) = (place='main' AND initial=0)),
            CHECK(place <> 'main' OR (fork IS NULL AND context IS NULL))
        ) STRICT;
        CREATE UNIQUE INDEX core_session_context_operations ON core_session_context_rows(
            json_extract(fork,'$.source_session_id'),json_extract(fork,'$.operation')
        ) WHERE fork IS NOT NULL;
    ",
        "ALTER TABLE core_session_context_rows ADD COLUMN main_epoch INTEGER;
        ALTER TABLE core_session_context_rows ADD COLUMN ledger_epoch INTEGER;",
    ];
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

use crate::core::rule_inputs::{rule_row, rule_rows};
use crate::matrix_session_rules::transcript;
use crate::model::Envelope;

/// The queue and binding participants have already closed admission. A
/// rollover never submits the prompt. Its existing dispatch keeps ownership.
pub struct Renewal<'a> {
    pub session: &'a str,
    pub cmid: &'a str,
    pub native: &'a str,
    pub revision: u64,
    pub at_ms: i64,
    pub rollover: crate::context_rollover::Rollover,
}

impl At<'_> {
    /// The binding participant checks revision, native ID, dormancy and
    /// next_seq, appends the marker, fences the native ID and clears usage and
    /// legacy delegation in this same transaction. An error aborts the turn.
    pub fn renew(
        self,
        tx: &Tx<'_>,
        before: &Rows,
        renewal: &Renewal<'_>,
        reset: impl FnOnce(&Tx<'_>, &Renewal<'_>, Envelope) -> Result<()>,
    ) -> Result<()> {
        let mut context = before.context()?;
        ensure!(
            !context.pending() && before.fork()?.is_none(),
            "context held"
        );
        let cut = renewal.rollover.before;
        ensure!(
            self.session == renewal.session
                && !renewal.native.is_empty()
                && !renewal.cmid.is_empty()
                && cut > 0
                && context.rollover.as_ref().is_none_or(|old| old.before < cut),
            "stale renewal"
        );
        ensure!(
            !session_rows::used(tx, self.session, renewal.cmid, session_rows::Use::Ever)?,
            "the prompt may have left"
        );
        context.rollover = Some(renewal.rollover.clone());
        self.change(tx, before, &context)?;
        let marker = Envelope {
            session_id: self.session.to_owned(),
            seq: cut,
            event: crate::core::context_rollover::renewal_marker(
                renewal.at_ms,
                cut,
                renewal.rollover.idle_ms,
                renewal.rollover.context_used,
            ),
            cmid: None,
        };
        reset(tx, renewal, marker)
    }

    /// Use the same history rules for restored and newly committed receipts.
    pub fn preamble(
        self,
        db: &Connection,
        log: &[Envelope],
        complete: bool,
    ) -> Result<Option<String>> {
        let Some(rollover) = self.read(db)?.context()?.rollover else {
            return Ok(None);
        };
        ensure!(
            log.iter().all(|row| row.session_id == self.session),
            "wrong transcript"
        );
        Ok(
            transcript::renewal_pending(log.iter().map(rule_row), complete, rollover.before)
                .then(|| crate::session_context::renewal_text(self.session, &rollover)),
        )
    }
}

/// A retry consults moved destinations too, before reserving a new one.
/// A destination on its way back is not absent.
pub fn by_operation(
    db: &Connection,
    source: &str,
    operation: &str,
) -> Result<Option<(String, ForkRecord)>> {
    let found: Option<(String, u64, String)> = db
        .query_row(
            "SELECT session,owner,generation FROM core_session_context_rows
         WHERE fork IS NOT NULL AND json_extract(fork,'$.source_session_id')=?
         AND json_extract(fork,'$.operation')=?",
            [source, operation],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((id, owner, generation)) = found else {
        return Ok(None);
    };
    let at = At {
        session: &id,
        owner,
        generation: &generation,
    };
    let record = at.read(db)?.fork()?.context("missing fork")?;
    Ok(Some((id, record)))
}

/// Source capture under the lineage pin. The caller supplies the complete
/// current history. No fallback to a newer boundary if the answer is missing.
pub fn fork_cut(
    id: &str,
    log: &[Envelope],
    message: Option<&str>,
    running: bool,
) -> Result<(u64, Option<String>)> {
    ensure!(
        log.iter().all(|row| row.session_id == id)
            && log.windows(2).all(|pair| pair[0].seq < pair[1].seq),
        "wrong transcript"
    );
    let rows = rule_rows(log);
    let after = |row: &Envelope| row.seq.checked_add(1).context("history exhausted");
    let Some(mid) = message else {
        ensure!(!running, "a turn is running");
        return Ok((
            after(log.last().context("no history")?)?,
            transcript::last_answer(rows.into_iter(), false).map(str::to_owned),
        ));
    };
    ensure!(
        transcript::fork_point(&rows, mid, true, running) == crate::core::ForkPoint::Completed,
        "not a completed answer"
    );
    let cut = match transcript::turn_cut(&rows, mid).context("missing end of turn")? {
        transcript::Cut::After(i) => after(&log[i])?,
        transcript::Cut::Before(i) => log[i].seq,
    };
    Ok((cut, None))
}

impl At<'_> {
    /// The gate used by a queue turn. A lost reply never creates a new
    /// exception. Only the bootstrap of a preparing delivery can pass, and
    /// only before the ledger has a possibly delivered prompt of that ID.
    pub fn dispatch_context(
        self,
        db: &Connection,
        editing_or_advancing: bool,
        taken_over: bool,
    ) -> Result<crate::matrix_session_rules::session::Context> {
        use crate::matrix_session_rules::session::Context as Gate;
        let rows = self.read(db)?;
        let context = rows.context()?;
        if editing_or_advancing
            || context.revision != context.applied_revision
            || rows.fork()?.is_some_and(|r| r.state.holds_launch())
        {
            return Ok(Gate::Held { except: None });
        }
        if let Some(delivery) = context.delivery
            && matches!(delivery.state.as_str(), "preparing" | "unknown")
        {
            let mut except = None;
            if delivery.state == "preparing"
                && delivery.session_id == self.session
                && let Some(injection) = context.injection
                && injection.cmid == format!("context-{}", delivery.operation)
                && !session_rows::used(db, self.session, &injection.cmid, session_rows::Use::Ever)?
            {
                except = Some(injection.cmid);
            }
            return Ok(Gate::Held { except });
        }
        Ok(if taken_over {
            Gate::TakenOver
        } else {
            Gate::Open
        })
    }
}

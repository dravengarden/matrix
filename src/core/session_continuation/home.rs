//! Fork and context receipts in the session's commit. The session lane owns
//! admission and the binding. These functions neither dispatch nor start work.
//! The two settings are classified as Settled by the queue import. The other
//! settings (carrier, override, consent) belong to session details.
use anyhow::{Context as _, Result, ensure};
use rusqlite::{Connection, params};
use serde_json::Value;

use crate::{
    core::ForkRecord,
    session_context::Context,
    session_rows::{self, Tx},
    store::{
        SessionStay,
        session_context_home::{Here, Stored},
    },
};

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rows(Stored);

fn decode<T: serde::de::DeserializeOwned>(raw: Option<&str>) -> Result<Option<T>> {
    Ok(raw
        .map(serde_json::from_str::<Option<T>>)
        .transpose()?
        .flatten())
}

impl Rows {
    pub fn fork(&self) -> Result<Option<ForkRecord>> {
        let fork = decode::<ForkRecord>(self.0.fork.as_deref())?;
        if let Some(record) = &fork {
            ensure!(
                !record.source_session_id.is_empty() && !record.operation.is_empty(),
                "incomplete fork receipt"
            );
        }
        Ok(fork)
    }

    pub fn context(&self) -> Result<Context> {
        let context = decode::<Context>(self.0.context.as_deref())?.unwrap_or_default();
        context.validate().map_err(anyhow::Error::msg)?;
        Ok(context)
    }
}

/// The actor owner and the context generation are checked independently.
#[derive(Clone, Copy)]
pub struct At<'a> {
    pub here: &'a Here<'a>,
    pub owner: u64,
}

impl At<'_> {
    pub fn read(self, db: &Connection) -> Result<Rows> {
        let rows = Rows(self.here.read(db)?);
        ensure!(
            session_rows::generation(db, self.here.session())? == Some(self.owner),
            "the session changed hands"
        );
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
        if let Some(old) = decode::<Value>(before.0.context.as_deref())? {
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
            params![value.to_string(), self.here.session()],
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
        self.here.check(tx)?;
        let mut context = before.context()?;
        ensure!(
            !context.pending() && before.fork()?.is_none(),
            "context held"
        );
        let cut = renewal.rollover.before;
        ensure!(
            self.here.session() == renewal.session
                && !renewal.native.is_empty()
                && !renewal.cmid.is_empty()
                && cut > 0
                && context.rollover.as_ref().is_none_or(|old| old.before < cut),
            "stale renewal"
        );
        ensure!(
            !session_rows::used(
                tx,
                self.here.session(),
                renewal.cmid,
                session_rows::Use::Ever
            )?,
            "the prompt may have left"
        );
        context.rollover = Some(renewal.rollover.clone());
        self.change(tx, before, &context)?;
        let marker = Envelope {
            session_id: self.here.session().to_owned(),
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
            log.iter().all(|row| row.session_id == self.here.session()),
            "wrong transcript"
        );
        Ok(
            transcript::renewal_pending(log.iter().map(rule_row), complete, rollover.before)
                .then(|| crate::session_context::renewal_text(self.here.session(), &rollover)),
        )
    }
}

/// A retry consults moved destinations too, before reserving a new one.
/// A destination on its way back is not absent.
pub async fn by_operation(
    stay: &SessionStay<'_>,
    source: &str,
    operation: &str,
) -> Result<Option<(String, ForkRecord)>> {
    let Some((id, stored)) = stay.moved_fork(source, operation).await? else {
        return Ok(None);
    };
    let record = Rows(stored).fork()?.context("missing fork")?;
    ensure!(
        record.source_session_id == source && record.operation == operation,
        "fork changed"
    );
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
                && delivery.session_id == self.here.session()
                && let Some(injection) = context.injection
                && injection.cmid == format!("context-{}", delivery.operation)
                && !session_rows::used(
                    db,
                    self.here.session(),
                    &injection.cmid,
                    session_rows::Use::Ever,
                )?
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

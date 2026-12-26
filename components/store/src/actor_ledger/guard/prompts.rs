//! The limit on automatic prompts. The point is paid in the commit that lets a
//! prompt leave, for its session and for its account, and is given back once if
//! the prompt certainly was not sent.
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension as _, params};

use super::{
    Balance, GuardRefused, Hold, HoldReason, Limit, WAITS, Zero, end_alarms, enforced, give_back,
    now_ms, select_with, time,
};
use crate::actor_ledger::{CoreTables, CoreTx, HomeWriter};

pub(super) const SOURCE: &str = "prompts";
/// Marks for an hour that the owner let the automatic prompts of a key go on.
const RELEASED: &str = "released";
const RELEASED_MS: i64 = 3_600_000;
/// When the last one of a key left. Apart from what it has used: a refund, a full balance
/// or a release does not change when that was.
const LEFT: &str = "left";
/// Meanwhile those of an account leave this far apart, as the prompts of Packs do.
/// Without it each session that waited would send at the same moment.
const SPACING_MS: i64 = 30_000;
const ACCOUNT: &str = "account:";
const SESSION_LIMIT: Limit = Limit {
    points: 40,
    per_hour: 12,
};
const ACCOUNT_LIMIT: Limit = Limit {
    points: 60,
    per_hour: 45,
};
const CLAUDE_LIMIT: Limit = Limit {
    points: 50,
    per_hour: 35,
};

/// The Providers with the lower limit. A copy, so that the ledger does not
/// depend on the store above it; a test keeps it equal to
/// `transcript_source::ANTHROPIC`.
pub(in crate::actor_ledger) const CLAUDE: &[&str] =
    &["claude-code", "claude-deepseek", "matrix-pi-anthropic"];

/// Whose automatic prompt it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptPayer {
    session: String,
    /// `account:PROVIDER/ACCOUNT`, unless nobody knows it.
    account: Option<String>,
}

impl PromptPayer {
    /// `actor` is the one that sends the prompt, `account` the Provider and its
    /// account.
    #[must_use]
    pub fn new(actor: String, account: Option<(String, String)>) -> Self {
        let account = account.map(|(provider, id)| format!("{ACCOUNT}{provider}/{id}"));
        Self {
            session: actor,
            account,
        }
    }

    /// Whose prompts leave one after another.
    fn last(&self) -> &str {
        self.account.as_deref().unwrap_or(&self.session)
    }

    fn keys(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.session.as_str()).chain(self.account.as_deref())
    }
}

pub(super) fn limit(key: &str) -> Limit {
    let Some(account) = key.strip_prefix(ACCOUNT) else {
        return SESSION_LIMIT;
    };
    let provider = account.split('/').next().unwrap_or(account);
    if CLAUDE.contains(&provider) {
        CLAUDE_LIMIT
    } else {
        ACCOUNT_LIMIT
    }
}

/// One prompt of the session or account `key`. Returns the generation that paid.
pub(in crate::actor_ledger) fn charge(tx: &Connection, key: &str, now: i64) -> Result<i64> {
    let balance = Balance {
        key: (key, SOURCE),
        reason: HoldReason::Prompts,
        limit: limit(key),
        until_owner: true,
    };
    balance.charge(tx, 1, now)
}

/// Points of `key` that are used at `now`, in percent of its limit.
#[cfg(test)]
pub(in crate::actor_ledger) fn percent(db: &Connection, key: &str, now: i64) -> Result<i64> {
    let limit = limit(key);
    let left = super::left(db, (key, SOURCE), limit, now)?;
    Ok((limit.points - left) * 100 / limit.points)
}

/// What holds the automatic prompts of this session until the owner releases it.
///
/// # Errors
/// When the ledger cannot be read.
pub fn prompt_holds(db: &Connection, payer: &PromptPayer) -> Result<Vec<Hold>> {
    select_with(
        db,
        "WHERE actor IN (?1,?2) AND source='prompts' AND reason='prompts' AND enforced=1
         ORDER BY id",
        params![payer.session, payer.account],
    )
}

/// Whether something holds the prompts of `from` that does not hold those of `to`.
///
/// # Errors
/// When the ledger cannot be read.
pub fn only_held_before(db: &Connection, from: &PromptPayer, to: &PromptPayer) -> Result<bool> {
    let there = prompt_holds(db, to)?;
    let known = |hold: &Hold| there.iter().any(|it| it.id == hold.id);
    Ok(!prompt_holds(db, from)?.iter().all(known))
}

/// Remember for `ms` that this happened to `key`, in the commit in which it does. It is
/// forgotten like a balance that is full by then, see [`super::forget_full`].
fn remember(tx: &Connection, key: &str, what: &str, ms: i64, now: i64) -> Result<()> {
    let now = time(tx, now)?;
    tx.prepare_cached("INSERT OR REPLACE INTO guard_balances VALUES(?,?,?,?,0)")?
        .execute(params![key, what, 12 * ms, now])?;
    Ok(())
}

/// Whether the owner let them go on, and the last one of the account just left. A time
/// that is still to come is just now.
fn spaced(db: &Connection, payer: &PromptPayer, now: i64) -> Result<bool> {
    let now = time(db, now)?;
    let within = |key: &str, source: &str, ms: i64| -> Result<bool> {
        let at: Option<i64> = db
            .prepare_cached("SELECT at_ms FROM guard_balances WHERE actor=? AND source=?")?
            .query_row([key, source], |row| row.get(0))
            .optional()?;
        Ok(at.is_some_and(|at| now.saturating_sub(at) < ms))
    };
    let mut recent = false;
    for key in payer.keys() {
        recent |= within(key, RELEASED, RELEASED_MS)?;
    }
    Ok(recent && within(payer.last(), LEFT, SPACING_MS)?)
}

impl HomeWriter {
    /// The owner of the session lets its automatic prompts go on. Those of `ids` that
    /// do not hold it, or are gone, are left alone. Whatever is released, the prompts
    /// of the whole account leave one after another for the next hour.
    /// Nothing but a command of the owner may call this.
    ///
    /// # Errors
    /// When the ledger cannot be written.
    pub fn release_prompts(&mut self, payer: &PromptPayer, ids: &[i64]) -> Result<usize> {
        let tx = self.immediate()?;
        let now = now_ms();
        let mut held = prompt_holds(&tx, payer)?;
        held.retain(|hold| ids.contains(&hold.id));
        for hold in &held {
            tx.execute("DELETE FROM guard_holds WHERE id=?", [hold.id])?;
            tx.execute(
                "DELETE FROM guard_balances WHERE actor=? AND source=?",
                [&hold.actor, SOURCE],
            )?;
            end_alarms(&tx, hold.id, now)?;
        }
        if !held.is_empty() {
            for key in payer.keys() {
                remember(&tx, key, RELEASED, RELEASED_MS, now)?;
            }
        }
        tx.commit()?;
        self.work_queued = true;
        Ok(held.len())
    }
}

/// Whether the automatic prompts of this session or account wait: for the owner, or
/// after a release for the one before.
///
/// # Errors
/// When the ledger cannot be read.
pub fn prompts_held(db: &Connection, payer: &PromptPayer) -> Result<bool> {
    let mut query = db.prepare_cached(&format!(
        "SELECT EXISTS(SELECT 1 FROM guard_holds g
         WHERE g.actor=?2 AND g.source='{SOURCE}' AND g.reason='prompts' AND {WAITS})"
    ))?;
    let now = now_ms();
    for key in payer.keys() {
        if query.query_row(params![now, key], |row| row.get(0))? {
            return Ok(true);
        }
    }
    spaced(db, payer, now)
}

impl<D: CoreTables> CoreTx<'_, D> {
    /// Pay for an automatic prompt that leaves in this commit as `effect`.
    ///
    /// # Errors
    /// [`GuardRefused`] if they wait. The commit must not go on then.
    pub fn pay_prompt(&self, effect: &str, payer: &PromptPayer) -> Result<()> {
        if prompts_held(self, payer)? {
            return Err(GuardRefused.into());
        }
        let now = now_ms();
        remember(self, payer.last(), LEFT, SPACING_MS, now)?;
        let session = charge(self, &payer.session, now)?;
        let account = payer.account.as_deref();
        let of_account = account.map(|key| charge(self, key, now)).transpose()?;
        self.prepare_cached("INSERT INTO guard_prompts VALUES(?,?,?,?,?)")?
            .execute(params![effect, payer.session, account, session, of_account])?;
        Ok(())
    }

    /// Prompts that the owner has not released come to this session with a change of the
    /// agent, so they wait here too.
    ///
    /// # Errors
    /// When the ledger cannot be written.
    pub fn keep_prompts_held(&self, payer: &PromptPayer) -> Result<()> {
        // Not that of the account: it can end without this one.
        let own = |hold: &Hold| hold.actor == payer.session;
        if prompt_holds(self, payer)?.iter().any(own) {
            return Ok(());
        }
        let zero = Zero {
            reason: HoldReason::Prompts,
            points: 0,
            until_ms: None,
            enforced: enforced(self)?,
        };
        super::hold(self, (&payer.session, SOURCE), zero, time(self, now_ms())?)
    }

    /// The prompt came to its end. If it is `free`, whoever paid gets the point back,
    /// once: it was refused before anything was asked of a Machine.
    ///
    /// # Errors
    /// When the ledger cannot be written.
    pub fn prompt_ended(&self, effect: &str, free: bool) -> Result<()> {
        let paid = self
            .prepare_cached(
                "DELETE FROM guard_prompts WHERE effect=?
                 RETURNING session,session_generation,account,account_generation",
            )?
            .query_row([effect], |row| {
                let session: (String, i64) = (row.get(0)?, row.get(1)?);
                let account: (Option<String>, Option<i64>) = (row.get(2)?, row.get(3)?);
                Ok([Some(session), account.0.zip(account.1)])
            })
            .optional()?;
        for (key, generation) in paid.into_iter().filter(|_| free).flatten().flatten() {
            give_back(self, (&key, SOURCE), generation)?;
        }
        Ok(())
    }
}

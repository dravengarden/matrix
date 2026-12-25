//! The limit on automatic prompts. The point is paid in the commit that lets a
//! prompt leave, for its session and for its account, and is given back once if
//! the prompt certainly was not sent.
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension as _, params};

use super::{Balance, GuardRefused, Hold, HoldReason, Limit, WAITS, now_ms, take};
use crate::actor_ledger::{CoreTables, CoreTx};

pub(super) const SOURCE: &str = "prompts";
/// Marks for an hour that the owner let the automatic prompts of a key go on.
const RELEASED: &str = "released";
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

/// One prompt of the session or account `key`.
pub(in crate::actor_ledger) fn charge(tx: &Connection, key: &str, now: i64) -> Result<()> {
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
    let mut holds = super::holds(db)?;
    holds.retain(|hold| {
        hold.enforced
            && hold.reason == HoldReason::Prompts
            && payer.keys().any(|key| key == hold.actor)
    });
    Ok(holds)
}

/// Remember a release, in its own commit. A full balance takes an hour to be
/// forgotten, and so does this.
pub(super) fn released(tx: &Connection, key: &str, now: i64) -> Result<()> {
    tx.prepare_cached("INSERT OR REPLACE INTO guard_balances VALUES(?,?,?,?)")?
        .execute(params![key, RELEASED, 12 * super::POINT, now])?;
    Ok(())
}

/// Whether the owner let them go on, and the last one of the account just left.
fn spaced(db: &Connection, payer: &PromptPayer, now: i64) -> Result<bool> {
    let at = |key: &str, source: &str| -> Result<Option<i64>> {
        Ok(db
            .prepare_cached("SELECT at_ms FROM guard_balances WHERE actor=? AND source=?")?
            .query_row([key, source], |row| row.get(0))
            .optional()?)
    };
    let within =
        |at: Option<i64>, ms: i64| at.is_some_and(|at| now.abs_diff(at) < ms.unsigned_abs());
    let mut recent = false;
    for key in payer.keys() {
        recent |= within(at(key, RELEASED)?, 3_600_000);
    }
    let last = payer.account.as_deref().unwrap_or(&payer.session);
    Ok(recent && within(at(last, SOURCE)?, SPACING_MS))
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
        self.prepare_cached("INSERT INTO guard_prompts VALUES(?,?,?)")?
            .execute(params![effect, payer.session, payer.account])?;
        for key in payer.keys() {
            charge(self, key, now)?;
        }
        Ok(())
    }

    /// The prompt came to its end. If it is `free`, whoever paid gets the point
    /// back, once: it was certainly not sent, and no worker was asked to start.
    ///
    /// # Errors
    /// When the ledger cannot be written.
    pub fn prompt_ended(&self, effect: &str, free: bool) -> Result<()> {
        let payer = self
            .prepare_cached("DELETE FROM guard_prompts WHERE effect=? RETURNING session,account")?
            .query_row([effect], |row| {
                Ok(PromptPayer {
                    session: row.get(0)?,
                    account: row.get(1)?,
                })
            })
            .optional()?;
        for key in payer.iter().filter(|_| free).flat_map(PromptPayer::keys) {
            take(self, (key, SOURCE), limit(key), -1, now_ms())?;
        }
        Ok(())
    }
}

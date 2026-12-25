//! The limit on automatic prompts. The point is paid in the commit that lets a
//! prompt leave, for its session and for its account, and is given back once if
//! the prompt certainly was not sent.
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension as _, params};

use super::{Balance, GuardRefused, HoldReason, Limit, WAITS, now_ms, take};
use crate::actor_ledger::{CoreTables, CoreTx};

const SOURCE: &str = "prompts";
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

/// Whether the automatic prompts of this session or account wait.
///
/// # Errors
/// When the ledger cannot be read.
pub fn prompts_held(db: &Connection, payer: &PromptPayer) -> Result<bool> {
    let mut query = db.prepare_cached(&format!(
        "SELECT EXISTS(SELECT 1 FROM guard_holds g
         WHERE g.actor=?2 AND g.source='{SOURCE}' AND g.reason='prompts' AND {WAITS})"
    ))?;
    for key in payer.keys() {
        if query.query_row(params![now_ms(), key], |row| row.get(0))? {
            return Ok(true);
        }
    }
    Ok(false)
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

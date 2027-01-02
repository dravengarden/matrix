//! Trusted native extensions can maintain their own tables, but cannot end
//! our transaction or change journal-owned rows. No external work in callbacks.
use crate::Journal;
use actor_contract::{CommandAnswer, Commit, Input, Turn};
use anyhow::{Result, ensure};
use rusqlite::{
    Connection, Transaction,
    hooks::{AuthAction, AuthContext, Authorization},
};
use std::panic::Location;
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};
use std::time::Duration;

const IDLE: u8 = 0;
const READ: u8 = 1;
const WRITE: u8 = 2;
const FAILED: u8 = 3;

// A callback may capture another handle. Reject same-thread re-entry
// before either mutex, even if the callback ignores the refusal.
thread_local! {
    static CALLBACK: std::cell::Cell<u8> = const { std::cell::Cell::new(IDLE) };
}

struct Callback;

impl Drop for Callback {
    fn drop(&mut self) {
        CALLBACK.set(IDLE);
    }
}

pub(crate) fn reentered() -> bool {
    if CALLBACK.get() == IDLE {
        return false;
    }
    CALLBACK.set(FAILED);
    true
}

#[derive(Clone, Default)]
pub(crate) struct Access(Arc<AtomicU8>);

impl Access {
    pub(crate) fn install(db: &mut Connection) -> Result<Self> {
        let guard = Self::default();
        let mode = guard.clone();
        db.set_prepared_statement_cache_capacity(0);
        db.authorizer(Some(move |ctx: AuthContext<'_>| {
            use AuthAction::*;
            let access = mode.0.load(Ordering::Relaxed);
            let allowed = match ctx.action {
                Read { .. } | Select | Function { .. } | Recursive => true,
                CreateTable { .. } | CreateIndex { .. } | Reindex { .. } => access == WRITE,
                Insert { table_name } | Update { table_name, .. } | Delete { table_name } => {
                    access == WRITE
                        && !crate::erase::OWN
                            .iter()
                            .any(|name| table_name.eq_ignore_ascii_case(name))
                }
                _ => false,
            };
            if access == IDLE || allowed {
                Authorization::Allow
            } else {
                mode.0.store(FAILED, Ordering::Relaxed);
                Authorization::Deny
            }
        }))?;
        Ok(guard)
    }

    pub(crate) fn extension<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        self.run(WRITE, f)
    }

    fn run<T>(&self, access: u8, f: impl FnOnce() -> Result<T>) -> Result<T> {
        ensure!(!reentered(), "nested journal callback");
        let _callback = Callback;
        CALLBACK.set(access);
        self.0.store(access, Ordering::Relaxed);
        let result = f();
        ensure!(
            self.0.swap(IDLE, Ordering::Relaxed) != FAILED && CALLBACK.get() != FAILED,
            "invalid transaction operation"
        );
        result
    }
}

impl Journal {
    /// A snapshot for bounded native queries. Do not re-enter the journal.
    #[track_caller]
    pub fn read_with<T>(&self, read: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        self.look(Location::caller(), |tx, guard| guard.run(READ, || read(tx)))
    }

    /// Install or update private tables without consuming a turn.
    #[track_caller]
    pub fn write_with<T>(&self, write: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        self.turn(Location::caller(), |db| {
            let guard = db.access.clone();
            db.transact(true, |tx| guard.run(WRITE, || write(tx)))
        })
    }

    /// Like write_with, but overwrite freed SQLite content during this write.
    /// Keep both pragma changes under the lock and outside the extension callback.
    #[track_caller]
    pub fn secure_write_with<T>(
        &self,
        write: impl FnOnce(&Transaction<'_>) -> Result<T>,
    ) -> Result<T> {
        let result = self.turn(Location::caller(), |db| {
            let guard = db.access.clone();
            let previous = match db
                .db
                .pragma_query_value(None, "secure_delete", |row| row.get::<_, i64>(0))?
            {
                0 => "OFF",
                1 => "ON",
                2 => "FAST",
                _ => anyhow::bail!("unknown secure_delete mode"),
            };
            db.db.pragma_update(None, "secure_delete", true)?;
            let result = db.transact(true, |tx| guard.run(WRITE, || write(tx)));
            db.db.pragma_update(None, "secure_delete", previous)?;
            result
        });
        // The next round of upkeep cuts the log, which holds the old pages.
        self.0.upkeep.cut(Duration::ZERO);
        result
    }

    /// The callback must propagate every error. Only fresh turns invoke it.
    #[track_caller]
    pub fn commit_with(
        &mut self,
        turn: Turn,
        apply: impl FnOnce(&Transaction<'_>) -> Result<()>,
    ) -> Result<Commit> {
        self.apply(turn, None, &[], apply)
    }

    /// Retain a newly admitted input and all its outputs in one commit.
    /// The caller returns a refusal to its source without accepting it.
    #[track_caller]
    pub fn command_with(
        &mut self,
        turn: Turn,
        input: &Input,
        apply: impl FnOnce(&Transaction<'_>) -> Result<()>,
    ) -> Result<Commit> {
        ensure!(
            matches!(turn.proposal.answer, Some(CommandAnswer::Accepted(_))),
            "explicit acceptance required"
        );
        self.apply(turn, Some(crate::encode(input)?), &[], apply)
    }

    /// Admit an effect and a state-only command on a second actor together.
    /// Neither actor can advance on a stale peer or a failed extension write.
    #[track_caller]
    pub fn command_pair_with(
        &mut self,
        first: (Turn, &Input),
        second: (Turn, &Input),
        apply: impl FnOnce(&Transaction<'_>) -> Result<()>,
    ) -> Result<Commit> {
        let (one, a) = first;
        let (two, b) = second;
        let p = &two.proposal;
        ensure!(
            one.actor != two.actor
                && p.effects.is_empty()
                && p.messages.is_empty()
                && p.timers.is_empty()
                && matches!(p.answer, Some(CommandAnswer::Accepted(_)))
                && matches!(one.proposal.answer, Some(CommandAnswer::Accepted(_))),
            "invalid command pair"
        );
        let (x, y) = (crate::encode(&one)?, crate::encode(&two)?);
        let (a, b) = (crate::encode(a)?, crate::encode(b)?);
        self.turn(Location::caller(), |db| {
            let guard = db.access.clone();
            db.write(|tx| {
                let status = crate::turns::record(tx, &one, &x, Some(&a), &[])?;
                ensure!(status == Commit::Committed, "first command changed");
                ensure!(
                    crate::turns::record(tx, &two, &y, Some(&b), &[])? == Commit::Committed,
                    "second command changed"
                );
                guard.run(WRITE, || apply(tx))?;
                Ok(status)
            })
        })
    }

    /// Consume a held input without evaluating it. Record the caller's
    /// review and any matching extension position in the same transaction.
    #[track_caller]
    pub fn dismiss_with(
        &self,
        actor: &str,
        input_id: &str,
        apply: impl FnOnce(&Transaction<'_>) -> Result<()>,
    ) -> Result<()> {
        self.turn(Location::caller(), |db| {
            let guard = db.access.clone();
            db.write(|tx| {
                crate::hold::dismiss(tx, actor, input_id)?;
                guard.run(WRITE, || apply(tx))
            })
        })
    }

    /// Bind effects to earlier items when the current input advances a queue.
    #[track_caller]
    pub fn commit_for(
        &mut self,
        turn: Turn,
        bindings: &[(&str, &str)],
        apply: impl FnOnce(&Transaction<'_>) -> Result<()>,
    ) -> Result<Commit> {
        self.apply(turn, None, bindings, apply)
    }

    #[track_caller]
    fn apply(
        &mut self,
        turn: Turn,
        input: Option<Vec<u8>>,
        bindings: &[(&str, &str)],
        apply: impl FnOnce(&Transaction<'_>) -> Result<()>,
    ) -> Result<Commit> {
        ensure!(
            !matches!(turn.proposal.answer, Some(CommandAnswer::NotAccepted(_)))
                || (turn.proposal.effects.is_empty()
                    && turn.proposal.messages.is_empty()
                    && turn.proposal.timers.is_empty()),
            "refused input"
        );
        let bytes = crate::encode(&turn)?;
        self.turn(Location::caller(), |db| {
            let guard = db.access.clone();
            db.write(|tx| {
                let decision = crate::turns::record(tx, &turn, &bytes, input.as_deref(), bindings)?;
                if decision == Commit::Committed {
                    guard.run(WRITE, || apply(tx))?;
                }
                Ok(decision)
            })
        })
    }
}

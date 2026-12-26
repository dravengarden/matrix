//! Rows that Rust Core keeps in the ledger, such as a transcript. They
//! commit together with a message to an actor, or with the actor's own
//! transition, so neither can exist without the other (req-ab5311).
use std::{
    cell::{Cell, RefCell},
    marker::PhantomData,
    ops::Deref,
};

use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};

use super::{
    HomeWriter, LocalCas, ObjectRef,
    guard::{self, Came, GuardRefused, Lane, Source},
    history,
    ledger::now_ms,
};

/// Actors that stand for Core as a sender. No Pack ever runs as one.
pub(super) const SENDER: &str = "matrix.core/";
/// The sender an actor sees for a message from Core.
const FROM: &str = "matrix.core";

/// Names only the host uses. No Pack can run under one.
const RESERVED: &str = "matrix.";

pub fn is_reserved(actor: &str) -> bool {
    actor.starts_with(RESERVED)
}

pub(super) fn is_core(actor: &str) -> bool {
    actor.starts_with(SENDER)
}

/// The actor that stands for Core in one component and scope. The length
/// keeps two pairs apart whatever characters they contain.
fn sender_for(component: &str, owner_scope: &str) -> String {
    format!("{SENDER}{}/{component}/{owner_scope}", component.len())
}

/// How a receiving actor sees `sender`.
pub(super) fn shown(sender: String) -> String {
    if is_core(&sender) {
        FROM.into()
    } else {
        sender
    }
}

/// The tables of one part of Core. Implement this on an empty type.
pub trait CoreTables: 'static {
    /// Lowercase letters, digits and `_`. Every table, index and trigger is
    /// named `core_<NAME>_*`.
    const NAME: &'static str;
    /// Each step runs once per ledger, in order. Never edit or remove a
    /// released step. An earlier release opens a ledger with later steps, so
    /// a step may only add.
    const STEPS: &'static [&'static str];
}

/// Input for an actor.
pub struct CoreMessage<'a> {
    pub owner_scope: &'a str,
    /// The Pack component that runs the recipient if it does not exist yet.
    pub component: &'a str,
    pub recipient: &'a str,
    /// JSON.
    pub payload: &'a [u8],
}

/// What became of a message from Core. The rows can commit in every case.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub enum CoreSent {
    Queued,
    /// The recipient is deleted.
    Deleted,
    /// The recipient takes no more from Core now, and nothing was queued. The
    /// caller still owes the message.
    Held,
}

/// An open transaction for the tables of `D`. It derefs to the connection:
/// read anything, but write only `core_<NAME>_*`. Nothing is durable until
/// the whole commit returns.
pub struct CoreTx<'a, D> {
    db: &'a Connection,
    cas: &'a LocalCas,
    /// Pinned until the commit, or a collector could take the bytes first.
    pins: &'a RefCell<Vec<ObjectRef>>,
    sent: &'a Cell<bool>,
    tables: PhantomData<D>,
}

impl<D> Deref for CoreTx<'_, D> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.db
    }
}

impl<'a, D: CoreTables> CoreTx<'a, D> {
    /// The same transaction for the tables of another domain.
    pub(crate) const fn of<E: CoreTables>(&self) -> CoreTx<'a, E> {
        CoreTx {
            db: self.db,
            cas: self.cas,
            pins: self.pins,
            sent: self.sent,
            tables: PhantomData,
        }
    }

    /// To read an Object that a row refers to.
    pub(crate) const fn cas(&self) -> &'a LocalCas {
        self.cas
    }

    /// Keep `object` for as long as `holder` refers to it. `holder` names a
    /// row in the domain's own tables.
    pub fn hold(&self, holder: &str, object: ObjectRef) -> Result<()> {
        ensure!(!holder.is_empty(), "missing holder");
        self.cas.check_home(&object)?;
        let held: bool = self
            .db
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM core_objects WHERE domain=? AND holder=? AND digest=?)",
            )?
            .query_row([D::NAME, holder, object.digest()], |row| row.get(0))?;
        if !held {
            history::refer(self.db, object.digest())?;
            self.db
                .prepare_cached("INSERT INTO core_objects VALUES(?,?,?)")?
                .execute([D::NAME, holder, object.digest()])?;
        }
        self.pins.borrow_mut().push(object);
        Ok(())
    }

    /// `hold` for an Object that the caller has staged and still pins, when only
    /// its digest could be sent here.
    ///
    /// # Errors
    /// When there is no such Object.
    pub fn hold_staged(&self, holder: &str, digest: &str) -> Result<()> {
        self.hold(holder, self.cas.pin(digest)?)
    }

    /// Drop every Object `holder` keeps. The bytes stay for the grace period.
    pub fn release(&self, holder: &str) -> Result<()> {
        Self::release_in(self.db, holder)
    }

    /// Also used in a shared return transaction, before it clears the domain.
    pub(crate) fn release_in(db: &Connection, holder: &str) -> Result<()> {
        let digests: Vec<String> = db
            .prepare_cached(
                "DELETE FROM core_objects WHERE domain=? AND holder=? RETURNING digest",
            )?
            .query_map([D::NAME, holder], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        for digest in digests {
            history::unrefer(db, &digest)?;
        }
        Ok(())
    }

    /// Queue a message in this commit. The recipient gets it as an ordinary
    /// `matrix.message` turn from `matrix.core`.
    pub fn send(&self, message: &CoreMessage<'_>) -> Result<CoreSent> {
        let CoreMessage {
            owner_scope,
            component,
            recipient,
            payload,
        } = *message;
        ensure!(
            ![owner_scope, component, recipient].contains(&"") && !is_reserved(recipient),
            "invalid message"
        );
        let deleted: bool = self
            .db
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM deleted WHERE actor=?)")?
            .query_row([recipient], |row| row.get(0))?;
        if deleted {
            return Ok(CoreSent::Deleted);
        }
        let scope: Option<String> = self
            .db
            .prepare_cached("SELECT owner_scope FROM actors WHERE actor=?")?
            .query_row([recipient], |row| row.get(0))
            .optional()?;
        ensure!(
            scope.is_none_or(|scope| scope == owner_scope),
            "recipient belongs to another scope"
        );
        let lane = Lane {
            actor: recipient.into(),
            source: Source::Core,
        };
        let now = now_ms();
        match guard::admit(self.db, &lane, Came::Direct, now) {
            Err(error) if error.is::<GuardRefused>() => return Ok(CoreSent::Held),
            admitted => admitted?,
        }
        guard::pay(self.db, &lane, guard::cost(payload), now)?;
        // The queue takes scope and component from the sender's own actor,
        // which also lets an earlier release deliver this entry.
        let sender = sender_for(component, owner_scope);
        let foreign: bool = self
            .db
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM actors LEFT JOIN actor_components USING(actor)
                 WHERE actor=? AND (owner_scope<>? OR component IS NOT ?))",
            )?
            .query_row([&sender, owner_scope, component], |row| row.get(0))?;
        ensure!(
            !foreign,
            "Core sender belongs to another scope or component"
        );
        let revision: i64 = self
            .db
            .prepare_cached(
                "INSERT INTO actors VALUES(?,?,1,CAST('{\"state\":null}' AS BLOB))
                 ON CONFLICT(actor) DO UPDATE SET revision=revision+1 RETURNING revision",
            )?
            .query_row([&sender, owner_scope], |row| row.get(0))?;
        self.db
            .prepare_cached("INSERT OR IGNORE INTO actor_components VALUES(?,?)")?
            .execute([&sender, component])?;
        let receipt: i64 = self
            .db
            .prepare_cached(
                "INSERT INTO log(actor,revision,state) VALUES(?,?,x'') RETURNING receipt",
            )?
            .query_row(params![sender, revision], |row| row.get(0))?;
        self.db
            .prepare_cached("INSERT INTO messages VALUES(?,?,?)")?
            .execute(params![receipt, recipient, payload])?;
        self.sent.set(true);
        Ok(CoreSent::Queued)
    }
}

impl HomeWriter {
    pub(crate) fn validate_core_domain<D: CoreTables>() -> Result<()> {
        ensure!(
            !D::NAME.is_empty()
                && D::NAME
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_'),
            "invalid Core domain"
        );
        Ok(())
    }

    /// Create or extend the tables of `D`. Call at each start, before use.
    pub fn install_core<D: CoreTables>(&mut self) -> Result<()> {
        Self::validate_core_domain::<D>()?;
        let tx = self.immediate()?;
        let done: usize = tx
            .query_row(
                "SELECT steps FROM core_domains WHERE name=?",
                [D::NAME],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(0);
        // A ledger that a later release extended stays as it is.
        let steps = D::STEPS.get(done..).unwrap_or_default();
        if !steps.is_empty() {
            let others = || -> Result<i64> {
                Ok(tx.query_row(
                    "SELECT count(*) FROM sqlite_schema WHERE substr(tbl_name,1,length(?1))<>?1
                     OR (substr(name,1,length(?1))<>?1 AND name NOT LIKE 'sqlite_autoindex%')",
                    [format!("core_{}_", D::NAME)],
                    |row| row.get(0),
                )?)
            };
            let before = others()?;
            for step in steps {
                tx.execute_batch(step)?;
            }
            ensure!(others()? == before, "Core step leaves its own tables");
            tx.execute(
                "INSERT INTO core_domains VALUES(?1,?2)
                 ON CONFLICT(name) DO UPDATE SET steps=?2",
                params![D::NAME, D::STEPS.len()],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Write Core rows, and any messages, in one commit. Inside `atomically`
    /// or a transition's own commit they join it.
    pub fn core<D: CoreTables, T>(
        &mut self,
        write: impl FnOnce(&CoreTx<'_, D>) -> Result<T>,
    ) -> Result<T> {
        let (pins, sent) = (RefCell::default(), Cell::new(false));
        let cas = self.cas().clone();
        let tx = self.immediate()?;
        let written = write(&CoreTx {
            db: &tx,
            cas: &cas,
            pins: &pins,
            sent: &sent,
            tables: PhantomData,
        })?;
        tx.commit()?;
        self.keep(pins.into_inner());
        self.work_queued |= sent.get();
        Ok(written)
    }
}

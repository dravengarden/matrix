//! A reserved session ID and a creation key cannot be used separately. The
//! reservation outlives the plan, actor operation retention and a return.
use std::path::PathBuf;

use anyhow::{Context as _, Result, ensure};
use rusqlite::{OptionalExtension as _, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Ledger, Mark, Owner, Plan, Store, ask, sql};
use crate::{
    actor_ledger::{CoreTables, WriteClass},
    digest::hex_sha256,
    ledger_format::{self, SESSION_BIRTHS},
};

pub(in crate::store) struct Keys;

impl CoreTables for Keys {
    const NAME: &'static str = "birth";
    const STEPS: &'static [&'static str] = &[
        "CREATE TABLE core_birth_keys(
            operation TEXT PRIMARY KEY,
            session_id TEXT NOT NULL UNIQUE,
            request TEXT NOT NULL,
            decision TEXT,
            committed INTEGER NOT NULL CHECK(committed IN (0,1))
        ) STRICT;",
        "CREATE TABLE core_birth_receipts(
            key TEXT PRIMARY KEY CHECK(key GLOB 'session-create:*'),
            value TEXT NOT NULL CHECK(json_valid(value)), revision INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL
        ) STRICT;
        CREATE TABLE core_birth_moved(singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            generation TEXT NOT NULL DEFAULT '', at_ms INTEGER NOT NULL) STRICT;
        CREATE TABLE core_birth_prepared(singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            generation TEXT NOT NULL) STRICT;
        CREATE TABLE core_birth_returned(singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            generation TEXT NOT NULL) STRICT;
        CREATE TRIGGER core_birth_note_return AFTER DELETE ON core_birth_moved
        BEGIN INSERT OR REPLACE INTO core_birth_returned VALUES(1,OLD.generation); END;",
    ];
}

/// Record generation one in the same transaction that installs the queue.
/// This evidence stays even after the session is no longer present.
///
/// # Errors
/// A previously consumed or different reservation aborts the whole turn.
pub fn seal(tx: &crate::session_rows::Tx<'_>, session: &str, digest: &str) -> Result<()> {
    let changed = tx.of::<Keys>().execute(
        "UPDATE core_birth_keys SET committed=1
         WHERE session_id=? AND decision=? AND committed=0",
        [session, digest],
    )?;
    ensure!(changed == 1, "birth reservation unavailable");
    Ok(())
}

/// A keyed plan is deliberately unreadable as an ordinary plan by older readers.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Keyed {
    operation: String,
    facts: Value,
    plan: Plan,
}

impl Keyed {
    fn digest(&self) -> Result<String> {
        Ok(hex_sha256(&serde_json::to_vec(self)?))
    }
}

pub(super) fn decode(raw: &str) -> serde_json::Result<Plan> {
    serde_json::from_str(raw).or_else(|_| serde_json::from_str::<Keyed>(raw).map(|v| v.plan))
}

#[derive(Debug)]
pub enum Claim {
    /// Only this result permits registration. The session is already fenced.
    Register(Box<Plan>),
    /// A caller is registering it or startup must finish it.
    Open,
    /// It was committed, possibly returned. Never requeue its first prompt.
    Existing,
}

pub struct Writer {
    ledger: Ledger,
    floor: PathBuf,
    writes: &'static [u32],
}

impl Writer {
    #[must_use]
    pub fn new(ledger: Ledger, gate: &crate::session_rows::Gate) -> Self {
        Self {
            ledger,
            floor: gate.floor.clone(),
            writes: ledger_format::WRITES,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn for_test(ledger: Ledger, floor: PathBuf) -> Self {
        Self {
            ledger,
            floor,
            writes: &[SESSION_BIRTHS],
        }
    }

    async fn reserve(&self, session: &str, operation: &str, request: &str) -> Result<bool> {
        let (writes, floor) = (self.writes, self.floor.clone());
        ensure!(
            writes.contains(&SESSION_BIRTHS),
            "this release does not write birth keys"
        );
        ensure!(
            ledger_format::reader_floor(&floor) >= SESSION_BIRTHS,
            "rollback_release_unverified"
        );
        let ledger = self.ledger.clone();
        tokio::task::spawn_blocking(move || ledger.install_core::<Keys>()).await??;
        let (op, id, digest) = (operation.to_owned(), session.to_owned(), request.to_owned());
        self.ledger
            .core::<Keys, _>(WriteClass::Control, move |tx| {
                ledger_format::mark_as(tx, &floor, SESSION_BIRTHS, writes)?;
                let old: Option<(String, String, bool)> = tx
                    .query_row(
                        "SELECT session_id,request,committed FROM core_birth_keys WHERE operation=?",
                        [&op],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .optional()?;
                if let Some((reserved, request, committed)) = old {
                    ensure!(
                        reserved == id && request == digest,
                        "creation key already bound"
                    );
                    return Ok(committed);
                }
                let changed = tx.execute(
                    "INSERT INTO core_birth_keys SELECT ?,?,?,NULL,0 WHERE NOT EXISTS
                 (SELECT 1 FROM core_session_owners WHERE session_id=?)",
                    params![op, id, digest, id],
                )?;
                ensure!(changed == 1, "the ledger already knows this session");
                Ok(false)
            })
            .await
    }

    /// Bind only the caller's stable inputs. Resolve installation-specific
    /// defaults lazily and pin them separately before registration.
    /// Claim before account-aware registration. A concurrent loser may also
    /// see a uniqueness error from save_birth. It must retry with the same key.
    ///
    /// # Errors
    /// Refuses a different ID or request, an unsupported provider and ambiguous ownership.
    pub async fn claim(
        &self,
        store: &Store,
        session: &str,
        provider: &str,
        operation: &str,
        request: Value,
        resolve: impl FnOnce() -> Result<(Value, Plan)>,
    ) -> Result<Claim> {
        ensure!(provider == "codex", "only Codex may begin at an actor");
        ensure!(
            !session.trim().is_empty() && !operation.trim().is_empty(),
            "missing creation identity"
        );
        let db = store.marks_in()?;
        let operation = hex_sha256(operation.as_bytes());
        let request = hex_sha256(&serde_json::to_vec(&request)?);
        let committed = self.reserve(session, &operation, &request).await?;
        #[cfg(any(test, feature = "test-support"))]
        super::faults::hit("after the birth key")?;
        let (owner, generation) = ask(&self.ledger, session).await?;
        let mark = store.session_marks().await?.remove(session);
        let registered: bool =
            sql::query_scalar("SELECT EXISTS(SELECT 1 FROM sessions WHERE id=$1)")
                .bind(session)
                .fetch_one(&db.pool)
                .await?;
        ensure!(!committed || generation > 0, "birth already consumed");
        if generation > 0 {
            ensure!(committed, "birth has no matching actor commit");
            ensure!(registered, "the main Store lacks the registered session");
            return match (owner, mark) {
                (Owner::Actor(n), Some(Mark::Moved { generation: m })) if n == m => {
                    Ok(Claim::Existing)
                }
                (Owner::Hub, None) => Ok(Claim::Existing),
                _ => Ok(Claim::Open),
            };
        }
        if mark.as_ref().is_some_and(Mark::is_being_created) {
            let stored: Keyed = serde_json::from_str(&store.birth_text(session).await?)?;
            ensure!(stored.operation == operation, "another plan is held");
            return Ok(Claim::Open);
        }
        ensure!(!registered && mark.is_none(), "unproven birth ownership");
        // Only the Store winner can pin the resolved plan. Until then there
        // is no registration and startup can discard the unregistered hold.
        let (facts, plan) = resolve()?;
        let keyed = Keyed {
            operation,
            facts,
            plan,
        };
        let decision = keyed.digest()?;
        store
            .save_birth(session, serde_json::to_string(&keyed)?)
            .await?;
        #[cfg(any(test, feature = "test-support"))]
        super::faults::hit("before pinning the birth plan")?;
        let id = session.to_owned();
        self.ledger
            .core::<Keys, _>(WriteClass::Control, move |tx| {
                let changed = tx.execute(
                    "UPDATE core_birth_keys SET decision=?
                 WHERE session_id=? AND request=? AND committed=0",
                    params![decision, id, request],
                )?;
                ensure!(changed == 1, "birth reservation unavailable");
                Ok(())
            })
            .await?;
        Ok(Claim::Register(Box::new(keyed.plan)))
    }
}

impl Store {
    async fn birth_text(&self, session: &str) -> Result<String> {
        Ok(
            sql::query_scalar("SELECT plan FROM session_births WHERE session_id=$1")
                .bind(session)
                .fetch_one(&self.marks_in()?.pool)
                .await?,
        )
    }

    /// Recheck the receipt even on startup. Only the original plan or its
    /// interrupted form may reach the actor.
    ///
    /// # Errors
    /// A missing key or a different plan leaves the session held.
    pub async fn birth_facts(
        &self,
        ledger: &Ledger,
        session: &str,
        plan: &Plan,
    ) -> Result<Option<(Value, String)>> {
        let raw = self.birth_text(session).await?;
        if serde_json::from_str::<Plan>(&raw).is_ok() {
            return Ok(None);
        }
        let keyed: Keyed = serde_json::from_str(&raw)?;
        let digest = keyed.digest()?;
        let (id, ledger, request) = (session.to_owned(), ledger.clone(), digest.clone());
        let op = keyed.operation;
        tokio::task::spawn_blocking(move || {
            ledger.read(|db| {
                let found: bool = db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM core_birth_keys
                     WHERE operation=? AND session_id=? AND decision=?
                       AND committed=EXISTS(SELECT 1 FROM core_session_owners
                           WHERE session_id=core_birth_keys.session_id))",
                    params![op, id, request],
                    |row| row.get(0),
                )?;
                ensure!(found, "birth key mismatch");
                Ok(())
            })
        })
        .await?
        .context("read the birth key")?;
        let supplied = serde_json::to_value(plan)?;
        ensure!(
            supplied == serde_json::to_value(&keyed.plan)?
                || supplied == serde_json::to_value(keyed.plan.interrupted())?,
            "birth plan mismatch"
        );
        Ok(Some((keyed.facts, digest)))
    }
}

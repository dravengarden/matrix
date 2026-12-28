//! What a person does with a session as a whole. No Pack takes part, so the
//! receipt and the change are one write of this service.
use super::*;
use rusqlite::{OptionalExtension, Transaction};

/// What the service offers a person for every session.
#[derive(Clone, Default)]
pub(crate) struct Offers {
    pub info: bool,
    pub rename: bool,
    pub trash: bool,
    /// The commands a worker names.
    pub commands: bool,
    /// Machines which can search file names.
    pub files: std::collections::BTreeSet<String>,
}

pub(crate) struct Place {
    pub machine: String,
    pub root: String,
}

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_trash(session TEXT PRIMARY KEY,since INTEGER NOT NULL) STRICT;",
    )?;
    Ok(())
}

pub(super) fn trashed(tx: &Transaction<'_>, session: &str) -> Result<Option<u64>> {
    Ok(tx
        .query_row(
            "SELECT since FROM service_trash WHERE session=?",
            [session],
            |r| r.get(0),
        )
        .optional()?)
}

/// Joiners inside a word or an emoji stay allowed.
fn readable(title: &str) -> bool {
    let hidden = |c| matches!(c, '\u{200b}'..='\u{200f}' | '\u{2060}'..='\u{2064}' | '\u{feff}');
    !title.contains(|c| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        && !title.chars().all(|c| hidden(c) || c.is_whitespace())
}

/// Nothing new goes to the worker of such a session.
pub(super) fn resting(tx: &Transaction<'_>, session: &str) -> Result<bool> {
    Ok(trashed(tx, session)?.is_some() || machine::pending_review(tx, session)?.is_some())
}

impl Joined {
    pub(crate) fn with_offers(mut self, offers: Offers) -> Self {
        self.offers = offers;
        self
    }

    /// The same operation with the same content changes nothing again.
    pub(super) fn store_once(
        &self,
        caller: &Principal,
        (kind, operation, session): (&str, &Id, &Id),
        request: &impl Serialize,
        change: impl FnOnce(&Transaction<'_>) -> Result<()>,
    ) -> Result<Response> {
        ensure!(!self.db.needs_review(), "review required");
        let by = serde_json::to_vec(&(kind, caller, request))?;
        self.db.write_with(|tx| {
            if let Some(prior) = tx
                .query_row(
                    "SELECT principal FROM service_reviews WHERE session=? AND operation=?",
                    (session, operation),
                    |r| r.get::<_, Vec<u8>>(0),
                )
                .optional()?
            {
                ensure!(by == prior, "operation conflict");
                return Ok(());
            }
            ensure!(
                !tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM service_ops WHERE session=? AND id=?)",
                    (session, command(operation)),
                    |r| r.get::<_, bool>(0)
                )?,
                "operation conflict"
            );
            tx.execute(
                "INSERT INTO service_reviews VALUES(?,?,?,?)",
                (session, operation, kind, by),
            )?;
            change(tx)
        })?;
        self.changed(session);
        self.wake_dispatch();
        Ok(Response::Stored(Stored {
            tag: StoredTag::Stored,
            operation: operation.clone(),
            session: session.clone(),
        }))
    }

    /// Also a session created by another one: it has no person of its own.
    fn check_person(&self, caller: &Principal, session: &str) -> Result<()> {
        let reg = self.registration(session)?;
        ensure!(
            caller.signed_in() && (caller == &reg.owner || !reg.owner.signed_in()),
            "person required"
        );
        Ok(())
    }

    /// The Machine and checkout whose file names this person may search.
    pub(crate) fn files_place(&self, who: Caller, session: &str) -> Result<Option<Place>> {
        let Caller::Person { subject } = who else {
            anyhow::bail!("person required")
        };
        self.check_person(&Principal::Person(subject), session)?;
        self.db.read_with(|tx| self.files_in(tx, session))
    }

    pub(super) fn files_in(&self, tx: &Transaction<'_>, session: &str) -> Result<Option<Place>> {
        if self.offers.files.is_empty() {
            return Ok(None);
        }
        let project::Checkout::Ready(root) = Self::checkout_in(tx, session)? else {
            return Ok(None);
        };
        let machine: String = tx.query_row(
            "SELECT machine FROM service_projects WHERE session=?",
            [session],
            |r| r.get(0),
        )?;
        let offered = self.offers.files.contains(&machine);
        Ok(offered.then_some(Place { machine, root }))
    }

    /// Where the session runs. The rest of its details are in its row.
    pub(super) fn info(&self, caller: &Principal, q: &Info) -> Result<Response> {
        self.check_person(caller, &q.session)?;
        ensure!(
            self.offers.info,
            "not accepted: session info is not available"
        );
        let reg = self.registration(&q.session)?;
        self.db.read_with(|tx| {
            let place = tx
                .query_row(
                    "SELECT machine,root,cwd FROM service_projects WHERE session=?",
                    [&q.session],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let (machine, source, directory) = place.unwrap_or_default();
            Ok(Response::SessionInfo(SessionInfo {
                tag: InfoTag::Info,
                session: q.session.clone(),
                machine,
                account: reg.account().unwrap_or(&self.original).into(),
                source,
                directory,
            }))
        })
    }

    pub(super) fn rename(&self, caller: &Principal, q: &Rename) -> Result<Response> {
        self.check_person(caller, &q.session)?;
        ensure!(
            self.offers.rename,
            "not accepted: renaming is not available"
        );
        ensure!(
            readable(&q.title),
            "not accepted: the title has hidden characters only, or changes the text direction"
        );
        self.store_once(caller, ("rename", &q.operation, &q.session), q, |tx| {
            // The first prompt gives a title only to a session without one.
            tx.execute(
                "INSERT INTO service_activity(session,created,changed,title) VALUES(?,0,0,?)
 ON CONFLICT(session) DO UPDATE SET title=excluded.title",
                (&q.session, &q.title),
            )?;
            Ok(())
        })
    }

    /// Only marks the session. The dispatcher then ends its idle worker the
    /// way automatic hibernation does, so a prompt can start it again.
    pub(super) fn trash(&self, caller: &Principal, q: &Trash) -> Result<Response> {
        let s = &q.session;
        self.check_person(caller, s)?;
        ensure!(self.offers.trash, "not accepted: Trash is not available");
        let prior = self.db.read(&key(s), None)?.context("unknown session")?;
        let state: Value = serde_json::from_str(&prior.proposal.state)?;
        self.store_once(caller, ("trash", &q.operation, s), q, |tx| {
            ensure!(
                tx.query_row(
                    "SELECT max(revision)=? FROM log WHERE actor=?",
                    (prior.expected_rev + 1, key(s)),
                    |r| r.get::<_, bool>(0)
                )?,
                BUSY
            );
            self.check_rest(tx, s, &state["cursor"])?;
            tx.execute(
                "INSERT OR IGNORE INTO service_trash VALUES(?,?)",
                (s, (self.now)()),
            )?;
            Ok(())
        })
    }

    pub(super) fn restore(&self, caller: &Principal, q: &Restore) -> Result<Response> {
        self.check_person(caller, &q.session)?;
        ensure!(self.offers.trash, "not accepted: Trash is not available");
        self.store_once(caller, ("restore", &q.operation, &q.session), q, |tx| {
            tx.execute("DELETE FROM service_trash WHERE session=?", [&q.session])?;
            Ok(())
        })
    }

    /// Refuses what the end of the worker could interrupt or leave unclear.
    fn check_rest(&self, tx: &Transaction<'_>, s: &str, cursor: &Value) -> Result<()> {
        let v = machine::view(tx, s)?.filter(|v| !v.exited);
        let active: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM service_cursor WHERE session=? AND active IS NOT NULL)",
            [s],
            |r| r.get(0),
        )?;
        let phase = cursor["phase"].as_str();
        ensure!(
            !active
                && v.as_ref().is_none_or(|v| v.turn.is_none())
                && !matches!(phase, Some("running" | "writing")),
            "not accepted: a turn is running, stop it first"
        );
        if phase == Some("starting") {
            let sent: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM attempts WHERE attempt_id=?)",
                [cursor["attempt_id"].as_str()],
                |r| r.get(0),
            )?;
            ensure!(!sent, "not accepted: the session is starting, retry then");
            return Ok(());
        }
        ensure!(
            phase != Some("uncertain"),
            "not accepted: an outcome is unknown, review it first"
        );
        let Some(v) = v.filter(|v| v.binding.worker.is_some()) else {
            return Ok(());
        };
        let ending: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM service_ends WHERE session=? AND epoch=?)",
            (s, v.binding.epoch),
            |r| r.get(0),
        )?;
        if ending {
            return Ok(());
        }
        ensure!(
            !v.crashed
                && !v.unreachable
                && !v.worker_fault
                && !v.held
                && !v.uncertain_effect
                && !v.missing_conversation(),
            "not accepted: the worker needs a decision, end it first"
        );
        if let Some(reason) = &v.end_refusal {
            bail!("not accepted: {reason}")
        }
        Ok(())
    }

    /// Sessions in Trash whose worker still holds a place.
    pub(super) fn trashed_workers(&self) -> Result<Vec<String>> {
        self.db.read_with(|tx| {
            let mut q = tx.prepare(
                "SELECT session FROM service_trash JOIN service_runs r USING(session)
 WHERE r.exited=0 AND NOT EXISTS(
 SELECT 1 FROM service_ends e WHERE e.session=r.session AND e.epoch=r.epoch)",
            )?;
            Ok(q.query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?)
        })
    }
}

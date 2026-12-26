//! The two commits that change a session's binding in the ledger: an operation of the
//! Controller, and a report of the worker together with its rows of the transcript.
//!
//! Whatever they were prepared from can be over when the ledger's writer runs them, so
//! each asks again in its own commit. A refusal writes nothing.

use std::collections::BTreeMap;

use anyhow::{Context as _, Result};

use crate::actor_ledger::CoreTx;
use crate::session_binding::{
    Change, Login, Outcome, Stored, rows,
    workers::{Fit, Seen, Workers},
};
use crate::session_rows::{self, SessionTables, Tx};
use crate::transcript::{
    record::Commit,
    sqlite::{self as transcript, Staged, TranscriptTables},
};

/// What a writer knew when it began.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Writer {
    /// The generation of [`rows::Part`].
    pub part: u64,
    /// The generation of the session's owner.
    pub owner: u64,
    /// Whether somebody cleans up the conversations of this Provider and account. Then
    /// they are listed, and the caller holds the lock of the main Store meanwhile.
    pub tracks_natives: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fence {
    /// The state is in the main Store or moves, or the session has another owner.
    Moved,
    /// It is not from the session's worker.
    Worker(Seen),
    /// It has events of another worker too.
    OtherWorker,
    /// A Clear discarded the conversation that it reports.
    Discarded,
}

impl Writer {
    /// The binding, if this writer may still write.
    fn enter(self, tx: &Tx<'_>, session: &str) -> Result<Option<(Stored, Option<String>)>> {
        if !rows::admits(tx, session, self.part)?
            || session_rows::generation(tx, session)? != Some(self.owner)
        {
            return Ok(None);
        }
        let found = rows::read(tx, session)?;
        found
            .context("the ledger has no binding of this session")
            .map(Some)
    }

    fn track(
        self,
        tx: &Tx<'_>,
        session: &str,
        (before, after): (&Stored, &Stored),
        now_ms: i64,
    ) -> Result<()> {
        let of = |stored: &Stored| stored.binding.native_id.clone();
        let (old, new) = (of(before), of(after));
        if !self.tracks_natives || old == new {
            return Ok(());
        }
        let ids = (old.as_deref(), new.as_deref());
        rows::track(tx, session, after.binding.agent_no, ids, now_ms)
    }
}

/// An operation of the Controller on the binding.
#[derive(Clone, Debug)]
pub struct Operation<'a> {
    pub id: &'a str,
    /// The revision that `change` was computed from.
    pub read: i64,
    pub change: Change<'a>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operated {
    /// It is stored, now or since an earlier try.
    Done(Box<Stored>),
    /// Read again and compute again.
    Stale,
    /// The change expects something else of the binding.
    Refused,
    Fenced(Fence),
}

/// Store an operation. The caller lets no other operation of the session begin before it
/// knows the end of this one, and first lets the output that it has taken be stored: what
/// comes after this commit from a worker that it ends is refused.
///
/// # Errors
/// When the ledger cannot be read or written, or has no binding of the session.
pub fn operate(
    tx: &Tx<'_>,
    session: &str,
    writer: Writer,
    operation: Operation<'_>,
    now_ms: i64,
) -> Result<Operated> {
    let Some((stored, last)) = writer.enter(tx, session)? else {
        return Ok(Operated::Fenced(Fence::Moved));
    };
    if last.as_deref() == Some(operation.id) {
        return Ok(Operated::Done(Box::new(stored)));
    }
    let clears = matches!(operation.change, Change::Clear { .. });
    let next = match stored.operation(operation.read, operation.change) {
        Outcome::Changed(next) => next,
        Outcome::Stale => return Ok(Operated::Stale),
        Outcome::Refused => return Ok(Operated::Refused),
    };
    rows::replace(tx, session, &next, Some(operation.id))?;
    writer.track(tx, session, (&stored, &next), now_ms)?;
    if clears {
        rows::clear_natives(tx, session, now_ms)?;
        let before = rows::workers(tx, session)?;
        let mut after = before.clone();
        after.clear();
        // It ends workers only. How each of them signed in stays as it is stored.
        let ends = (&next.binding, Login::Default);
        rows::put_workers(tx, session, ends, (&before, &after), now_ms)?;
    }
    Ok(Operated::Done(next))
}

/// What a connected worker runs on, as its Machine reports it.
///
/// Nothing here can tell its account. So the caller first refuses a launch with another
/// Provider, account, Machine or execution binding than the session has. And it takes
/// `login` from the account of the session, never from the report: [`Login::Default`] for
/// a named account would switch the comparison of its sign-in off, also for good.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    pub agent_no: i64,
    pub version: Option<String>,
    pub digest: Option<String>,
    pub login: Login,
    pub cwd: String,
}

impl Launch {
    fn fits(&self, stored: &Stored) -> bool {
        let binding = &stored.binding;
        let logged_in = match self.login {
            Login::Default => true,
            Login::Generation(generation) => generation == binding.auth_generation,
        };
        logged_in
            && self.agent_no == binding.agent_no
            && self.version == binding.release.version
            && self.digest == binding.release.digest
            && self.cwd == binding.cwd
    }
}

/// What a worker reports of itself. Its rows of the transcript are beside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub writer: Writer,
    pub epoch: String,
    /// From a snapshot in which its owner is connected. Without one, a worker that
    /// nobody has seen stays unknown.
    pub launch: Option<Launch>,
    /// The conversation that it has, once that is used.
    pub native: Option<String>,
}

fn take(tx: &Tx<'_>, session: &str, report: &Report, now_ms: i64) -> Result<Option<Fence>> {
    let Some((stored, operation)) = report.writer.enter(tx, session)? else {
        return Ok(Some(Fence::Moved));
    };
    let native = report.native.as_deref();
    let before = rows::workers(tx, session)?;
    let mut after: Workers = before.clone();
    let fit = match &report.launch {
        None => Fit::Untold,
        Some(launch) if launch.fits(&stored) => Fit::Yes,
        Some(_) => Fit::No,
    };
    let seen = after.connected(&report.epoch, fit);
    if !seen.output_counts() {
        return Ok(Some(Fence::Worker(seen)));
    }
    if native.is_some_and(|native| stored.binding.has_discarded(native)) {
        return Ok(Some(Fence::Discarded));
    }
    // A new worker is here only with a launch that fits.
    let login = (report.launch.as_ref()).map_or(Login::Default, |launch| launch.login);
    let runs_on = (&stored.binding, login);
    rows::put_workers(tx, session, runs_on, (&before, &after), now_ms)?;
    if let Some(next) = native.and_then(|native| stored.reported(native)) {
        rows::replace(tx, session, &next, operation.as_deref())?;
        report.writer.track(tx, session, (&stored, &next), now_ms)?;
    }
    Ok(None)
}

/// Apply a group commit of the transcript, with the reports of the sessions whose state
/// the ledger has. `reports` is by session. A session that is refused is in the answer:
/// nothing of it is stored, neither its rows nor its position, so nothing of it may be
/// acknowledged. The others are not held up. Repeating it changes nothing.
///
/// The number is that of the incidents that were given up, as in [`transcript::apply`].
///
/// # Errors
/// When the ledger cannot be read or written, or has no binding of such a session.
pub fn store(
    tx: &CoreTx<'_, TranscriptTables>,
    commit: &Commit,
    staged: Staged,
    reports: &BTreeMap<String, Report>,
) -> Result<(usize, BTreeMap<String, Fence>)> {
    let rows = tx.of::<SessionTables>();
    let mut fenced = BTreeMap::new();
    for (session, report) in reports {
        let of = commit
            .sessions
            .iter()
            .filter(|it| it.session_id == *session);
        let mixed = of
            .flat_map(|it| &it.positions)
            .any(|position| position.worker_epoch != report.epoch);
        let fence = if mixed {
            Some(Fence::OtherWorker)
        } else {
            take(&rows, session, report, commit.at_ms)?
        };
        if let Some(fence) = fence {
            fenced.insert(session.clone(), fence);
        }
    }
    // Output that nobody checked is not stored for a session whose state is here.
    for it in &commit.sessions {
        let unchecked = !it.positions.is_empty() && !reports.contains_key(&it.session_id);
        if unchecked && rows::part(tx, &it.session_id)?.place != rows::Place::Main {
            fenced.insert(it.session_id.clone(), Fence::Moved);
        }
    }
    if fenced.is_empty() {
        return Ok((transcript::apply(tx, commit, staged)?, fenced));
    }
    let mut rest = commit.clone();
    rest.sessions
        .retain(|it| !fenced.contains_key(&it.session_id));
    rest.incidents
        .retain(|it| !fenced.contains_key(&it.session_id));
    Ok((transcript::apply(tx, &rest, staged)?, fenced))
}

#[cfg(test)]
mod tests;

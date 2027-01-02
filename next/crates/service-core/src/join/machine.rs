//! The Journal owns attempts and outcomes. The extension records the worker
//! each claim targeted, replay cursors and reports still owed to the account.
use super::{Joined, a};
use account_authority as ac;
use anyhow::{Context, Result, ensure};
use ledger::Journal;
use ledger::Kept as _;
use machine_link::{
    Action, Admission, Error, Ledger, PendingReport, Receipt, Request, Session, Source, View,
};
use machine_wire::RuntimeEvent;
use rusqlite::{OptionalExtension, Transaction, params};
use std::sync::Arc;
use transcript::Stream;
#[path = "upgrade.rs"]
mod upgrade;
pub(crate) use upgrade::forget_load_readings;

pub struct WriteGuard<G>(G, Option<crate::http::Browser>);
impl<G: machine_link::Gate> machine_link::Gate for WriteGuard<G> {
    fn valid(&self) -> bool {
        self.0.valid() && self.1.as_ref().is_none_or(|check| (check.0)())
    }
}

/// An attempt without a final result: none yet, or `Unknown` as it is stored.
const OPEN: &str = "(outcome IS NULL OR outcome=CAST('{\"tag\":\"unknown\"}' AS BLOB))";
/// Of the stored actions, the answers to a question and the question.
const ANSWERS: &str = "substr(action,1,15)=CAST('{\"Permission\":{' AS BLOB)";
const QUESTION: &str = "json_extract(CAST(action AS TEXT),'$.Permission.request')";
pub(super) const CANCEL: &str = "CAST('\"Cancel\"' AS BLOB)";

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    super::direct::install(tx)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_past_workers(session TEXT, worker TEXT, body BLOB NOT NULL, PRIMARY KEY(session,worker)) STRICT;
        CREATE TABLE IF NOT EXISTS service_missing_output(session TEXT, worker TEXT, first INTEGER NOT NULL, last INTEGER NOT NULL, PRIMARY KEY(session,worker)) STRICT;
        CREATE TABLE IF NOT EXISTS service_hibernated(session TEXT, worker TEXT, effect TEXT NOT NULL, position INTEGER NOT NULL, PRIMARY KEY(session,worker)) STRICT;
        -- When the service decided that an idle worker sleeps. Only for display.
        CREATE TABLE IF NOT EXISTS service_idle_ends(session TEXT PRIMARY KEY, effect TEXT NOT NULL, at_ms INTEGER NOT NULL) STRICT;
        CREATE TABLE IF NOT EXISTS service_forced_ends(session TEXT, worker TEXT, epoch INTEGER NOT NULL, effect TEXT UNIQUE NOT NULL,
            PRIMARY KEY(session,worker)) STRICT;
        CREATE TABLE IF NOT EXISTS service_late_events(id INTEGER PRIMARY KEY, session TEXT NOT NULL, worker TEXT NOT NULL, raw TEXT NOT NULL) STRICT;
        CREATE TABLE IF NOT EXISTS service_end_returns(
            session TEXT PRIMARY KEY, effect TEXT NOT NULL
        ) STRICT;
        CREATE TABLE IF NOT EXISTS service_idle_queue(session TEXT PRIMARY KEY,epoch INTEGER NOT NULL) STRICT;
        CREATE TABLE IF NOT EXISTS service_ends(session TEXT, epoch INTEGER, worker TEXT NOT NULL,
            target TEXT NOT NULL, effect TEXT UNIQUE NOT NULL, reported INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(session,epoch)) STRICT;
        CREATE TABLE IF NOT EXISTS service_reported_crashes(
            scope TEXT, session TEXT, epoch INTEGER, worker TEXT, detail BLOB,
            PRIMARY KEY(scope,session,epoch,worker,detail)
        ) STRICT;
        CREATE TABLE IF NOT EXISTS service_answer_refusals(
            id INTEGER PRIMARY KEY, session TEXT NOT NULL, worker TEXT NOT NULL,
            position INTEGER NOT NULL, UNIQUE(session,worker,position)
        ) STRICT;
        CREATE TABLE IF NOT EXISTS service_unbound(
            id INTEGER PRIMARY KEY, session TEXT NOT NULL, worker TEXT NOT NULL,
            position INTEGER NOT NULL, UNIQUE(session,worker,position)
        ) STRICT;
        CREATE TABLE IF NOT EXISTS service_invalid_events(
            issue INTEGER PRIMARY KEY REFERENCES service_unbound(id)
        ) STRICT;
        CREATE TABLE IF NOT EXISTS link_views(
            session TEXT PRIMARY KEY, body BLOB NOT NULL
        ) STRICT;
        CREATE TABLE IF NOT EXISTS service_reasked(answer TEXT PRIMARY KEY REFERENCES attempts(attempt_id)) STRICT;
        CREATE TABLE IF NOT EXISTS link_targets(
            id TEXT PRIMARY KEY REFERENCES attempts(attempt_id), worker TEXT,
            action BLOB NOT NULL, turn TEXT, reviewed INTEGER NOT NULL DEFAULT 0, proof TEXT
        ) STRICT;
        CREATE TABLE IF NOT EXISTS link_reports(scope TEXT NOT NULL, body BLOB NOT NULL) STRICT;
        CREATE TABLE IF NOT EXISTS link_private(raw TEXT NOT NULL) STRICT;",
    )?;
    // A claim holds the ledger for everybody. What it asks may not grow with
    // the history of the session.
    tx.execute_batch(&format!(
        "CREATE INDEX IF NOT EXISTS attempts_open ON attempts(destination) WHERE {OPEN};
        CREATE INDEX IF NOT EXISTS link_questions ON link_targets(worker,{QUESTION}) WHERE {ANSWERS};
        CREATE INDEX IF NOT EXISTS link_cancels ON link_targets(turn) WHERE action={CANCEL};
        CREATE INDEX IF NOT EXISTS refusal_order ON service_answer_refusals(session);
        CREATE INDEX IF NOT EXISTS unbound_order ON service_unbound(session);"
    ))?;
    Ok(())
}

/// Host-owned placement, access guard and signal classification. Supply the
/// effective policy and time used by the authority for a read-only first look.
pub trait MachineRoute: Send {
    type Time: ac::Clock;
    type Guard: machine_link::Gate;
    fn machine(&self) -> &str;
    fn admission(&self, request: &Request) -> Result<Admission, Error>;
    fn policy(&self) -> Option<(ac::Policy, ac::Now)>;
    fn start_policy(&self, _state: &ac::State, _policy: &mut ac::Policy) {}
    fn guard(&self, request: &Request) -> Result<Self::Guard, Error>;
    /// Request a stop for workers on this account without re-entering the link.
    fn stop_workers(&self, account: &str);
    /// The credential of one session was refused. Only counted.
    fn credential_refused(&self) {}
}
pub struct MachineJournal<R: MachineRoute> {
    service: Joined,
    route: R,
    authority: Arc<ac::Authority<Journal, R::Time>>,
}
/// What the claim of a prompt found. Its settled neighbours are not read again
/// before its first byte: while this attempt is open no other prompt of the
/// session can be claimed, and a settled one never opens again.
pub(super) struct Claimed {
    options: super::options::Saved,
}
impl Claimed {
    /// If this prompt may not leave any more. The bound: rows by their key and
    /// one row for each option of the session.
    fn refuses(&self, tx: &Transaction<'_>, a: &a::Attempt, v: &View) -> Result<bool> {
        Ok(super::manage::resting(tx, &a.session)?
            || ends(tx, a)?
            || super::options::changed(tx, v, &self.options)?)
    }
}
impl<R: MachineRoute> MachineJournal<R> {
    pub fn new(service: Joined, route: R, authority: Arc<ac::Authority<Journal, R::Time>>) -> Self {
        Self {
            service,
            route,
            authority,
        }
    }
    fn db(&self) -> &Journal {
        &self.service.db
    }
    // Process each inventory entry separately. A reviewed crash must neither
    // stop workers again nor mask another worker's new refusal in the same frame.
    fn report_crash(
        &self,
        view: &View,
        worker: &str,
        detail: Option<&str>,
        report: super::account::AccountRefusal,
    ) -> Result<(), Error> {
        use sha2::{Digest, Sha256};
        let scope = &self.service.scope;
        let binding = &view.binding;
        // Broker placeholders reuse their name across starts. Do not retain
        // provider text or make the identity depend on the replay cursor.
        let digest = Sha256::new()
            .chain_update([u8::from(detail.is_some())])
            .chain_update(detail.unwrap_or_default())
            .finalize();
        // After End the inventory repeats the last words of the worker under
        // the broker's name. It is the same crash of the same start.
        let placeholder = worker == format!("broker-{}", binding.launch.session_id);
        let key = (
            scope,
            &binding.launch.session_id,
            binding.epoch,
            worker,
            &digest[..],
        );
        let recorded = self
            .db()
            .read_with(|tx| {
                Ok(tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM service_reported_crashes
                 WHERE scope=? AND session=? AND epoch=? AND (worker=? OR ?) AND detail=?)",
                    (key.0, key.1, key.2, key.3, placeholder, key.4),
                    |row| row.get::<_, bool>(0),
                )?)
            })
            .map_err(storage)?;
        if recorded {
            return Ok(());
        }
        if report.stop_workers {
            self.route.stop_workers(scope);
        }
        // Never suppress a refusal if the authority failed to store it.
        let mut signal = report.signal;
        signal.group = self.turn_group(&binding.launch.session_id);
        self.authority
            .signal(scope, signal)
            .map_err(|_| Error::Account)?;
        self.db()
            .write_with(|tx| {
                tx.execute(
                    "INSERT INTO service_reported_crashes(scope,session,epoch,worker,detail)
                 VALUES(?,?,?,?,?) ON CONFLICT DO NOTHING",
                    key,
                )?;
                Ok(())
            })
            .map_err(storage)
    }
    /// The group that the turn was admitted with. Without one, a refusal
    /// closes the account.
    fn turn_group(&self, session: &str) -> Option<String> {
        let state = self.authority.state(&self.service.scope).ok()?;
        let groups = state
            .sessions
            .get(session)?
            .turn
            .as_ref()?
            .attempt
            .groups
            .as_ref()?;
        let mut groups = groups.iter();
        groups.next().filter(|_| groups.next().is_none()).cloned()
    }
    fn candidate(&self, request: &Request) -> Result<super::Reservation, Error> {
        self.service
            .reservation_for(request)
            .map_err(storage)?
            .filter(|c| c.request() == request)
            .ok_or(Error::Unclaimed)
    }
    fn permitted(&self, reg: Option<&super::Registration>, v: &View) -> bool {
        reg.is_some_and(|reg| {
            self.service
                .permits_session_launch(reg, &v.binding.launch.provider)
        })
    }

    /// Why the ledger does not let this command leave now. The claim asks. The
    /// last look at a prompt compares with what its claim found.
    fn closed_to(
        &self,
        tx: &Transaction<'_>,
        request: &Request,
        v: &View,
        item: &str,
        claimed: Option<&Claimed>,
    ) -> Result<Option<(Error, &'static str)>> {
        let session = &request.attempt.session;
        if matches!(
            request.action,
            Action::Start
                | Action::Prompt(_)
                | Action::Steer { .. }
                | Action::Wrap { .. }
                | Action::Aside { .. }
        ) {
            let launch = &v.binding.launch;
            if matches!(
                launch.execution_binding.as_deref(),
                Some(machine_wire::execution::LaunchBinding::Image(_))
            ) && !(self
                .service
                .offers
                .image_generations
                .contains(&launch.provider_generation_digest)
                && matches!(request.action, Action::Start | Action::Prompt(_))
                && tx
                    .prepare(
                        "SELECT 1 FROM agent_image_rounds JOIN agent_calls USING(call)
                         WHERE child=? AND state='open' AND cancel_operation IS NULL",
                    )?
                    .exists([session])?)
            {
                // A disabled or closed round is local to this child.
                // A failed ledger read above is still a storage error.
                return Ok(Some((Error::Busy, "image round unavailable")));
            }
            match Joined::checkout_in(tx, session)? {
                super::project::Checkout::Legacy => {}
                super::project::Checkout::Remote(Some(path))
                    if launch.split_binding().is_some_and(|b| {
                        b.workspace.cwd == path && b.workspace.worktree_id == *session
                    }) => {}
                super::project::Checkout::Ready(path)
                    if path == launch.cwd
                        && super::project::colocated::selection(
                            tx,
                            self.route.machine(),
                            launch,
                        )
                        .is_ok_and(|expected| expected == launch.execution_binding) => {}
                _ => return Ok(Some((Error::Untrusted, "project binding not admitted"))),
            }
        }
        if let Some(claimed) = claimed {
            let refused = claimed.refuses(tx, &request.attempt, v)?;
            return Ok(refused.then_some((Error::Busy, "changed since the claim")));
        }
        if matches!(request.action, Action::Prompt(_)) && super::options::pending(tx, v)?.is_some()
        {
            return Ok(Some((Error::Busy, "unconfirmed worker options")));
        }
        if !available(tx, request, v, item)? {
            return Ok(Some((Error::Busy, "pending attempt")));
        }
        Ok(None)
    }
}
// Only explicit changes of eligibility are local refusals. SQL, decoding
// and commit errors must still fail the Machine connection.
#[derive(Debug)]
pub(super) struct Changed(pub(super) &'static str);

impl std::fmt::Display for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Changed {}

/// A start that surely never left has no worker. Without this its binding
/// would stay open and keep every later start of the session waiting.
pub(super) fn close_unstarted(tx: &Transaction<'_>, a: &a::Attempt) -> Result<()> {
    let Some(old) = view(tx, &a.session)? else {
        return Ok(());
    };
    if old.binding.epoch != a.epoch || old.binding.worker.is_some() || old.exited {
        return Ok(());
    }
    let mut next = old.clone();
    next.exited = true;
    next.held = true;
    save(tx, Some(&old), &next)?;
    // Nothing is left to end. An asked End must not keep the next start
    // waiting.
    tx.execute(
        "DELETE FROM service_ends WHERE session=? AND epoch=?
         AND EXISTS(SELECT 1 FROM attempts WHERE attempt_id=effect)",
        (&a.session, a.epoch),
    )?;
    Ok(())
}

pub(crate) fn storage(error: anyhow::Error) -> Error {
    if error.is::<Changed>() {
        return Error::Busy;
    }
    // A stop took the prompt back first. That is no fault of the line.
    if error.is::<ledger::Claimed>() {
        return Error::Unclaimed;
    }
    // A row that cannot be read belongs to one session, like a bad stream.
    // The line goes on for all others of its Machine.
    if error.is::<serde_json::Error>() {
        return Error::Conflict;
    }
    // A conflicting replay or a full transcript belongs to one stream.
    match error.downcast_ref::<transcript::Error>() {
        Some(transcript::Error::Storage) | None => Error::Storage,
        Some(_) => Error::Conflict,
    }
}

pub(super) fn view(tx: &Transaction<'_>, session: &str) -> Result<Option<View>> {
    let raw: Option<Vec<u8>> = tx
        .kept_row(
            "SELECT body FROM link_views WHERE session=?",
            [session],
            |r| r.get(0),
        )
        .optional()?;
    raw.map(|b| Ok(serde_json::from_slice(&b)?)).transpose()
}
/// For a look at many sessions: one that cannot be read is not there.
pub(super) fn seen(tx: &Transaction<'_>, session: &str) -> Result<Option<View>> {
    match view(tx, session) {
        Err(error) if error.is::<serde_json::Error>() => Ok(None),
        other => other,
    }
}
pub(super) fn save(tx: &Transaction<'_>, prior: Option<&View>, next: &View) -> Result<()> {
    let id = &next.binding.launch.session_id;
    if next.exited || next.crashed || next.worker_fault {
        super::side::offline(tx, None, Some(id))?;
    }
    // Retain the real Machine cursor before a synthetic exit occupies its
    // next slot. Rebinding must never substitute another launch for this one.
    if let Some(old) = prior
        && let Some(worker) = &old.binding.worker
        && (old.binding.epoch != next.binding.epoch
            || (!old.exited && next.exited && super::anyway::closed(tx, id, worker)?))
    {
        tx.execute(
            "INSERT OR IGNORE INTO service_past_workers VALUES(?,?,?)",
            (id, worker, serde_json::to_vec(old)?),
        )?;
    }
    if !next.unreachable
        && !next.crashed
        && !next.exited
        && !next.worker_fault
        && prior.is_some_and(|old| old.crashed && old.binding == next.binding)
    {
        super::anyway::reattached(tx, next)?;
    }
    super::end::exited(tx, next)?;
    super::steer::observe(tx, next)?;
    ensure!(view(tx, id)?.as_ref() == prior, "binding changed");
    tx.execute(
        "INSERT INTO link_views VALUES(?,?) ON CONFLICT(session) DO UPDATE SET body=excluded.body",
        (id, serde_json::to_vec(next)?),
    )?;
    Ok(())
}
pub(super) fn queue(tx: &Transaction<'_>, report: Option<PendingReport>) -> Result<()> {
    if let Some((scope, body)) = report {
        tx.execute(
            "INSERT INTO link_reports VALUES(?,?)",
            (scope, serde_json::to_vec(&body)?),
        )?;
    }
    Ok(())
}
pub(super) fn check_source(tx: &Transaction<'_>, attempt: &a::Attempt, worker: &str) -> Result<()> {
    if let Some((epoch, reviewed)) = tx
        .query_row(
            "SELECT worker,reviewed FROM link_targets WHERE id=?",
            [&attempt.attempt_id],
            |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, bool>(1)?)),
        )
        .optional()?
    {
        ensure!(
            !reviewed && epoch.as_deref() == Some(worker),
            "wrong worker evidence"
        );
    }
    Ok(())
}

pub(super) fn start_id(tx: &Transaction<'_>, b: &Session) -> Result<Option<String>> {
    let id: Option<String> = tx
        .kept_row(
            "SELECT id FROM attempts JOIN link_targets ON id=attempt_id
                 WHERE scope=? AND destination=? AND epoch=? AND action=?
                 ORDER BY number DESC LIMIT 1",
            (
                &b.account,
                &b.launch.session_id,
                b.epoch,
                serde_json::to_vec(&Action::Start)?,
            ),
            |r| r.get(0),
        )
        .optional()?;
    Ok(id)
}

pub(super) fn receipt(tx: &Transaction<'_>, scope: &str, id: &str) -> Result<Option<Receipt>> {
    let row = tx
        .query_row(
            "SELECT destination,epoch,number,outcome,worker,action,reviewed
         FROM attempts JOIN link_targets ON id=attempt_id WHERE scope=? AND id=?",
            (scope, id),
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get::<_, Option<Vec<u8>>>(3)?,
                    r.get(4)?,
                    r.get::<_, Vec<u8>>(5)?,
                    r.get(6)?,
                ))
            },
        )
        .optional()?;
    let Some((session, epoch, number, result, worker, action, reviewed)) = row else {
        return Ok(None);
    };
    let outcome = match result {
        Some(bytes) => a::decode(&bytes)?,
        None => a::Outcome::Unknown(a::Unknown {
            tag: a::UnknownTag::Unknown,
        }),
    };
    Ok(Some(Receipt {
        request: Request {
            attempt: a::Attempt {
                attempt_id: id.into(),
                session,
                epoch,
                number,
            },
            action: serde_json::from_slice(&action)?,
        },
        outcome,
        worker,
        reviewed,
    }))
}

/// A person reviews the problems of one table in their order, so behind the
/// newest reviewed one all are reviewed. This reads the open ones and one more.
fn oldest_problem(tx: &Transaction<'_>, problem: Problem, session: &str) -> Result<Option<String>> {
    let mut oldest = None;
    let mut rows = tx.prepare_cached(problem.newest_first)?;
    let mut rows = rows.query([session])?;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        if reviewed(tx, session, &id)? {
            break;
        }
        oldest = Some(id);
    }
    Ok(oldest)
}
#[derive(Clone, Copy)]
struct Problem {
    newest_first: &'static str,
}
const REFUSAL: Problem = Problem {
    newest_first: "SELECT 'refusal:'||id FROM service_answer_refusals INDEXED BY refusal_order
        WHERE session=? ORDER BY id DESC",
};
const UNBOUND: Problem = Problem {
    newest_first: "SELECT 'unbound:'||id FROM service_unbound INDEXED BY unbound_order
        WHERE session=? ORDER BY id DESC",
};
fn reviewed(tx: &Transaction<'_>, session: &str, id: &str) -> Result<bool> {
    Ok(tx
        .prepare_cached("SELECT 1 FROM service_reviews WHERE session=? AND input_id=?")?
        .exists((session, id))?)
}
/// If a problem waits for a person. Reads the newest one of each table.
pub(super) fn troubled(tx: &Transaction<'_>, session: &str) -> Result<bool> {
    for problem in [REFUSAL, UNBOUND] {
        let newest: Option<String> = tx
            .prepare_cached(problem.newest_first)?
            .query_row([session], |r| r.get(0))
            .optional()?;
        if let Some(id) = newest
            && !reviewed(tx, session, &id)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

// A transcript position stays bound to the original evidence even if the
// command ID is assigned later. Dismissal records a separate person receipt.
pub(super) fn answer_refusal(tx: &Transaction<'_>, session: &str) -> Result<Option<String>> {
    oldest_problem(tx, REFUSAL, session)
}

pub(super) fn pending_review(tx: &Transaction<'_>, session: &str) -> Result<Option<String>> {
    if let Some(id) = answer_refusal(tx, session)? {
        return Ok(Some(id));
    }
    unbound(tx, session)
}

pub(super) fn unbound(tx: &Transaction<'_>, session: &str) -> Result<Option<String>> {
    oldest_problem(tx, UNBOUND, session)
}

pub(super) fn flag(tx: &Transaction<'_>, session: &str, worker: &str, position: u64) -> Result<()> {
    tx.execute(
        "INSERT OR IGNORE INTO service_unbound(session,worker,position) VALUES(?,?,?)",
        (session, worker, position),
    )?;
    Ok(())
}

pub(super) fn flag_invalid(
    tx: &Transaction<'_>,
    session: &str,
    worker: &str,
    position: u64,
) -> Result<()> {
    flag(tx, session, worker, position)?;
    tx.execute("INSERT OR IGNORE INTO service_invalid_events SELECT id FROM service_unbound WHERE session=? AND worker=? AND position=?",(session,worker,position))?;
    Ok(())
}

pub(super) fn issue_reason(tx: &Transaction<'_>, input_id: &str) -> Result<String> {
    let invalid: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM service_invalid_events WHERE 'unbound:'||issue=?)",
        [input_id],
        |r| r.get(0),
    )?;
    Ok(if invalid {
        "Could not decode a worker event. Review this session."
    } else {
        "Worker reported an unrecognized command. Review this session."
    }
    .into())
}

pub(super) const UNDELIVERED: &str = "undelivered_prompt";

enum Evidence {
    Ordinary,
    Unbound,
    Returned(a::Attempt),
}

fn command_evidence(
    db: &Journal,
    scope: &str,
    s: &Source<'_>,
    prior: &View,
) -> Result<Evidence, Error> {
    let Some(event) = s.event else {
        return Ok(Evidence::Ordinary);
    };
    let (id, prompt) = match event {
        RuntimeEvent::CommandRejected { command_id, .. } => (command_id, false),
        RuntimeEvent::UndeliveredPrompt { command_id, .. } => (command_id, true),
        RuntimeEvent::TurnStarted {
            command_id,
            turn_id,
        } if command_id != turn_id => return Ok(Evidence::Unbound),
        RuntimeEvent::TurnStarted { command_id, .. } => (command_id, true),
        _ => return Ok(Evidence::Ordinary),
    };
    let Some(r) = db
        .read_with(|tx| receipt(tx, scope, id))
        .map_err(storage)?
        .filter(|r| {
            r.request.attempt.session == s.session
                && r.worker.as_deref() == Some(s.epoch)
                && r.request.attempt.epoch == prior.binding.epoch
                && !r.reviewed
                && (!prompt || matches!(r.request.action, Action::Prompt(_)))
        })
    else {
        return Ok(Evidence::Unbound);
    };
    match (event, r.outcome) {
        (RuntimeEvent::UndeliveredPrompt { .. }, a::Outcome::Unknown(_)) => {
            Ok(Evidence::Returned(r.request.attempt))
        }
        (RuntimeEvent::UndeliveredPrompt { .. }, a::Outcome::Written(_))
        | (RuntimeEvent::TurnStarted { .. }, a::Outcome::NotWritten(_)) => Ok(Evidence::Unbound),
        _ => Ok(Evidence::Ordinary),
    }
}

pub(super) fn person_command(tx: &Transaction<'_>, session: &str, item: &str) -> Result<bool> {
    let principal: Option<Vec<u8>> = tx
        .query_row(
            "SELECT principal FROM service_ops WHERE session=? AND id=?",
            (session, item),
            |r| r.get(0),
        )
        .optional()?;
    Ok(matches!(
        principal
            .as_deref()
            .map(serde_json::from_slice)
            .transpose()?,
        Some(p) if super::Principal::signed_in(&p)
    ))
}

/// A Stop was accepted for this prompt, which is on its way or runs. Its own
/// command may still wait. Reads the last state of the session.
pub(super) fn stopped(tx: &Transaction<'_>, session: &str, prompt: &str) -> Result<bool> {
    let Some(turn) = Journal::read_in(tx, &super::key(session), None)? else {
        return Ok(false);
    };
    let state: serde_json::Value = serde_json::from_str(&turn.proposal.state)?;
    let cursor = &state["cursor"];
    Ok(cursor["attempt_id"] == prompt && cursor["stop_id"].is_string())
}

/// A person ended the worker of this attempt.
fn ends(tx: &Transaction<'_>, a: &a::Attempt) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM service_ends WHERE session=? AND epoch=?)",
        (&a.session, a.epoch),
        |row| row.get(0),
    )?)
}

/// The bound: the commands of this session without a final result. Only a
/// worker that never answered them leaves any. For an answer, the earlier
/// answers to the same question of this worker.
fn available(tx: &Transaction<'_>, request: &Request, v: &View, item: &str) -> Result<bool> {
    let a = &request.attempt;
    if !matches!(request.action, Action::Cancel | Action::Hibernate)
        && super::manage::resting(tx, &a.session)?
    {
        return Ok(false);
    }
    match &request.action {
        // Permission IDs are single-use, so answered requests count too.
        Action::Permission { request, .. } => {
            let mut stmt = tx.prepare_cached(&format!(
                "SELECT id FROM link_targets INDEXED BY link_questions
                 CROSS JOIN attempts ON attempt_id=id
                 WHERE worker IS ?1 AND {QUESTION}=?2 AND {ANSWERS}
                 AND destination=?3 AND epoch=?4 AND id<>?5"
            ))?;
            let worker = &v.binding.worker;
            let mut rows = stmt.query((worker, request, &a.session, a.epoch, &a.attempt_id))?;
            while let Some(row) = rows.next()? {
                // The attempt of an answer carries the name of the answer.
                if !super::answers::reasked(tx, &row.get::<_, String>(0)?)? {
                    return Ok(false);
                }
            }
            return Ok(true);
        }
        Action::Prompt(_) if ends(tx, a)? => return Ok(false),
        Action::Start | Action::Prompt(_) | Action::Cancel => {}
        // Only end_worker issues Hibernate, after checking the person and the
        // worker binding in the command commit.
        _ => return Ok(true),
    }
    let mut stmt = tx.prepare_cached(&format!(
        "SELECT action,turn,epoch,worker FROM attempts INDEXED BY attempts_open
         CROSS JOIN link_targets ON id=attempt_id
         WHERE destination=? AND {OPEN} AND reviewed=0 AND id<>?"
    ))?;
    let mut rows = stmt.query((&a.session, &a.attempt_id))?;
    while let Some(r) = rows.next()? {
        let action: Action = serde_json::from_slice(&r.get::<_, Vec<u8>>(0)?)?;
        let conflict = match (&request.action, action) {
            (Action::Start, Action::Start) | (Action::Prompt(_), Action::Prompt(_)) => true,
            (Action::Cancel, Action::Cancel) => {
                a.epoch == r.get::<_, u64>(2)?
                    && v.binding.worker == r.get::<_, Option<String>>(3)?
                    && v.turn == r.get::<_, Option<String>>(1)?
                    && !tx.query_row("SELECT EXISTS(SELECT 1 FROM service_ends WHERE session=? AND epoch=? AND effect=? AND target=?)",
                    (&a.session,a.epoch,&a.attempt_id,&v.turn), |row|row.get::<_,bool>(0))?
                    && !person_command(tx, &a.session, item)?
            }
            _ => false,
        };
        if conflict {
            return Ok(false);
        }
    }
    Ok(true)
}

impl<R: MachineRoute> Ledger for MachineJournal<R> {
    fn observe_subagents(&self, session: &Session) -> bool {
        self.service.offers.subagents && session.account == self.service.scope
    }
    type Guard = WriteGuard<R::Guard>;
    type Time = R::Time;
    type Accounts = Journal;
    fn plugin_vendor(&self, session: &str) -> Result<Option<machine_link::Vendor>, Error> {
        // A binding can precede creation. Every write checks the registered
        // digest again before claim, which itself requires registration.
        Ok(self
            .service
            .find_registration(session)
            .map_err(storage)?
            .and_then(|reg| self.service.plugin_vendor(&reg)))
    }
    fn execution(&self) -> Option<Arc<dyn machine_link::Execution>> {
        self.service
            .execution
            .clone()
            .map(|r| r as Arc<dyn machine_link::Execution>)
    }
    fn session_execution(
        &self,
        session: &machine_link::Session,
    ) -> Result<Option<Arc<dyn machine_link::Execution>>, Error> {
        if session.account != self.service.scope {
            return Err(Error::Untrusted);
        }
        let route = self.execution();
        if route.is_none()
            && crate::execution::reserved(self.db(), &session.launch.session_id).map_err(storage)?
        {
            return Err(Error::Untrusted);
        }
        Ok(route)
    }
    fn place(&self, machine: &str, launch: &mut machine_wire::StartSession) -> Result<(), Error> {
        if launch.execution_binding.is_some() {
            return Err(Error::Untrusted);
        }
        match self.service.checkout(&launch.session_id).map_err(storage)? {
            // The protected provider never runs beside the project it edits.
            _ if self.service.execution.is_none()
                && super::provider::protected(&launch.provider)
                && !(launch.provider == "claude-deepseek" && self.service.gateway_account) =>
            {
                return Err(Error::Untrusted);
            }
            super::project::Checkout::Ready(path) if self.service.execution.is_none() => {
                launch.cwd = path;
                launch.execution_binding = self
                    .db()
                    .read_with(|tx| super::project::colocated::selection(tx, machine, launch))
                    .map_err(|_| Error::Untrusted)?;
            }
            super::project::Checkout::Legacy => {}
            super::project::Checkout::Remote(_) if self.service.execution.is_some() => {}
            _ => return Err(Error::Untrusted),
        }
        let Some(router) = &self.service.execution else {
            if crate::execution::reserved(self.db(), &launch.session_id).map_err(storage)? {
                return Err(Error::Untrusted);
            }
            return Ok(());
        };
        let reg = self
            .service
            .find_registration(&launch.session_id)
            .map_err(storage)?
            .ok_or(Error::Untrusted)?;
        if !self.service.permits_session_launch(&reg, &launch.provider)
            || !match self.service.provider_kinds.get(&reg.digest) {
                Some(super::ProviderKind::Codex | super::ProviderKind::Antigravity) => true,
                Some(super::ProviderKind::DeepSeek) => self.service.gateway_key(&reg),
                Some(super::ProviderKind::Claude) => launch.provider == "claude-code",
                _ => false,
            }
        {
            return Err(Error::Untrusted);
        }
        if let Some(v) = self.view(&launch.session_id)?
            && v.exited
        {
            router.ended(&v)?;
        }
        router.place(machine, launch)
    }
    fn register_ready(&self, check: machine_link::CheckReady) {
        if !self
            .execution()
            .is_some_and(|r| r.code_only(self.route.machine()))
        {
            *self.service.paid_ready.lock().unwrap() = Some(check);
        }
    }
    fn register_check(&self, check: machine_link::CheckGone) {
        if self
            .execution()
            .is_some_and(|r| r.code_only(self.route.machine()))
        {
            return;
        }
        if let Ok(mut slot) = self.service.absence.lock() {
            *slot = Some(check);
        }
    }
    fn lost_starts(&self) -> Result<Vec<String>, Error> {
        if self.db().needs_review()
            || self
                .execution()
                .is_some_and(|r| r.code_only(self.route.machine()))
        {
            return Ok(Vec::new());
        }
        self.service.lost_starts().map_err(storage)
    }
    fn late(&self, session: &str, worker: &str, raw: &str) -> Result<bool, Error> {
        self.service.late(session, worker, raw).map_err(storage)
    }
    fn idle_returned(&self, v: &View, refused: Option<&str>) -> Result<(), Error> {
        let s = &v.binding.launch.session_id;
        if v.binding.account != self.service.scope || v.exited || v.worker_fault || v.crashed {
            return Ok(());
        }
        // Inventory can arrive after a kill between the decision and its
        // claim. Retire that unused effect under the same fence as Dismiss.
        if refused.is_none()
            && let Some((epoch, id, worker)) = self.service.pending_end(s).map_err(storage)?
            && id.starts_with("end:idle:")
            && epoch == v.binding.epoch
            && v.binding.worker.as_deref() == Some(worker.as_str())
            && !self
                .db()
                .read_with(|tx| super::end::suspended(tx, &self.service.account_scope()))
                .map_err(storage)?
        {
            self.service
                .withdraw_end(s, &id, |tx| {
                    ensure!(view(tx, s)?.as_ref() == Some(v), "worker changed");
                    Ok(())
                })
                .map_err(storage)?;
            self.service.idle_withdrawn(s);
            return Ok(());
        }
        let changed = self
            .db()
            .write_with(|tx| {
                if view(tx, s)?.as_ref() != Some(v) {
                    return Ok(false);
                }
                let Some(id) = super::waking::unconfirmed(tx, s)? else {
                    return Ok(false);
                };
                if refused.is_some_and(|r| r != id) {
                    return Ok(false);
                }
                let Some(r) = receipt(tx, &self.service.scope, &id)? else {
                    return Ok(false);
                };
                if r.request.action != Action::Hibernate
                    || r.request.attempt.epoch != v.binding.epoch
                    || r.worker != v.binding.worker
                    || r.request.attempt.session != *s
                    || (refused.is_some() && !matches!(r.outcome, a::Outcome::Unknown(_)))
                {
                    return Ok(false);
                }
                Ok(tx.execute(
                    "DELETE FROM service_ends WHERE session=? AND epoch=? AND worker=? AND effect=?
               AND NOT EXISTS(SELECT 1 FROM service_hibernated WHERE effect=service_ends.effect)",
                    (s, v.binding.epoch, &v.binding.worker, &id),
                )? == 1)
            })
            .map_err(storage)?;
        if changed {
            self.service.idle_withdrawn(s);
        }
        Ok(())
    }
    fn questions_ended(&self, v: &View, requests: &[String]) -> Result<bool, Error> {
        self.service.questions_ended(v, requests).map_err(storage)
    }
    fn rolled(&self, v: &View, exit: Option<u64>) -> Result<(), Error> {
        self.db()
            .write_with(|tx| {
                if v.binding.account != self.service.scope {
                    return Ok(());
                }
                match exit {
                    Some(position) => super::roll::planned(tx, v, position),
                    None => super::roll::missed(tx, v),
                }
            })
            .map_err(storage)?;
        self.service.wake_dispatch();
        Ok(())
    }
    fn hibernated(&self, v: &View, last: u64) -> Result<(), Error> {
        let s = &v.binding.launch.session_id;
        self.db().write_with(|tx|{
            if v.binding.account!=self.service.scope || last<v.position || view(tx,s)?.as_ref()!=Some(v) {return Ok(())}
            tx.execute("INSERT OR IGNORE INTO service_hibernated
                SELECT session,service_ends.worker,effect,? FROM service_ends JOIN link_targets ON id=effect
                WHERE session=? AND epoch=? AND service_ends.worker=? AND link_targets.worker=service_ends.worker AND action=?",
                (last,s,v.binding.epoch,&v.binding.worker,serde_json::to_vec(&Action::Hibernate)?))?;
            super::anyway::finish_hibernation(tx,v)
        }).map_err(storage)?;
        self.service.runtime.lock().unwrap().asleep.remove(s);
        self.service.wake_dispatch();
        Ok(())
    }
    fn line_closed(&self) -> Result<(), Error> {
        // Each route owns its runtime. Placed closes only this line's routes.
        let reports = std::mem::take(&mut self.service.runtime.lock().unwrap().background);
        for id in reports.into_keys() {
            self.service.changed(&id);
        }
        if self.service.db.needs_review() {
            return Ok(());
        }
        self.service
            .db
            .write_with(|tx| super::side::offline(tx, Some(&self.service.scope), None))
            .map_err(storage)?;
        self.service.steer_offline().map_err(storage)
    }
    fn background(&self, binding: &Session, worker: &str, count: Option<u32>) {
        let id = &binding.launch.session_id;
        let mut rt = self.service.runtime.lock().unwrap();
        let next = count.filter(|&n| n > 0).map(|n| (worker.to_owned(), n));
        if rt.background.get(id) == next.as_ref() {
            return;
        }
        if let Some(value) = next {
            rt.background.insert(id.clone(), value);
        } else {
            rt.background.remove(id);
        }
        drop(rt);
        self.service.changed(id);
    }
    fn worker_activity(&self, v: &View, working: bool) -> Result<(), Error> {
        let s = &v.binding.launch.session_id;
        let mut rt = self.service.runtime.lock().unwrap();
        let now = clock::Instant::now();
        let rt = &mut *rt;
        for f in [rt.prompts.get_mut(s), rt.ending.get_mut(s)]
            .into_iter()
            .flatten()
        {
            f.snapshot(working, now);
            if f.changed(now) {
                self.service.changed(s);
            }
        }
        Ok(())
    }
    fn inventory(&self, workers: &[machine_wire::WorkerSnapshot]) -> Result<(), Error> {
        if self
            .execution()
            .is_some_and(|r| r.code_only(self.route.machine()))
        {
            return Ok(());
        }
        self.service.missing(workers).map_err(storage)?;
        // A current turn can be listed before turn_started is replayed.
        // Its native turn ID need not be the service attempt ID. Use it
        // only to suppress a warning for this worker on this connection.
        let mut active = std::collections::BTreeMap::new();
        for w in workers.iter().filter(|w| {
            w.current_turn_id.is_some()
                || w.pending_prompt_count > 0
                || matches!(
                    w.state,
                    machine_wire::WorkerState::Busy | machine_wire::WorkerState::Starting
                )
                || w.native_cycle_active
                || w.native_cycle_id.is_some()
        }) {
            let s = &w.session_id;
            if let Some(id) = self
                .db()
                .read_with(|tx| {
                    let Some(v) = seen(tx, s)? else {
                        return Ok(None);
                    };
                    if v.binding.account != self.service.scope
                        || !v.accepts(w)
                        || w.last_runtime_seq < v.position
                    {
                        return Ok(None);
                    }
                    super::anyway::latest(tx, s, &v)
                })
                .map_err(storage)?
            {
                active.insert(s.clone(), id);
            }
        }
        // What it says about them depends on the line, which is back.
        let asleep = std::mem::take(&mut self.service.runtime.lock().unwrap().asleep);
        for s in asleep.into_keys() {
            self.service.changed(&s);
        }
        let mut rt = self.service.runtime.lock().unwrap();
        rt.ending.retain(|s, _| active.contains_key(s));
        rt.prompts.retain(|s, f| active.get(s) == Some(&f.id));
        for (s, id) in active {
            rt.prompts
                .entry(s)
                .or_insert_with(|| super::wait::Flight::new(id));
        }
        Ok(())
    }
    fn rejoined(&self, w: &machine_wire::WorkerSnapshot) -> Result<(), Error> {
        self.service
            .db
            .write_with(|tx| super::answers::inventory(tx, &self.service.scope, w))
            .map_err(storage)?;
        if !w.pending_permissions.is_empty() {
            self.service.notify_watchers(&w.session_id);
        }
        Ok(())
    }
    fn authority(&self) -> Arc<ac::Authority<Journal, R::Time>> {
        self.authority.clone()
    }
    fn accounts(&self, machine: &str) -> Result<Vec<String>, Error> {
        if machine != self.route.machine() {
            return Err(Error::Untrusted);
        }
        Ok(self
            .route
            .policy()
            .map(|_| self.service.scope.clone())
            .into_iter()
            .collect())
    }
    fn initial_options(
        &self,
        s: &str,
    ) -> Result<Option<serde_json::Map<String, serde_json::Value>>, Error> {
        self.service.initial_options(s).map_err(storage)
    }
    fn native_fork(&self, s: &str) -> Result<Option<machine_wire::NativeFork>, Error> {
        self.service.native_fork(s).map_err(storage)
    }
    fn before_prompt(
        &self,
        r: &Request,
        v: &View,
    ) -> Result<Option<(Self::Guard, machine_wire::CoreCommand)>, Error> {
        let guard = self.route.guard(r)?;
        Ok(self
            .service
            .prepare_option(v)?
            .map(|c| (WriteGuard(guard, None), c)))
    }
    fn admission(&self, request: &Request) -> Result<Admission, Error> {
        let candidate = self.candidate(request)?;
        let info = self.route.admission(request)?;
        if info.account != self.service.scope || info.by != candidate.by() {
            return Err(Error::Untrusted);
        }
        Ok(info)
    }
    fn preflight(&self, account: &str, attempt: &ac::Attempt) -> Result<(), Error> {
        let mut state = self.authority.state(account).map_err(|_| Error::Account)?;
        let (mut policy, now) = self.route.policy().ok_or(Error::Account)?;
        if attempt.kind == ac::Kind::Start {
            self.route.start_policy(&state, &mut policy);
        }
        let answer = ac::apply(
            &mut state,
            &policy,
            &now,
            &ac::Op::Admit {
                attempt: attempt.clone(),
            },
        );
        if attempt.kind == ac::Kind::Start {
            self.service
                .observe_automation_wait(&attempt.session, answer.as_ref().err());
            self.service
                .runtime
                .lock()
                .unwrap()
                .waiting
                .remove(&attempt.session);
            if let Err(r) = &answer {
                let reopening = state.run > 1
                    && state
                        .opened
                        .as_ref()
                        .is_some_and(|t| now.up_ms.saturating_sub(t.up_ms) < policy.first_start_ms);
                self.service.wait_for(attempt, &state, reopening, r);
            }
        }
        if attempt.kind == ac::Kind::Turn {
            self.service
                .turn_waits(attempt, &state, answer.as_ref().err());
        }
        answer.map_err(|_| Error::Account)?;
        Ok(())
    }
    fn refusals(
        &self,
        machine: &str,
        frame: &machine_wire::MachineFrame,
    ) -> Result<Vec<(String, ac::Signal)>, Error> {
        let scope = &self.service.scope;
        let Some(report) = super::account::classify(
            self,
            scope,
            self.route.machine(),
            machine,
            frame,
            super::account::Hooks {
                vault: self.service.one_sign_in(),
                crash: &|view, worker, detail, report| {
                    self.report_crash(view, worker, detail, report)?;
                    Ok(None)
                },
                lookup: &|s, w| {
                    if self.route.policy().is_none() {
                        return Ok(None);
                    }
                    self.db().read_with(|tx| {
                  let past=tx.query_row("SELECT body FROM service_past_workers WHERE session=? AND worker=?",(s,w),|r|r.get::<_,Vec<u8>>(0)).optional()?;
                  match past {Some(bytes)=>Ok(Some(serde_json::from_slice(&bytes)?)),None=>view(tx,s)}
               }).map_err(storage)
                },
                pause: &|session, worker, position| {
                    // Persist before ACK or replay advancement. Keep the key after
                    // dismissal so replay cannot recreate a reviewed pause.
                    let new = self
                        .db()
                        .write_with(|tx| {
                            Ok(tx.execute(
                                "INSERT INTO service_answer_refusals(session,worker,position)
                        VALUES(?,?,?) ON CONFLICT(session,worker,position) DO NOTHING",
                                (session, worker, position),
                            )? == 1)
                        })
                        .map_err(storage)?;
                    if new && self.service.one_sign_in() {
                        self.route.credential_refused();
                    }
                    Ok(())
                },
            },
        )?
        else {
            return Ok(Vec::new());
        };
        if report.stop_workers {
            self.route.stop_workers(scope);
        }
        let mut signal = report.signal;
        if let machine_wire::MachineFrame::Runtime {
            frame: machine_wire::Frame::WorkerEvent { session_id, .. },
        } = frame
        {
            signal.group = self.turn_group(session_id);
        }
        Ok(vec![(scope.clone(), signal)])
    }
    fn pending_report(&self) -> Result<Option<PendingReport>, Error> {
        let scope = &self.service.scope;
        self.db()
            .read_with(|tx| {
                let bytes: Option<Vec<u8>> = tx
                    .query_row(
                        "SELECT body FROM link_reports WHERE scope=? ORDER BY rowid LIMIT 1",
                        [scope],
                        |r| r.get(0),
                    )
                    .optional()?;
                bytes
                    .map(|b| Ok((scope.clone(), serde_json::from_slice(&b)?)))
                    .transpose()
            })
            .map_err(storage)
    }
    fn reported(&mut self, report: &PendingReport) -> Result<(), Error> {
        self.db()
            .write_with(|tx| {
                let deleted = tx.execute(
                    "DELETE FROM link_reports
                 WHERE rowid=(SELECT min(rowid) FROM link_reports WHERE scope=?) AND body=?",
                    (&report.0, serde_json::to_vec(&report.1)?),
                )?;
                ensure!(deleted == 1, "report changed");
                Ok(())
            })
            .map_err(storage)
    }
    fn observe(&mut self, v: &View, position: u64) -> Result<(), Error> {
        let Some(w) = &v.binding.worker else {
            return Err(Error::Stale);
        };
        self.db()
            .write_with(|tx| {
                Ok(Stream::new(&v.binding.launch.session_id, w)?.observe(tx, position)?)
            })
            .map_err(storage)
    }
    fn bind(
        &mut self,
        next: &View,
        prior: Option<&View>,
        report: Option<PendingReport>,
    ) -> Result<(), Error> {
        if next.ready.is_some() || next.start_failure.is_some() || next.exited {
            self.service
                .runtime
                .lock()
                .unwrap()
                .sent
                .remove(&next.binding.launch.session_id);
        }
        if next.binding.account != self.service.scope {
            return Err(Error::Untrusted);
        }
        self.db()
            .write_with(|tx| {
                if let Some(old) = prior
                    && old.binding.launch.provider_auth_generation
                        != next.binding.launch.provider_auth_generation
                {
                    let reg = Joined::registration_in(tx, &old.binding.launch.session_id)?;
                    let restoring = next.binding.launch.provider_auth_generation.is_some()
                        && self.service.original_google(tx, old)? == next.binding.launch.provider_auth_generation;
                    if reg.is_none_or(|reg| {
                        !restoring && self.service.pins_login(&reg)
                            && self.service.google_home(&reg.digest, old.binding.launch.provider_auth_generation)
                                .is_none_or(|home| Some(home) != next.binding.launch.provider_auth_generation)
                    }) {
                        return Err(transcript::Error::Conflict.into());
                    }
                }
                if let Some(old) = prior
                    && old.binding.epoch != next.binding.epoch
                    && let Some(w) = &old.binding.worker
                {
                    let p = Stream::new(&old.binding.launch.session_id, w)?.position(tx)?;
                    ensure!(
                        p.received == old.position && (p.observed == old.position || tx.query_row(
                          "SELECT EXISTS(SELECT 1 FROM service_missing_output WHERE session=? AND worker=? AND first=? AND last=?)",
                          (&old.binding.launch.session_id,w,old.position,p.observed), |r|r.get::<_,bool>(0))?),
                        "replay pending"
                    );
                }
                if let Some(worker) = &next.binding.worker
                    && !next.exited
                    && super::anyway::closed(tx, &next.binding.launch.session_id, worker)?
                {
                    return Err(transcript::Error::Conflict.into());
                }
                // Resolve the queued End with its own Start, including on
                // reconnect from an older ledger. A claimed End belongs to
                // the synthetic epoch and requires a fresh decision.
                if let Some(worker) = &next.binding.worker {
                    tx.execute(
                        "UPDATE service_ends SET worker=? WHERE session=? AND epoch=?
                         AND worker='unbound-start-'||epoch AND reported=0
                         AND NOT EXISTS(SELECT 1 FROM attempts WHERE attempt_id=effect)
                         AND EXISTS(SELECT 1 FROM attempts JOIN link_targets ON id=attempt_id
                             WHERE id=service_ends.target AND scope=? AND destination=service_ends.session
                             AND attempts.epoch=service_ends.epoch AND action=?)",
                        (worker,&next.binding.launch.session_id,next.binding.epoch,&next.binding.account,serde_json::to_vec(&Action::Start)?),
                    )?;
                }
                save(tx, prior, next)?;
                queue(tx, report)
            })
            .map_err(storage)?;
        if prior.is_some_and(|old| old.unreachable != next.unreachable) {
            self.service.changed(&next.binding.launch.session_id);
        }
        self.service.wake_dispatch();
        Ok(())
    }
    fn unreadable(&self, session: &str) {
        self.service.refused_by_line(session);
    }
    fn view(&self, session: &str) -> Result<Option<View>, Error> {
        if self.route.policy().is_none() {
            return Ok(None);
        }
        self.db().read_with(|tx| view(tx, session)).map_err(storage)
    }
    fn receipt(&self, id: &str) -> Result<Option<Receipt>, Error> {
        self.db()
            .read_with(|tx| receipt(tx, &self.service.scope, id))
            .map_err(storage)
    }
    fn unsent(&self, request: &Request) -> Result<Option<(View, machine_link::Hold)>, Error> {
        let a = &request.attempt;
        let claimed = {
            let rt = self.service.runtime.lock().unwrap();
            let flight = rt.prompts.get(&a.session);
            flight
                .filter(|f| f.id == a.attempt_id)
                .and_then(|f| f.claimed.clone())
        };
        // Text for a running turn has none. `stands` asks for it.
        if claimed.is_none() && !matches!(request.action, Action::Steer { .. }) {
            return Ok(None);
        }
        let (found, still) = self
            .db()
            .still_with(|tx| {
                let open: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM attempts JOIN link_targets ON id=attempt_id
                     WHERE id=? AND scope=? AND destination=? AND epoch=?
                     AND outcome IS NULL AND reviewed=0)",
                    (&a.attempt_id, &self.service.scope, &a.session, a.epoch),
                    |r| r.get(0),
                )?;
                let Some(v) = view(tx, &a.session)?.filter(|_| open) else {
                    return Ok(None);
                };
                let Some(registration) = Joined::registration_in(tx, &a.session)? else {
                    return Ok(None);
                };
                // For a prompt this only reads.
                super::automations::claim(
                    &self.service,
                    tx,
                    request,
                    ac::By::Program,
                    &registration,
                    &v.binding,
                )?;
                let closed = v.binding.account != self.service.scope
                    || !self.permitted(Some(&registration), &v)
                    || stopped(tx, &a.session, &a.attempt_id)?
                    || !super::steer::stands(tx, request, &v)?
                    || self
                        .closed_to(tx, request, &v, &a.attempt_id, claimed.as_deref())?
                        .is_some();
                Ok((!closed).then_some(v))
            })
            .map_err(storage)?;
        Ok(found.map(|v| (v, Box::new(still) as machine_link::Hold)))
    }
    fn start_for(&self, b: &Session) -> Result<Option<Receipt>, Error> {
        self.db()
            .read_with(|tx| {
                let id = start_id(tx, b)?;
                match id {
                    Some(id) => receipt(tx, &b.account, &id),
                    None => Ok(None),
                }
            })
            .map_err(storage)
    }
    fn claim(&mut self, request: &Request, v: &View) -> Result<Self::Guard, Error> {
        let candidate = self.candidate(request)?;
        let a = &request.attempt;
        if (request.action == Action::Cancel && candidate.target != v.turn)
            || (request.action == Action::Hibernate
                && candidate.target.as_deref() != Some(&v.end_epoch()))
        {
            return Err(Error::Stale);
        }
        let credential = (self.service.one_sign_in()
            && v.binding.launch.provider == "codex"
            && matches!(request.action, Action::Prompt(_)))
        .then(|| (self.service.confirmed_credential)())
        .flatten();
        let guard = self.route.guard(request)?;
        let reference = a::AttemptRef {
            attempt_id: a.attempt_id.clone(),
            session: a.session.clone(),
            epoch: a.epoch,
        };
        let mut refused = None;
        let mut found = None;
        let mut closed_to_agents = false;
        let claimed = self
            .db()
            .claim_with(
                &self.service.scope,
                &candidate.actor,
                Some(&candidate.item),
                &reference,
                |tx, assigned| {
                    if assigned != a || view(tx, &a.session)?.as_ref() != Some(v) {
                        refused = Some(Error::Unclaimed);
                        anyhow::bail!("stale preview");
                    }
                    let registration = Joined::registration_in(tx, &a.session)?;
                    if !self.permitted(registration.as_ref(), v) {
                        refused = Some(Error::Untrusted);
                        anyhow::bail!("launch provider not admitted");
                    }
                    if request.action == Action::Start
                        && candidate.by != account_authority::By::Person
                        && v.binding.worker.is_none()
                        && let Some(reg) = &registration
                        && self
                            .service
                            .refuses_first_start(tx, &a.session, reg)?
                            .is_some()
                    {
                        closed_to_agents = true;
                        refused = Some(Error::Busy);
                        anyhow::bail!("account closed to agents");
                    }
                    if let Some((account, number)) = &credential
                        && *account == v.binding.launch.provider_account_id
                    {
                        super::renewed::sent(tx, v, &a.attempt_id, *number)?;
                    }
                    super::steer::claim(tx, request, v)?;
                    super::side::claim(tx, request)?;
                    super::linked::claim(tx, request, candidate.by)?;
                    super::automations::claim(
                        &self.service,
                        tx,
                        request,
                        candidate.by,
                        registration.as_ref().context("missing session")?,
                        &v.binding,
                    )?;
                    if matches!(request.action, Action::Start | Action::Prompt(_)) {
                        crate::execution::go_on(tx, &a.session)?;
                        tx.execute(
                            "INSERT INTO agent_call_wait SELECT ?,? WHERE EXISTS(
                            SELECT 1 FROM agent_calls WHERE child=? AND state='open')",
                            (&a.attempt_id, (self.service.now)(), &a.session),
                        )?;
                    }
                    if let Some((why, text)) =
                        self.closed_to(tx, request, v, &candidate.item, None)?
                    {
                        refused = Some(why);
                        anyhow::bail!(text);
                    }
                    if matches!(request.action, Action::Prompt(_)) {
                        super::options::confirmed(tx, v)?;
                        found = Some(Claimed {
                            options: super::options::saved(tx, &a.session)?,
                        });
                    }
                    if v.binding.launch.provider == super::direct::PROVIDER {
                        ensure!(
                            !matches!(request.action, Action::Steer { .. } | Action::Wrap { .. }),
                            "direct send required"
                        );
                        if matches!(request.action, Action::Prompt(_)) {
                            self.service.take_direct(
                                &candidate.item,
                                a,
                                v.binding.worker.as_deref(),
                            )?;
                        }
                    }
                    tx.execute(
                        "INSERT INTO link_targets(id,worker,action,turn) VALUES(?,?,?,?)",
                        params![
                            a.attempt_id,
                            v.binding.worker,
                            serde_json::to_vec(&request.action)?,
                            candidate.target
                        ],
                    )?;
                    Ok(())
                },
            )
            .map_err(|error| refused.unwrap_or_else(|| storage(error)));
        if closed_to_agents {
            let mut rt = self.service.runtime.lock().unwrap();
            rt.closed_to_agents
                .insert(a.session.clone(), a.attempt_id.clone());
        }
        claimed?;
        if matches!(request.action, Action::Prompt(_) | Action::Hibernate) {
            let mut rt = self.service.runtime.lock().unwrap();
            if matches!(request.action, Action::Prompt(_)) {
                rt.credentials.remove(&a.session);
            }
            let sent = if request.action == Action::Hibernate {
                &mut rt.ending
            } else {
                &mut rt.prompts
            };
            let mut flight = super::wait::Flight::new(a.attempt_id.clone());
            flight.claimed = found.map(Arc::new);
            sent.insert(a.session.clone(), flight);
        }
        if request.action == Action::Start && self.service.recovered.is_some() {
            self.service.runtime.lock().unwrap().sent.insert(
                a.session.clone(),
                (a.attempt_id.clone(), clock::Instant::now()),
            );
        }
        Ok(WriteGuard(guard, candidate.first_byte))
    }
    fn settle(
        &mut self,
        a: &a::Attempt,
        outcome: &a::Outcome,
        proof: &str,
        report: Option<PendingReport>,
    ) -> Result<(), Error> {
        let again = self.service.owed_again(a, outcome).map_err(storage)?;
        let outcome = again.as_ref().unwrap_or(outcome);
        let person_only = self.service.registration(&a.session).map_or(true, |reg| {
            self.service.person_only(&reg.provider, Some(&reg.digest))
        });
        self.db()
            .settle_with(&self.service.scope, a, outcome, |tx, _| {
                super::calls_notice::outcome(tx, a, outcome, (self.service.now)())?;
                if again.is_some() {
                    Joined::owe_again(tx, a, (self.service.now)())?;
                }
                if matches!(outcome, a::Outcome::NotWritten(_)) {
                    super::steer::refused(tx, &a.attempt_id)?;
                    super::side::refused(tx, &a.attempt_id)?;
                    tx.execute(
                        "UPDATE service_links SET carrier=NULL WHERE session=? AND carrier=?",
                        (&a.session, &a.attempt_id),
                    )?;
                }
                // A proven unhanded launch has no worker to wait for.
                if matches!(outcome, a::Outcome::NotWritten(_))
                    && let Some(r) = receipt(tx, &self.service.scope, &a.attempt_id)?
                    && r.request.action == Action::Start
                {
                    if !person_only {
                        Joined::start_unsent(tx, a, (self.service.now)())?;
                    }
                    if let Some(old) = view(tx, &a.session)?
                        && old.binding.epoch == a.epoch
                        && !old.exited
                        && let Some(id) = super::anyway::late_worker(tx, &old)?
                        && old.unreachable
                    {
                        super::anyway::close(tx, &a.session, &id, &old, false)?;
                    } else {
                        close_unstarted(tx, a)?;
                    }
                }
                // The first proof and report commit together. The authority
                // may already have consumed the report when settlement repeats.
                let proved: bool = tx.query_row(
                    "SELECT proof IS NOT NULL FROM link_targets WHERE id=? AND reviewed=0",
                    [&a.attempt_id],
                    |r| r.get(0),
                )?;
                if proved {
                    return Ok(());
                }
                tx.execute(
                    "UPDATE link_targets SET proof=? WHERE id=?",
                    (proof, &a.attempt_id),
                )?;
                // The healthy snapshot may have won the race with this reply.
                if tx.execute(
                    "DELETE FROM service_end_returns WHERE session=? AND effect=?",
                    (&a.session, &a.attempt_id),
                )? == 1
                    && let Some(v) = view(tx, &a.session)?
                    && !v.exited
                    && !v.unreachable
                    && !v.crashed
                    && !v.worker_fault
                {
                    super::anyway::withdraw_missing(tx, &v, &a.attempt_id)?;
                }
                queue(tx, report)
            })
            .map_err(storage)?;
        self.service.wake_dispatch();
        Ok(())
    }
    fn confirm_review(&mut self, a: &a::Attempt, report: PendingReport) -> Result<(), Error> {
        self.db()
            .write_with(|tx| {
                let r =
                    receipt(tx, &self.service.scope, &a.attempt_id)?.context("missing attempt")?;
                ensure!(
                    &r.request.attempt == a
                        && matches!(r.outcome, a::Outcome::Unknown(_))
                        && !r.reviewed,
                    "stale review"
                );
                tx.execute(
                    "UPDATE link_targets SET reviewed=1 WHERE id=?",
                    [&a.attempt_id],
                )?;
                queue(tx, Some(report))
            })
            .map_err(storage)
    }
    fn keep(&mut self, raw: &str) -> Result<(), Error> {
        // A negative reply allows another explicit End, never Resume.
        // A stale reply cannot make a later End eligible.
        if let Ok(machine_wire::MachineFrame::Runtime {
            frame:
                machine_wire::Frame::CommandAck {
                    session_id,
                    command_id,
                    accepted: false,
                    ..
                },
        }) = machine_wire::decode_from(machine_wire::FromPeer::Machine, raw)
        {
            let mut rt = self.service.runtime.lock().unwrap();
            if rt
                .ending
                .get(&session_id)
                .is_some_and(|f| f.id == command_id)
            {
                rt.ending.remove(&session_id);
                self.service.changed(&session_id);
            }
            if rt
                .prompts
                .get(&session_id)
                .is_some_and(|f| f.id == command_id)
            {
                rt.prompts.remove(&session_id);
                self.service.changed(&session_id);
            }
        }
        self.db()
            .write_with(|tx| {
                if Joined::forgotten(tx, raw)? {
                    return Ok(());
                }
                tx.execute("INSERT INTO link_private VALUES(?)", [raw])?;
                Ok(())
            })
            .map_err(storage)
    }
    fn duplicate(&self, s: &Source<'_>) -> Result<bool, Error> {
        self.db()
            .write_with(|tx| {
                Ok(Stream::new(s.session, s.epoch)?
                    .receive_report(tx, s.raw.into(), s.position, false)?
                    .received
                    >= s.position)
            })
            .map_err(storage)
    }
    fn commit_with(
        &mut self,
        s: Source<'_>,
        prior: &View,
        next: &View,
        written: Option<&a::Attempt>,
        report: Option<PendingReport>,
    ) -> Result<(), Error> {
        let evidence = command_evidence(self.db(), &self.service.scope, &s, prior)?;
        let apply = |tx: &Transaction<'_>| {
            let stream = Stream::new(s.session, s.epoch)?;
            // Even malformed reports consume their exact position. Never
            // authorize an effect from them, including after a decoder upgrade.
            let invalid = s
                .event
                .is_some_and(|e| super::body::Body::from_wire(e).is_err());
            stream.receive_report(tx, s.raw.into(), s.position, invalid)?;
            if view(tx, s.session)?.is_some_and(|current| {
                current.binding == next.binding && current.position >= s.position
            }) {
                return Ok(());
            }
            if invalid {
                flag_invalid(tx, s.session, s.epoch, s.position)?;
                let mut unchanged = prior.clone();
                unchanged.position = s.position;
                return save(tx, Some(prior), &unchanged);
            }
            if matches!(evidence, Evidence::Unbound) {
                flag(tx, s.session, s.epoch, s.position)?;
                let mut unchanged = prior.clone();
                unchanged.position = s.position;
                return save(tx, Some(prior), &unchanged);
            }
            if self.service.offers.usage {
                super::usage::record(tx, &s, prior, (self.service.now)())?;
            }
            super::steer::event(tx, &s, prior, (self.service.now)())?;
            save(tx, Some(prior), next)?;
            if next.unreachable {
                super::anyway::finish_hibernation(tx, next)?;
            }
            if let Evidence::Returned(a) = &evidence {
                check_source(tx, a, s.epoch)?;
                tx.execute(
                    "UPDATE link_targets SET proof=? WHERE id=?",
                    (UNDELIVERED, &a.attempt_id),
                )?;
                return queue(
                    tx,
                    Some((
                        self.service.scope.clone(),
                        ac::Report {
                            session: a.session.clone(),
                            id: a.attempt_id.clone(),
                            number: a.number,
                            what: ac::Reported::NotWritten,
                        },
                    )),
                );
            }
            queue(tx, report)
        };
        if let Some((attempt, outcome)) =
            super::steer::proof(self.db(), &self.service.scope, &s, prior).map_err(storage)?
        {
            self.db()
                .settle_with(&self.service.scope, &attempt, &outcome, |tx, _| apply(tx))
                .map_err(storage)
        } else if let Evidence::Returned(a) = &evidence {
            let outcome = a::Outcome::NotWritten(a::NotWritten {
                tag: a::NotWrittenTag::NotWritten,
                proof: UNDELIVERED.into(),
            });
            let again = self.service.owed_again(a, &outcome).map_err(storage)?;
            let outcome = again.clone().unwrap_or(outcome);
            self.db()
                .settle_with(&self.service.scope, a, &outcome, |tx, _| {
                    super::calls_notice::outcome(tx, a, &outcome, (self.service.now)())?;
                    if again.is_some() {
                        Joined::owe_again(tx, a, (self.service.now)())?;
                    }
                    apply(tx)
                })
                .map_err(storage)
        } else if let Some(a) = written.filter(|_| !matches!(evidence, Evidence::Unbound)) {
            let outcome = a::Outcome::Written(a::Written {
                tag: a::WrittenTag::Written,
            });
            self.db()
                .settle_with(&self.service.scope, a, &outcome, |tx, _| {
                    super::calls_notice::outcome(tx, a, &outcome, (self.service.now)())?;
                    apply(tx)
                })
                .map_err(storage)
        } else {
            self.db().write_with(apply).map_err(storage)
        }?;
        if next.exited || next.turn.is_some() {
            let mut rt = self.service.runtime.lock().unwrap();
            rt.prompts.remove(s.session);
            if next.exited {
                rt.ending.remove(s.session);
            }
        }
        if s.event.is_some_and(super::dispatch::chunk) {
            self.service.chunks.notify_one();
        } else {
            self.service.wake_dispatch();
        }
        Ok(())
    }
    fn page(&self, session: &str, cursor: &str) -> Result<a::Page, Error> {
        let after = if cursor.is_empty() {
            0
        } else {
            cursor.parse().map_err(|_| Error::Cursor)?
        };
        self.db()
            .read_with(|tx| {
                let v = view(tx, session)?.context("no binding")?;
                let w = v.binding.worker.context("no worker")?;
                let page = Stream::new(session, &w)?.page(tx, after, 64)?;
                let mut cursor = after;
                let mut events = Vec::new();
                for event in page.events {
                    cursor = event.sequence();
                    if event.is_opaque() {
                        continue;
                    }
                    let mut value: serde_json::Value = serde_json::from_str(event.raw())?;
                    value["frame"]
                        .as_object_mut()
                        .context("broken frame")?
                        .remove("runtime_seq");
                    events.push(a::WorkerEvent {
                        tag: a::WorkerEventTag::WorkerEvent,
                        payload: value.to_string(),
                    });
                }
                Ok(a::Page {
                    events,
                    cursor: cursor.to_string(),
                })
            })
            .map_err(storage)
    }
}

#[cfg(test)]
#[path = "claim_isolation.rs"]
mod claim_isolation;

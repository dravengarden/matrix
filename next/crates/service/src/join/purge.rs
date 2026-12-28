//! Permanent deletion. A person removes sessions from the Trash for good, each
//! with the sessions it started, in one commit. Its ID stays reserved, so no
//! late frame, repeated call or new session can bring it back. Whatever may
//! still be at work or needs a decision keeps the session where it is.
use super::*;
use rusqlite::{OptionalExtension, Transaction};
use std::collections::{BTreeMap, BTreeSet};

const DAY_MS: u64 = 86_400_000;
/// What a person sees before they choose something else.
const DAYS: u64 = 30;
/// Reserved like a session ID, so an older release can read it. Its number is
/// the time from which sessions wait: nothing goes before a person could see it.
const FLOOR: &str = "trash-waits-from-";
/// The transcript itself. A copy can still need the part it began with.
const TRANSCRIPT: [&str; 6] = [
    "service_frames",
    "transcript_numbers",
    "transcript_opaque",
    "transcript_events",
    "transcript_streams",
    "transcript_heads",
];
/// Content as it came from the Machine, and records without any reference to
/// an upload. None of them can keep one alive.
const NO_UPLOADS: [&str; 6] = [
    "service_uploads",
    "service_late_events",
    "link_private",
    "link_targets",
    "link_views",
    "work_events",
];

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_deletions(session TEXT PRIMARY KEY,machine TEXT,tree TEXT,
         source TEXT,before INTEGER,archive INTEGER NOT NULL DEFAULT 0,cleaned INTEGER NOT NULL) STRICT;
         CREATE TABLE IF NOT EXISTS service_trash_policy(id INTEGER PRIMARY KEY CHECK(id=1),
         revision INTEGER NOT NULL,days INTEGER NOT NULL,operation TEXT NOT NULL) STRICT;",
    )?;
    Ok(())
}

/// Never again a session. The names of abandoned checkouts are kept there too.
pub(super) fn deleted(tx: &Transaction<'_>, session: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM service_tree_names WHERE name=?1)
         AND NOT EXISTS(SELECT 1 FROM service_sessions WHERE session=?1)",
        [session],
        |r| r.get(0),
    )?)
}

/// The last position of a deleted session which a copy still shows.
pub(super) fn archive(tx: &Transaction<'_>, session: &str) -> Result<Option<u64>> {
    Ok(tx
        .query_row(
            "SELECT archive FROM service_deletions WHERE session=? AND archive>0",
            [session],
            |r| r.get(0),
        )
        .optional()?)
}

/// Why a session cannot go. `lasting` waits for a person, not for the Machine.
pub(super) struct Obstacle {
    pub lasting: bool,
    pub reason: String,
}

fn exists(tx: &Transaction<'_>, sql: &str, session: &str) -> Result<bool> {
    Ok(tx.query_row(&format!("SELECT EXISTS({sql})"), [session], |r| r.get(0))?)
}

fn actors(session: &str) -> [String; 4] {
    ["session", "end", "steer", "aside"].map(|kind| format!("{kind}:{session}"))
}

/// An attempt whose result nobody knows and no person has looked at.
fn unknown(tx: &Transaction<'_>, session: &str) -> Result<bool> {
    let mut rows = tx.prepare(
        "SELECT a.outcome,t.action FROM attempts a LEFT JOIN link_targets t ON t.id=a.attempt_id
         WHERE a.destination=? AND coalesce(t.reviewed,0)=0
         AND NOT EXISTS(SELECT 1 FROM service_end e WHERE e.attempt=a.attempt_id)",
    )?;
    let mut rows = rows.query([session])?;
    while let Some(row) = rows.next()? {
        let Some(outcome) = row.get::<_, Option<Vec<u8>>>(0)? else {
            return Ok(true);
        };
        if !matches!(a::decode::<a::Outcome>(&outcome)?, a::Outcome::Unknown(_)) {
            continue;
        }
        let action = row
            .get::<_, Option<Vec<u8>>>(1)?
            .map(|bytes| serde_json::from_slice::<machine_link::Action>(&bytes))
            .transpose()?;
        // The end of the worker answers a start and an end. Additions and side
        // questions have a state of their own.
        if matches!(action, None | Some(machine_link::Action::Prompt(_))) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Uploads are named by their digest, wherever a record mentions one.
fn digests(text: &[u8], found: &mut BTreeSet<String>) {
    for run in text.split(|b| !matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        if run.len() == 64
            && let Ok(digest) = std::str::from_utf8(run)
        {
            found.insert(digest.to_owned());
        }
    }
}

/// All digests in these rows of a table.
fn mentioned(
    tx: &Transaction<'_>,
    table: &ledger::Table,
    session: Option<&str>,
    found: &mut BTreeSet<String>,
) -> Result<()> {
    let filter = if session.is_some() {
        " WHERE session=?1"
    } else {
        ""
    };
    let mut rows = tx.prepare(&format!("SELECT * FROM \"{}\"{filter}", table.name))?;
    let mut rows = rows.query(rusqlite::params_from_iter(session))?;
    while let Some(row) = rows.next()? {
        for column in 0..table.columns.len() {
            use rusqlite::types::ValueRef;
            if let ValueRef::Text(bytes) | ValueRef::Blob(bytes) = row.get_ref(column)? {
                digests(bytes, found);
            }
        }
    }
    Ok(())
}

fn refers(table: &ledger::Table) -> bool {
    !NO_UPLOADS.contains(&table.name.as_str()) && !TRANSCRIPT.contains(&table.name.as_str())
}

/// Everything in the attached tables that belongs to this session alone.
fn remove(tx: &Transaction<'_>, tables: &[ledger::Table], session: &str) -> Result<()> {
    // They find what is theirs through rows that go below.
    let first = ["hidden_calls", "service_handoffs"];
    let (early, rest): (Vec<_>, Vec<_>) = tables
        .iter()
        .partition(|t| first.contains(&t.name.as_str()));
    for table in early.into_iter().chain(rest) {
        let own = |column: &str| table.columns.iter().any(|c| c == column);
        let name = &table.name;
        let sql = match name.as_str() {
            "service_deletions" => continue,
            name if TRANSCRIPT.contains(&name) => continue,
            "link_targets" => "id IN (SELECT attempt_id FROM attempts WHERE destination=?1)",
            "service_reasked" => "answer IN (SELECT attempt_id FROM attempts WHERE destination=?1)",
            "agent_call_wait" => {
                "attempt IN (SELECT attempt_id FROM attempts WHERE destination=?1)"
            }
            "service_checkpoints" if !own("session") => {
                "effect IN (SELECT attempt_id FROM attempts WHERE destination=?1)"
            }
            "service_invalid_events" => {
                "NOT EXISTS(SELECT 1 FROM service_unbound WHERE id=issue AND session<>?1)"
            }
            "agent_calls" => "caller=?1 OR child=?1",
            "hidden_calls" => "call IN (SELECT call FROM agent_calls WHERE caller=?1 OR child=?1)",
            "child_positions" => "session=?1 OR child=?1",
            "service_links" | "service_continuations" => "session=?1 OR source=?1",
            // The source can then be continued again.
            "service_handoffs" if tables.iter().any(|t| t.name == "service_continuations") => {
                "session=?1 OR session IN (SELECT source FROM service_continuations WHERE session=?1)"
            }
            "push_queue" => {
                "json_valid(CAST(body AS TEXT)) AND json_extract(CAST(body AS TEXT),'$.session')=?1"
            }
            "link_private" => {
                "instr(raw,?1) AND json_valid(raw) AND (json_extract(raw,'$.frame.session_id')=?1
                 OR json_extract(raw,'$.frame.worker.session_id')=?1)"
            }
            _ if own("session") => "session=?1",
            _ => continue,
        };
        tx.execute(&format!("DELETE FROM \"{name}\" WHERE {sql}"), [session])?;
    }
    let orders = tx
        .prepare("SELECT name,keys FROM service_orders WHERE instr(keys,?)")?
        .query_map([session], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<Vec<(String, String)>>>()?;
    for (name, keys) in orders {
        let mut keys: Vec<String> = serde_json::from_str(&keys)?;
        keys.retain(|key| key != session && key.strip_prefix("session:") != Some(session));
        tx.execute(
            "UPDATE service_orders SET keys=? WHERE name=?",
            (serde_json::to_string(&keys)?, name),
        )?;
    }
    Ok(())
}

/// Keep only what is before this position. Zero keeps nothing.
fn trim(tx: &Transaction<'_>, session: &str, before: u64) -> Result<()> {
    tx.execute(
        "DELETE FROM service_frames WHERE session=? AND position>=?",
        (session, before),
    )?;
    for sql in [
        "DELETE FROM transcript_numbers WHERE session=?",
        "DELETE FROM transcript_opaque WHERE session=?",
        "DELETE FROM transcript_events WHERE session=? AND NOT EXISTS(SELECT 1 FROM service_frames f
         WHERE f.session=transcript_events.session AND f.epoch=transcript_events.epoch AND f.seq=transcript_events.seq)",
        "DELETE FROM transcript_streams WHERE session=? AND NOT EXISTS(SELECT 1 FROM transcript_events e
         WHERE e.session=transcript_streams.session AND e.epoch=transcript_streams.epoch)",
        "DELETE FROM transcript_heads WHERE session=? AND NOT EXISTS(SELECT 1 FROM transcript_events e
         WHERE e.session=transcript_heads.session AND e.epoch=transcript_heads.epoch)",
        // Nothing of a deleted session is ever read again as new.
        "UPDATE transcript_heads SET applied=received WHERE session=?",
    ] {
        tx.execute(sql, [session])?;
    }
    Ok(())
}

/// What the remaining copies show of deleted sessions, through all of them.
fn needed(tx: &Transaction<'_>) -> Result<BTreeMap<String, u64>> {
    let mut open = tx
        .prepare(
            "SELECT source,before FROM service_forks f JOIN service_sessions USING(session)
             WHERE NOT EXISTS(SELECT 1 FROM service_cleared c WHERE c.session=f.session AND c.position>0)",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<Vec<(String, u64)>>>()?;
    let mut result = BTreeMap::new();
    while let Some((session, before)) = open.pop() {
        let edge: Option<(Option<String>, Option<u64>)> = tx
            .query_row(
                "SELECT source,before FROM service_deletions WHERE session=?",
                [&session],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some(edge) = edge else { continue };
        let first = !result.contains_key(&session);
        let end = result.entry(session).or_insert(0);
        *end = before.max(*end);
        if let (true, (Some(source), Some(before))) = (first, edge) {
            open.push((source, before));
        }
    }
    Ok(result)
}

/// Drop what no copy shows any more, and records that have nothing left to say.
fn settle(tx: &Transaction<'_>) -> Result<()> {
    let needed = needed(tx)?;
    let rows = tx
        .prepare("SELECT session,archive FROM service_deletions")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<Vec<(String, u64)>>>()?;
    for (session, kept) in rows {
        let end = needed.get(&session).copied().unwrap_or(0).min(kept);
        if end < kept {
            trim(tx, &session, end)?;
            tx.execute(
                "UPDATE service_deletions SET archive=? WHERE session=?",
                (end, &session),
            )?;
        }
    }
    tx.execute(
        "DELETE FROM service_deletions WHERE archive=0 AND cleaned=1",
        [],
    )?;
    Ok(())
}

fn floor(tx: &Transaction<'_>) -> Result<Option<u64>> {
    let name: Option<String> = tx
        .query_row(
            "SELECT name FROM service_tree_names WHERE substr(name,1,?)=? LIMIT 1",
            (FLOOR.len(), FLOOR),
            |r| r.get(0),
        )
        .optional()?;
    name.map(|n| Ok(n[FLOOR.len()..].parse()?)).transpose()
}

fn retention(tx: &Transaction<'_>) -> Result<Retention> {
    Ok(tx
        .query_row(
            "SELECT revision,days FROM service_trash_policy WHERE id=1",
            [],
            |r| {
                Ok(Retention {
                    revision: r.get(0)?,
                    days: r.get(1)?,
                })
            },
        )
        .optional()?
        .unwrap_or(Retention {
            revision: 0,
            days: DAYS,
        }))
}

fn gone(tx: &Transaction<'_>, session: &str) -> Result<GoneItem> {
    let edge: Option<(Option<String>, Option<u64>)> = tx
        .query_row(
            "SELECT source,before FROM service_deletions WHERE session=? AND archive>0",
            [session],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(GoneItem {
        session: session.into(),
        archived: edge.is_some(),
        forked: match edge {
            Some((Some(session), Some(before))) => Some(Forked { session, before }),
            _ => None,
        },
    })
}

/// What the Machine still has of a deleted session.
pub(crate) struct Remains {
    pub session: String,
    pub machine: String,
    pub tree: Option<String>,
}

/// Deletions of the last minutes, and whether they were looked at again.
pub(super) type Fresh = Arc<std::sync::Mutex<BTreeMap<String, (std::time::Instant, bool)>>>;
/// No request that began before the deletion takes this long.
const LATE: std::time::Duration = std::time::Duration::from_secs(600);

type Seen = (String, u64, Value);

impl Joined {
    fn erases(&self) -> bool {
        self.offers.delete_permanently || self.offers.empty_trash
    }

    pub(super) fn obstacle(
        &self,
        tx: &Transaction<'_>,
        s: &str,
        cursor: &Value,
        with: &BTreeSet<String>,
    ) -> Result<Option<Obstacle>> {
        let stop = |lasting, reason: &str| {
            Ok(Some(Obstacle {
                lasting,
                reason: reason.into(),
            }))
        };
        if let Err(error) = self.check_rest(tx, s, cursor) {
            let text = error.to_string();
            let reason = text
                .strip_prefix("not accepted: ")
                .context("rest unknown")?;
            return stop(cursor["phase"] == "uncertain", reason);
        }
        // A worker that was never bound has no process.
        if machine::view(tx, s)?.is_some_and(|v| !v.exited && v.binding.worker.is_some())
            || exists(
                tx,
                "SELECT 1 FROM service_runs WHERE session=? AND exited=0 AND worker IS NOT NULL",
                s,
            )?
        {
            return stop(false, "its worker is still ending, try again");
        }
        if cursor["queue"].as_array().is_none_or(|q| !q.is_empty())
            || !cursor["current"].is_null()
            || exists(tx, "SELECT 1 FROM service_idle_queue WHERE session=?", s)?
        {
            return stop(
                true,
                "prompts are waiting, restore it and withdraw them first",
            );
        }
        if unknown(tx, s)?
            || machine::pending_review(tx, s)?.is_some()
            || exists(
                tx,
                "SELECT 1 FROM service_steers s LEFT JOIN link_targets t ON t.id=s.effect
                 WHERE s.session=? AND s.state='unclear' AND coalesce(t.reviewed,0)=0",
                s,
            )?
            || exists(
                tx,
                "SELECT 1 FROM side_questions s LEFT JOIN link_targets t ON t.id=s.effect
                 WHERE s.session=? AND s.state NOT IN ('waiting','pending','answered','refused')
                 AND coalesce(t.reviewed,0)=0",
                s,
            )?
        {
            return stop(true, "an outcome is unknown, review it first");
        }
        if crate::execution::reserved_in(tx, s)? {
            return stop(
                true,
                "its commands ran on another Machine, that is not cleaned up yet",
            );
        }
        for actor in actors(s) {
            if exists(
                tx,
                "SELECT 1 FROM deliveries WHERE recipient=? AND consumed IS NULL
                 AND (parked=1 OR json_extract(CAST(payload AS TEXT),'$.tag')<>'timer')",
                &actor,
            )? {
                return stop(false, "an input is still being handled, try again");
            }
        }
        for (sql, reason) in [
            (
                "SELECT 1 FROM service_steers WHERE session=? AND state IN ('waiting','sending')",
                "an addition to a turn has no outcome yet, try again",
            ),
            (
                "SELECT 1 FROM side_questions WHERE session=? AND state IN ('waiting','pending')",
                "a side question has no answer yet, try again",
            ),
            (
                "SELECT 1 FROM service_retired WHERE session=? AND pending=1",
                "a command is still being settled, try again",
            ),
            (
                "SELECT 1 FROM agent_calls WHERE state='open' AND (caller=?1 OR child=?1)",
                "a call between sessions is still open",
            ),
            (
                "SELECT 1 FROM link_reports WHERE instr(CAST(body AS TEXT),'\"'||?||'\"')",
                "its account has not heard the last result yet, try again",
            ),
        ] {
            if exists(tx, sql, s)? {
                return stop(false, reason);
            }
        }
        // A result that the caller has not read would be lost for it.
        let callers = tx
            .prepare(
                "SELECT DISTINCT c.caller FROM agent_calls c WHERE c.child=? AND (c.notice='owed'
                 OR (c.notice='queued' AND NOT EXISTS(SELECT 1 FROM service_ops o LEFT JOIN attempts a ON a.attempt_id=o.attempt
                 LEFT JOIN service_dropped d ON d.session=o.session AND d.id=o.id
                 WHERE o.session=c.caller AND o.id='command:notice:'||c.call AND (a.outcome IS NOT NULL OR d.id IS NOT NULL))))",
            )?
            .query_map([s], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        if callers.iter().any(|caller| !with.contains(caller)) {
            return stop(
                false,
                "the session that asked for its result has not read it yet",
            );
        }
        let copies = tx
            .prepare(
                "SELECT f.session FROM service_forks f JOIN service_sessions USING(session) WHERE f.source=?",
            )?
            .query_map([s], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        for copy in copies.iter().filter(|copy| !with.contains(*copy)) {
            // Its first worker still reads the conversation and worktree of this one.
            if clearing::position(tx, copy)? == 0
                && machine::view(tx, copy)?.is_none_or(|v| v.thread_id().is_none())
            {
                return stop(false, "a copy of it has not started yet");
            }
        }
        Ok(None)
    }

    /// The session and all that it started. One outside of Trash keeps them all.
    fn family(tx: &Transaction<'_>, root: &str) -> Result<Vec<String>> {
        let mut found = vec![root.to_owned()];
        let mut next = 0;
        while let Some(parent) = found.get(next).cloned() {
            next += 1;
            let children = tx
                .prepare("SELECT DISTINCT child FROM agent_calls WHERE caller=? ORDER BY child")?
                .query_map([parent], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?;
            for child in children {
                ensure!(
                    manage::trashed(tx, &child)?.is_some(),
                    "not accepted: a session it started is not in Trash, move that one first"
                );
                if !found.contains(&child) {
                    found.push(child);
                }
            }
        }
        Ok(found)
    }

    /// `who` is a person, or nobody for the end of the waiting time.
    fn erase_one(&self, who: Option<&Principal>, root: &str, since: u64) -> Result<Vec<String>> {
        ensure!(!self.db.needs_review(), "review required");
        if self.db.read_with(|tx| deleted(tx, root))? {
            return Ok(vec![root.to_owned()]);
        }
        let family = self.db.read_with(|tx| {
            ensure!(
                Self::registration_in(tx, root)?.is_some(),
                "not accepted: unknown session"
            );
            Self::family(tx, root)
        })?;
        let mut seen: Vec<Seen> = Vec::new();
        for s in &family {
            if let Some(who) = who {
                self.check_person(who, s)
                    .context("not accepted: person required")?;
            }
            let (revision, state) = self.latest(s)?;
            seen.push((s.clone(), revision, state["cursor"].clone()));
        }
        let with: BTreeSet<String> = family.iter().cloned().collect();
        let all: Vec<String> = family.iter().flat_map(|s| actors(s)).collect();
        self.db.erase_with(&all, |tx, tables| {
            ensure!(
                manage::trashed(tx, root)? == Some(since),
                "not accepted: it is no longer in Trash as it was shown"
            );
            ensure!(Self::family(tx, root)? == family, BUSY);
            for (s, revision, cursor) in &seen {
                Self::check_revision(tx, s, *revision)?;
                if let Some(o) = self.obstacle(tx, s, cursor, &with)? {
                    bail!("not accepted: {}", o.reason)
                }
            }
            let mut uploads = BTreeSet::new();
            for s in &family {
                let own = |t: &&ledger::Table| t.columns.iter().any(|c| c == "session");
                for table in tables.iter().filter(|t| refers(t)).filter(own) {
                    mentioned(tx, table, Some(s), &mut uploads)?;
                }
                self.mark(tx, tables, s)?;
                remove(tx, tables, s)?;
            }
            settle(tx)?;
            self.drop_uploads(tx, tables, uploads)
        })?;
        let mut fresh = self.erased.lock().expect("fresh deletions");
        for s in &family {
            fresh.insert(s.clone(), (std::time::Instant::now(), false));
            self.changed(s);
        }
        Ok(family)
    }

    /// The reserved ID and what is still to do for it, before its rows go.
    fn mark(&self, tx: &Transaction<'_>, tables: &[ledger::Table], s: &str) -> Result<()> {
        let reg = Self::registration_in(tx, s)?.context("unknown session")?;
        tx.execute("INSERT OR IGNORE INTO service_tree_names VALUES(?)", [s])?;
        let place: Option<(String, String)> = tx
            .query_row(
                "SELECT machine,name FROM service_projects JOIN service_worktrees USING(session) WHERE session=?",
                [s],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (machine, tree) = match place {
            Some((machine, tree)) => (Some(machine), Some(tree)),
            None if tables.iter().any(|t| t.name == "service_routes") => (
                tx.query_row(
                    "SELECT machine FROM service_routes WHERE scope=?",
                    [reg.account().unwrap_or(&self.original)],
                    |r| r.get(0),
                )
                .optional()?,
                None,
            ),
            None => (None, None),
        };
        let edge: Option<(String, u64)> = if clearing::position(tx, s)? > 0 {
            None
        } else {
            tx.query_row(
                "SELECT source,before FROM service_forks WHERE session=?",
                [s],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
        };
        // `settle` takes away what no copy needs.
        let end: u64 = tx.query_row(
            "SELECT coalesce(max(position),0)+1 FROM service_frames WHERE session=?",
            [s],
            |r| r.get(0),
        )?;
        let (source, before) = edge.unzip();
        tx.execute(
            "INSERT INTO service_deletions VALUES(?,?,?,?,?,?,?)",
            (s, &machine, tree, source, before, end, machine.is_none()),
        )?;
        Ok(())
    }

    /// Only uploads that nothing else names. A command that would name one
    /// again checks in its own commit that it is still there.
    fn drop_uploads(
        &self,
        tx: &Transaction<'_>,
        tables: &[ledger::Table],
        uploads: BTreeSet<String>,
    ) -> Result<()> {
        let mut left = BTreeSet::new();
        for digest in uploads {
            if exists(tx, "SELECT 1 FROM service_uploads WHERE digest=?", &digest)? {
                left.insert(digest);
            }
        }
        if left.is_empty() {
            return Ok(());
        }
        let mut used = BTreeSet::new();
        for table in tables.iter().filter(|t| refers(t)) {
            mentioned(tx, table, None, &mut used)?;
        }
        for digest in left.difference(&used) {
            tx.execute("DELETE FROM service_uploads WHERE digest=?", [digest])?;
        }
        Ok(())
    }

    fn trash_state(&self, gone: Vec<GoneItem>, kept: Vec<KeptItem>) -> Result<TrashState> {
        Ok(TrashState {
            gone,
            kept,
            retention: self
                .offers
                .empty_trash
                .then(|| self.db.read_with(retention))
                .transpose()?,
        })
    }

    pub(crate) fn trash_waits(&self) -> Result<TrashState> {
        self.trash_state(vec![], vec![])
    }

    pub(crate) fn trash_change(&self, caller: &Caller, ask: &TrashAsk) -> Result<TrashState> {
        let Caller::Person { subject } = caller else {
            bail!("not accepted: person required")
        };
        let who = Principal::Person(subject.clone());
        ensure!(
            who.signed_in() && self.erases(),
            "not accepted: person required"
        );
        match ask {
            TrashAsk::Erase(q) => {
                let (mut done, mut kept) = (BTreeSet::new(), Vec::new());
                for item in &q.sessions {
                    match self.erase_one(Some(&who), &item.session, item.since) {
                        Ok(sessions) => done.extend(sessions),
                        Err(error) => {
                            let text = error.to_string();
                            // Any other failure leaves open what happened.
                            let Some(reason) = text.strip_prefix("not accepted: ") else {
                                return Err(error);
                            };
                            kept.push(KeptItem {
                                session: item.session.clone(),
                                reason: reason.chars().take(256).collect(),
                            });
                        }
                    }
                }
                let gone = self
                    .db
                    .read_with(|tx| done.iter().map(|s| gone(tx, s)).collect())?;
                self.trash_state(gone, kept)
            }
            TrashAsk::Gone(q) => {
                let gone = self.db.read_with(|tx| {
                    let mut found = Vec::new();
                    for s in &q.sessions {
                        if deleted(tx, s)? {
                            found.push(gone(tx, s)?);
                        }
                    }
                    Ok(found)
                })?;
                self.trash_state(gone, vec![])
            }
            TrashAsk::KeepFor(q) => {
                self.keep_for(q)?;
                self.trash_state(vec![], vec![])
            }
        }
    }

    fn keep_for(&self, q: &KeepFor) -> Result<()> {
        ensure!(
            self.offers.empty_trash && !self.db.needs_review(),
            "not accepted: the Trash is not emptied by time"
        );
        ensure!(
            (1..=365).contains(&q.days),
            "not accepted: choose 1 to 365 days"
        );
        self.db.write_with(|tx| {
            let prior: Option<(String, u64)> = tx
                .query_row(
                    "SELECT operation,days FROM service_trash_policy WHERE id=1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if prior.is_some_and(|(operation, days)| operation == q.operation && days == q.days) {
                return Ok(());
            }
            let now = retention(tx)?;
            ensure!(
                now.revision == q.revision,
                "not accepted: changed on another device"
            );
            tx.execute(
                "INSERT OR REPLACE INTO service_trash_policy VALUES(1,?,?,?)",
                (now.revision + 1, q.days, &q.operation),
            )?;
            Ok(())
        })
    }

    /// Sessions whose waiting time is over. One that cannot go stays.
    pub(crate) fn expire_trash(&self) -> Result<Vec<String>> {
        if !self.offers.empty_trash || self.db.needs_review() {
            return Ok(vec![]);
        }
        let now = (self.now)();
        let Some(from) = self.db.read_with(floor)? else {
            self.db.write_with(|tx| {
                tx.execute(
                    "INSERT INTO service_tree_names VALUES(?)",
                    [format!("{FLOOR}{now}")],
                )?;
                Ok(())
            })?;
            return Ok(vec![]);
        };
        let due = self.db.read_with(|tx| {
            let wait = retention(tx)?.days * DAY_MS;
            Ok(tx
                .prepare("SELECT session,since FROM service_trash WHERE max(since,?)+?<=? ORDER BY since,session")?
                .query_map((from, wait, now), |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<(String, u64)>>>()?)
        })?;
        let mut done = Vec::new();
        for (session, since) in due {
            match self.erase_one(None, &session, since) {
                Ok(sessions) => done.extend(sessions),
                Err(error) if error.to_string().starts_with("not accepted: ") => {}
                Err(error) => return Err(error),
            }
        }
        Ok(done)
    }

    pub(crate) fn is_deleted(db: &Journal, session: &str) -> Result<bool> {
        db.read_with(|tx| deleted(tx, session))
    }

    /// A restart can have come between a deletion and what follows it.
    pub(crate) fn recall_deletions(&self) -> Result<()> {
        let left = self.remains()?;
        let mut fresh = self.erased.lock().expect("fresh deletions");
        for item in left {
            fresh.insert(item.session, (std::time::Instant::now(), false));
        }
        Ok(())
    }

    /// Deletions that are new here, or all of the last minutes.
    pub(crate) fn fresh_deletions(&self, all: bool) -> Vec<String> {
        let mut fresh = self.erased.lock().expect("fresh deletions");
        fresh.retain(|_, (at, _)| at.elapsed() < LATE);
        fresh
            .iter_mut()
            .filter_map(|(s, (_, seen))| {
                let first = !std::mem::replace(seen, true);
                (first || all).then(|| s.clone())
            })
            .collect()
    }

    /// A write that had begun before the deletion can end after it.
    pub(crate) fn erase_late(&self, sessions: &[String]) -> Result<()> {
        if sessions.is_empty() || self.db.needs_review() {
            return Ok(());
        }
        self.db.erase_with(&[], |tx, tables| {
            for s in sessions {
                if deleted(tx, s)? {
                    remove(tx, tables, s)?;
                    if archive(tx, s)?.is_none() {
                        trim(tx, s, 0)?;
                    }
                }
            }
            Ok(())
        })
    }

    /// What Machines may still have. The caller asks each of them.
    pub(crate) fn remains(&self) -> Result<Vec<Remains>> {
        self.db.read_with(|tx| {
            Ok(tx
                .prepare(
                    "SELECT session,machine,tree FROM service_deletions
                     WHERE cleaned=0 AND machine IS NOT NULL ORDER BY session",
                )?
                .query_map([], |r| {
                    Ok(Remains {
                        session: r.get(0)?,
                        machine: r.get(1)?,
                        tree: r.get(2)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?)
        })
    }

    pub(crate) fn cleaned(&self, session: &str) -> Result<()> {
        self.db.write_with(|tx| {
            tx.execute(
                "UPDATE service_deletions SET cleaned=1 WHERE session=?",
                [session],
            )?;
            settle(tx)
        })
    }

    pub(super) fn trash_kept(&self, tx: &Transaction<'_>, s: &str, cursor: &Value) -> Result<bool> {
        Ok(self.erases()
            && self
                .obstacle(tx, s, cursor, &BTreeSet::new())?
                .is_some_and(|o| o.lasting))
    }
}

impl Joined {
    /// A frame of a deleted session is not kept as a loose end.
    pub(crate) fn forgotten(tx: &Transaction<'_>, raw: &str) -> Result<bool> {
        let Ok(value) = serde_json::from_str::<Value>(raw) else {
            return Ok(false);
        };
        for path in ["/frame/session_id", "/frame/worker/session_id"] {
            if let Some(session) = value.pointer(path).and_then(Value::as_str)
                && deleted(tx, session)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Shelf {
        _dir: tempfile::TempDir,
        path: std::path::PathBuf,
        joined: Joined,
        now: Arc<std::sync::atomic::AtomicU64>,
    }
    impl Shelf {
        fn new() -> Result<Self> {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("ledger");
            let db = Journal::create(&path, &dir.path().join("witness"))?;
            Joined::install_events(&db)?;
            db.write_with(|tx| {
                tx.execute_batch(include_str!("../host/login/schema.sql"))?;
                Ok(tx.execute_batch(session_push::SCHEMA)?)
            })?;
            let now = Arc::new(std::sync::atomic::AtomicU64::new(DAY_MS));
            let clock = now.clone();
            let joined = Joined::new(db, Arc::new(Catalog::default()), "scope".into())
                .with_clock(move || clock.load(std::sync::atomic::Ordering::Relaxed))
                .with_offers(manage::Offers {
                    trash: true,
                    delete_permanently: true,
                    empty_trash: true,
                    ..Default::default()
                });
            Ok(Self {
                _dir: dir,
                path,
                joined,
                now,
            })
        }
        fn day(&self, day: u64) {
            self.now
                .store(day * DAY_MS, std::sync::atomic::Ordering::Relaxed);
        }
        /// A quiet session with this queue, in Trash since the first moment.
        fn add(&self, s: &str, queue: &Value, effects: &Value) -> Result<()> {
            let reg = Registration {
                scope: None,
                owner: Principal::Person("owner".into()),
                provider: "fixture".into(),
                digest: "digest".into(),
                creation: "first".into(),
                idle_restart: false,
            };
            let mut db = self.joined.db.clone();
            let input = serde_json::from_value(json!({"tag":"message","payload":s}))?;
            db.accept(&key(s), "one", &input)?;
            let state = json!({"cursor":{"phase":"idle","queue":queue,"current":null}});
            db.commit(serde_json::from_value(json!({
                "actor":key(s),"input_id":"one","source_pos":1,"expected_rev":0,
                "proposal":{"state":state.to_string(),"log":[],"messages":[],"timers":[],"effects":effects}
            }))?)?;
            db.write_with(|tx| {
                tx.execute(
                    "INSERT INTO service_sessions VALUES(?,?)",
                    (s, serde_json::to_vec(&reg)?),
                )?;
                tx.execute("INSERT INTO service_trash VALUES(?,1)", [s])?;
                Ok(())
            })
        }
        fn run(&self, sql: &str) -> Result<()> {
            self.joined.db.write_with(|tx| Ok(tx.execute_batch(sql)?))
        }
        fn call(&self, caller: &str, child: &str, notice: &str) -> Result<()> {
            self.run(&format!(
                "INSERT INTO agent_calls VALUES('{caller}-{child}','{caller}','{child}','d',NULL,NULL,'task',
                 'scope','{child}','{caller}','t',1,'finished',2,'done','{notice}')"
            ))
        }
        fn refusal(&self, s: &str) -> Result<String> {
            let who = Principal::Person("owner".into());
            let error = self.joined.erase_one(Some(&who), s, 1);
            Ok(error.err().context("was deleted")?.to_string())
        }
        fn left(&self) -> Result<Vec<String>> {
            self.joined.db.read_with(|tx| {
                Ok(tx
                    .prepare("SELECT session FROM service_sessions ORDER BY session")?
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?)
            })
        }
    }

    #[test]
    fn only_sessions_that_waited_long_enough_go_by_themselves() -> Result<()> {
        let shelf = Shelf::new()?;
        let none = json!([]);
        for s in ["a", "child", "free", "other", "parent", "root", "waits"] {
            let queue = if s == "waits" {
                json!([{"id":"x"}])
            } else {
                none.clone()
            };
            shelf.add(s, &queue, &none)?;
        }
        shelf.call("parent", "child", "dropped")?;
        shelf.call("root", "other", "dropped")?;
        shelf.run("DELETE FROM service_trash WHERE session IN ('free','other')")?;
        // They are old already, but nobody was told until now.
        shelf.day(100);
        for day in [100, 100, 129] {
            shelf.day(day);
            assert!(shelf.joined.expire_trash()?.is_empty(), "{day}");
        }
        assert_eq!(shelf.left()?.len(), 7);
        // Back in time, as after a wrong clock, nothing goes either.
        shelf.day(3);
        assert!(shelf.joined.expire_trash()?.is_empty());
        shelf.day(130);
        // `child` went together with its parent.
        assert_eq!(shelf.joined.expire_trash()?, ["a", "child", "parent"]);
        assert_eq!(shelf.left()?, ["free", "other", "root", "waits"]);
        assert!(shelf.joined.expire_trash()?.is_empty());
        Ok(())
    }

    #[test]
    fn records_that_name_it_through_another_one_go_too() -> Result<()> {
        let shelf = Shelf::new()?;
        for s in ["a", "b", "c"] {
            shelf.add(s, &json!([]), &json!([]))?;
        }
        shelf.call("a", "b", "dropped")?;
        shelf.call("c", "b", "dropped")?;
        shelf.run(
            "CREATE TABLE hidden_calls(call TEXT PRIMARY KEY REFERENCES agent_calls(call)) STRICT;
             CREATE TABLE service_continuations(session TEXT PRIMARY KEY,source TEXT UNIQUE NOT NULL) STRICT;
             CREATE TABLE service_handoffs(session TEXT PRIMARY KEY,active INTEGER NOT NULL) STRICT;
             CREATE TABLE service_links(session TEXT,source TEXT) STRICT;
             CREATE TABLE child_positions(session TEXT,child TEXT) STRICT;
             INSERT INTO hidden_calls VALUES('a-b'),('c-b');
             INSERT INTO service_continuations VALUES('b','c'),('x','a');
             INSERT INTO service_handoffs VALUES('c',1),('a',1),('x',1);
             INSERT INTO service_links VALUES('c','b'),('b','c'),('c','x');
             INSERT INTO child_positions VALUES('c','b'),('b','x'),('c','x');",
        )?;
        let who = Principal::Person("owner".into());
        shelf.joined.erase_one(Some(&who), "b", 1)?;
        let left = shelf.joined.db.read_with(|tx| {
            Ok(tx
                .prepare(
                    "SELECT 'call '||call FROM agent_calls UNION ALL SELECT 'hidden '||call FROM hidden_calls
                     UNION ALL SELECT session||' '||source FROM service_continuations
                     UNION ALL SELECT 'handoff '||session FROM service_handoffs
                     UNION ALL SELECT session||' '||source FROM service_links
                     UNION ALL SELECT session||' '||child FROM child_positions",
                )?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?)
        })?;
        assert_eq!(left, ["x a", "handoff a", "handoff x", "c x", "c x"]);
        assert_eq!(shelf.left()?, ["a", "c"]);
        Ok(())
    }

    #[test]
    fn whoever_still_needs_a_result_keeps_it() -> Result<()> {
        let shelf = Shelf::new()?;
        for s in ["asks", "answers"] {
            shelf.add(s, &json!([]), &json!([]))?;
        }
        shelf.call("asks", "answers", "owed")?;
        assert!(shelf.refusal("answers")?.contains("has not read it yet"));
        shelf.run("DELETE FROM service_trash WHERE session='answers'")?;
        assert!(shelf.refusal("asks")?.contains("not in Trash"));
        assert_eq!(shelf.left()?.len(), 2);
        shelf.run("INSERT INTO service_trash VALUES('answers',1)")?;
        let who = Principal::Person("owner".into());
        let gone = shelf.joined.erase_one(Some(&who), "asks", 1)?;
        assert_eq!(gone, ["asks", "answers"]);
        assert!(shelf.left()?.is_empty());
        // The older release can read what is left.
        let db = rusqlite::Connection::open(shelf.path.join("ledger.sqlite"))?;
        super::super::return_check::contents(&db)
    }

    #[test]
    fn an_unknown_result_keeps_the_session_until_a_person_saw_it() -> Result<()> {
        let shelf = Shelf::new()?;
        let write =
            json!([{"effect_id":"e","kind":"write_prompt","class":"never_repeat","payload":"p"}]);
        shelf.add("a", &json!([]), &write)?;
        let db = shelf.joined.db.clone();
        let target = serde_json::from_value(json!({"attempt_id":"e","session":"a","epoch":1}))?;
        let attempt = db.claim("scope", &key("a"), Some("one"), &target)?.0;
        assert!(shelf.refusal("a")?.contains("unknown"));
        db.settle(
            "scope",
            &attempt,
            &serde_json::from_value(json!({"tag":"unknown"}))?,
        )?;
        assert!(shelf.refusal("a")?.contains("unknown"));
        shelf.day(1000);
        shelf.joined.expire_trash()?;
        shelf.day(2000);
        assert!(shelf.joined.expire_trash()?.is_empty());
        assert_eq!(shelf.left()?, ["a"]);
        Ok(())
    }
}

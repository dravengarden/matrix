//! Permanent deletion. A person confirms a plan that names every session with
//! the number of its move to the Trash. All of it is checked first and is decided
//! in one commit, or nothing is. That commit takes the registration and is as
//! short for a long session as for an empty one, and `rest` takes what is left.
//! The ID stays reserved, so no late frame, repeated call or new session can
//! bring it back. Whatever may still be at work or needs a decision keeps the
//! session where it is.
use super::*;
mod rest;
pub use rest::finish_deletions;
use rusqlite::{OptionalExtension, Transaction};
use std::collections::{BTreeMap, BTreeSet};
use trash_waits::{Held, Swept};

const DAY_MS: u64 = 86_400_000;
/// What a person sees before they choose something else.
const DAYS: u64 = 30;
/// One look at the Trash never counts for more than this.
const STEP_MS: u64 = 120_000;
/// Both clocks may differ by this between two looks.
const DRIFT_MS: u64 = 5_000;
/// Plans whose result can still be asked for.
const RECEIPTS: u64 = 1000;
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
/// an upload. None of them can keep one alive. A document of the library has the
/// bytes itself, and an Undo writes the upload again from them.
const NO_UPLOADS: [&str; 10] = [
    "child_positions",
    "library_documents",
    "library_history",
    "service_uploads",
    "service_late_events",
    "link_private",
    "link_targets",
    "link_views",
    "work_events",
    "service_about_layout",
];

/// What a table has to do with a session. One that is missing here refuses
/// every deletion, because nobody said what it holds.
#[derive(Clone, Copy)]
pub(super) enum Rule {
    /// At most one row, found by this condition, with the sessions that `row` is
    /// of. It goes with the decision, whatever else is left.
    One(&'static str, &'static str),
    /// Rows that name it in one of these columns are its own.
    Own(&'static [&'static str]),
    /// The rows that this condition finds, and the sessions that `row` is of.
    Where(&'static str, &'static str),
    /// Handled on its own below. Again with the sessions that `row` is of.
    Apart(&'static str),
    /// Nothing of a session, or only its reserved ID.
    Not,
}
use Rule::{Apart, Not, One, Own, Where};

const SESSION: Rule = Own(&["session"]);
const KEY: Rule = One("session=?1", "SELECT row.session");
const BY_ATTEMPT: &str =
    "EXISTS(SELECT 1 FROM attempts WHERE attempt_id=attempt AND destination=?1)";
const BY_EFFECT: &str = "EXISTS(SELECT 1 FROM attempts WHERE attempt_id=effect AND destination=?1)";
const OF_CALL: &str = "SELECT caller FROM agent_calls WHERE call=row.call UNION ALL SELECT child FROM agent_calls WHERE call=row.call";
const NOBODY: &str = "SELECT NULL";
const HERE: &str = "SELECT row.session";
/// The wait goes on by itself. That is no change of the session.
pub(super) const QUIET: [(&str, &str); 2] = [
    ("service_trash_moves", "waited"),
    // Closing its workspace is the first step of its deletion.
    ("execution_sessions", "state"),
];
const BY_CALL: &str = "call IN (SELECT call FROM agent_calls WHERE caller=?1 OR child=?1)";

/// In this order, since some find what is theirs through rows that go later.
pub(super) const TABLES: &[(&str, Rule)] = &[
    ("hidden_calls", Where(BY_CALL, OF_CALL)),
    ("agent_image_rounds", Where(BY_CALL, OF_CALL)),
    (
        "selection_reviews",
        Where(
            "parent=?1 OR call IN (SELECT call FROM agent_calls WHERE caller=?1 OR child=?1)",
            "SELECT row.parent UNION ALL SELECT caller FROM agent_calls WHERE call=row.call UNION ALL SELECT child FROM agent_calls WHERE call=row.call",
        ),
    ),
    ("agent_call_wait", Where(BY_ATTEMPT, "SELECT destination FROM attempts WHERE attempt_id=row.attempt")),
    ("agent_calls", Own(&["caller", "child"])),
    ("agent_operations", Own(&["caller"])),
    ("agent_watches", Own(&["caller", "child"])),
    // The source of a deleted continuation can then be continued again.
    (
        "service_handoffs",
        One(
            "session=?1 OR session IN (SELECT source FROM service_continuations WHERE session=?1)",
            "SELECT row.session UNION ALL SELECT session FROM service_continuations WHERE source=row.session",
        ),
    ),
    ("service_handoff_receipts", Own(&["session", "destination"])),
    (
        "service_continuations",
        One("session=?1 OR source=?1", "SELECT row.session UNION ALL SELECT row.source"),
    ),
    ("service_links", Own(&["session", "source"])),
    ("child_positions", Own(&["session", "child"])),
    (
        "service_invalid_events",
        Where(
            "NOT EXISTS(SELECT 1 FROM service_unbound WHERE id=issue AND session<>?1)",
            "SELECT session FROM service_unbound WHERE id=row.issue",
        ),
    ),
    ("service_unbound", SESSION),
    (
        "link_targets",
        Where(
            "EXISTS(SELECT 1 FROM attempts WHERE attempt_id=id AND destination=?1)",
            "SELECT destination FROM attempts WHERE attempt_id=row.id",
        ),
    ),
    (
        "service_reasked",
        Where(
            "EXISTS(SELECT 1 FROM attempts WHERE attempt_id=answer AND destination=?1)",
            "SELECT destination FROM attempts WHERE attempt_id=row.answer",
        ),
    ),
    ("service_checkpoints", Where(BY_EFFECT, "SELECT destination FROM attempts WHERE attempt_id=row.effect")),
    (
        "push_queue",
        Where(
            "json_valid(CAST(body AS TEXT)) AND json_extract(CAST(body AS TEXT),'$.session')=?1",
            "SELECT CASE WHEN json_valid(CAST(row.body AS TEXT)) THEN json_extract(CAST(row.body AS TEXT),'$.session') END",
        ),
    ),
    (
        "link_private",
        Where(
            "instr(raw,?1) AND json_valid(raw) AND (json_extract(raw,'$.frame.session_id')=?1
      OR json_extract(raw,'$.frame.worker.session_id')=?1)",
            "SELECT CASE WHEN json_valid(row.raw) THEN json_extract(row.raw,'$.frame.session_id') END
             UNION ALL SELECT CASE WHEN json_valid(row.raw) THEN json_extract(row.raw,'$.frame.worker.session_id') END",
        ),
    ),
    ("call_visibility_receipts", SESSION),
    ("checkpoint_live", KEY),
    ("draft_departures", SESSION),
    ("draft_moves", SESSION),
    ("automation_runs", KEY),
    // Definitions, operation deduplication and spent slots belong to the schedule.
    ("automations", Not),
    ("automation_ops", Not),
    ("automation_proposals", Not),
    ("automation_revisions", Not),
    ("automation_spent", Not),
    ("draft_timer_ops", SESSION),
    ("draft_timers", SESSION),
    ("execution_operations", SESSION),
    ("execution_pending", SESSION),
    ("execution_recovery", KEY),
    ("execution_routes", KEY),
    ("execution_sessions", KEY),
    ("link_views", KEY),
    ("session_images", SESSION),
    ("session_widgets", SESSION),
    ("widget_receipts", SESSION),
    ("message_pins", SESSION),
    ("presented_files", SESSION),
    ("queue_edit_wakes", KEY),
    ("queue_leases", KEY),
    ("service_activity", KEY),
    ("service_again", KEY),
    ("service_agent_bindings", KEY),
    ("service_agent_budget", KEY),
    ("service_answer_refusals", SESSION),
    ("service_answers", SESSION),
    ("service_auto_hold", SESSION),
    ("service_auto_policy", KEY),
    ("service_begin", SESSION),
    ("service_changes", SESSION),
    ("service_cleared", KEY),
    ("service_cache_boundaries", SESSION),
    ("service_cache_choices", KEY),
    ("service_cache_decisions", SESSION),
    ("service_cache_facts", KEY),
    ("service_cache_turns", SESSION),
    ("service_closed_questions", SESSION),
    ("service_colocated", KEY),
    ("service_creation_titles", KEY),
    ("service_cursor", KEY),
    ("service_delivery_policy", KEY),
    ("service_detached", KEY),
    ("service_dispatch_errors", KEY),
    ("service_draft_order", KEY),
    ("service_draft_positions", SESSION),
    ("service_drafts", SESSION),
    ("service_dropped", SESSION),
    ("service_duplicates", KEY),
    ("service_end", SESSION),
    ("service_end_returns", KEY),
    ("service_ends", SESSION),
    ("service_exits", SESSION),
    ("service_forced_ends", SESSION),
    ("service_forks", KEY),
    ("service_hibernated", SESSION),
    ("service_idle_queue", KEY),
    ("service_late_events", SESSION),
    ("service_link_uploads", SESSION),
    ("service_missing_output", SESSION),
    ("service_modes", SESSION),
    ("service_muted", KEY),
    ("service_ops", SESSION),
    ("service_closed", SESSION),
    ("service_options", SESSION),
    ("service_past_workers", SESSION),
    ("service_paused", KEY),
    ("service_places", KEY),
    ("service_projects", KEY),
    ("service_prompt_more", SESSION),
    ("service_provider_updates", KEY),
    ("service_reloads", KEY),
    ("service_replacements", SESSION),
    ("service_reported_crashes", SESSION),
    ("service_rest", KEY),
    ("service_retired", SESSION),
    ("service_reviews", SESSION),
    ("service_runs", KEY),
    ("agent_call_models", KEY),
    ("service_session_tools", KEY),
    ("service_sessions", KEY),
    ("service_skips", SESSION),
    ("service_steers", SESSION),
    ("service_trash", KEY),
    ("service_trash_moves", KEY),
    ("service_trash_children", KEY),
    ("service_worktrees", KEY),
    ("service_wrap_live", KEY),
    ("service_wrap_pending", SESSION),
    ("side_questions", SESSION),
    ("steer_live", KEY),
    ("steer_sources", SESSION),
    ("steer_reservations", SESSION),
    ("work_events", SESSION),
    ("work_scan", SESSION),
    ("work_stops", SESSION),
    // How a person ordered the list.
    ("service_orders", Apart(NOBODY)),
    // Named only by its content. What refers to it counts.
    ("service_uploads", Apart(NOBODY)),
    // Kept as long as a copy shows them.
    ("service_deletions", Apart(NOBODY)),
    ("service_image_cleanup", Apart("SELECT row.parent")),
    ("service_checkout_cleanup", Apart(HERE)),
    ("service_frames", Apart(HERE)),
    ("transcript_events", Apart(HERE)),
    ("transcript_heads", Apart(HERE)),
    ("transcript_numbers", Apart(HERE)),
    ("transcript_opaque", Apart(HERE)),
    ("transcript_streams", Apart(HERE)),
    // The drafts of a person belong to no session.
    ("library_documents", Not),
    ("library_history", Not),
    ("library_operations", Not),
    ("library_purged", Not),
    // Reports of an account. One that names the session is an obstacle.
    ("link_reports", Not),
    ("native_logins", Not),
    ("push_choices", Not),
    ("push_devices", Not),
    ("push_operations", Not),
    ("push_scope", Not),
    ("push_seen", Not),
    ("reader_dataset", Not),
    ("reader_receipts", Not),
    // What the translator has of it, see `forget_session`.
    ("reader_sent", Not),
    ("reader_settings", Not),
    ("service_agent_defaults", Not),
    // Profiles of an account. The one of a session is in its own row.
    ("service_agent_receipts", Not),
    ("service_agent_routes", Not),
    ("service_agent_seeds", Not),
    ("service_agents", Not),
    // How a person arranged the list, and what the provider still keeps of
    // sessions that are gone, see `remains`.
    ("service_about_layout", Not),
    ("service_cache_settings", Not),
    // The time of each turn of an account counts against its limit.
    ("service_direct_turns", Not),
    ("service_extension_operations", Not),
    ("service_folder_defaults", Not),
    // Receipts of the folders name sessions by their ID.
    ("service_folder_ops", Not),
    // Which drafts moved with a folder. They belong to a person.
    ("service_folder_lifts", Not),
    ("service_folder_trash", Not),
    ("service_folder_trash_items", KEY),
    ("service_folders", Not),
    ("service_identity", Not),
    ("service_routes", Not),
    ("service_skill_config", Not),
    ("service_skill_dataset", Not),
    ("service_skill_receipts", Not),
    ("service_trash_count", Not),
    ("service_trash_plans", Not),
    ("service_trash_policy", Not),
    // How long folders and drafts waited. Neither belongs to a session.
    ("service_trash_waits", Not),
    ("service_tree_names", Not),
    ("service_workspace_upgrade", Not),
    ("settings_logout", Not),
    ("settings_observed", Not),
    ("settings_quota", Not),
    ("settings_quota_worker", KEY),
    ("settings_turn", Not),
    ("subscription_resets", Not),
];

fn known(tables: &[ledger::Table]) -> Result<()> {
    for table in tables {
        ensure!(
            TABLES.iter().any(|(name, _)| *name == table.name),
            "not accepted: this service has records that it cannot delete yet. Nothing was deleted"
        );
    }
    Ok(())
}

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_deletions(session TEXT PRIMARY KEY,machine TEXT,tree TEXT,
         source TEXT,before INTEGER,archive INTEGER NOT NULL DEFAULT 0,cleaned INTEGER NOT NULL) STRICT;
         CREATE TABLE IF NOT EXISTS service_trash_policy(id INTEGER PRIMARY KEY CHECK(id=1),
         revision INTEGER NOT NULL,days INTEGER NOT NULL,operation TEXT NOT NULL) STRICT;
         CREATE TABLE IF NOT EXISTS service_trash_count(id INTEGER PRIMARY KEY CHECK(id=1),
         last INTEGER NOT NULL) STRICT;
         CREATE TABLE IF NOT EXISTS service_trash_moves(session TEXT PRIMARY KEY,version INTEGER UNIQUE NOT NULL,
         since INTEGER NOT NULL,operation TEXT,waited INTEGER NOT NULL DEFAULT 0) STRICT;
         CREATE TABLE IF NOT EXISTS service_trash_children(session TEXT PRIMARY KEY,
           child_version INTEGER NOT NULL,root_version INTEGER NOT NULL) STRICT;
         CREATE INDEX IF NOT EXISTS trash_children_root ON service_trash_children(root_version);
         CREATE TABLE IF NOT EXISTS service_trash_plans(operation TEXT PRIMARY KEY,owner TEXT NOT NULL,
         plan BLOB,done BLOB) STRICT;
         DELETE FROM service_trash_moves WHERE NOT EXISTS(SELECT 1 FROM service_trash t
         WHERE t.session=service_trash_moves.session AND t.since=service_trash_moves.since);",
    )?;
    trash_waits::install(tx)?;
    // An older release can have moved some without a number.
    let bare = tx
        .prepare(
            "SELECT session,since FROM service_trash WHERE session NOT IN
             (SELECT session FROM service_trash_moves) ORDER BY since,session",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<Vec<(String, u64)>>>()?;
    for (session, since) in bare {
        number(tx, &session, since, None)?;
    }
    Ok(())
}

/// Each move to the Trash gets a number that was never used before. Its waiting
/// time begins at nothing.
fn number(tx: &Transaction<'_>, s: &str, since: u64, operation: Option<&str>) -> Result<()> {
    let version: u64 = tx.query_row(
        "INSERT INTO service_trash_count VALUES(1,1) ON CONFLICT(id) DO UPDATE SET last=last+1 RETURNING last",
        [],
        |r| r.get(0),
    )?;
    tx.execute(
        "INSERT OR REPLACE INTO service_trash_moves(session,version,since,operation) VALUES(?,?,?,?)",
        (s, version, since, operation),
    )?;
    Ok(())
}
pub(super) fn moved(tx: &Transaction<'_>, s: &str, since: u64, operation: &str) -> Result<()> {
    number(tx, s, since, Some(operation))
}
pub(super) fn along(tx: &Transaction<'_>, s: &str, since: u64, root: u64) -> Result<()> {
    number(tx, s, since, None)?;
    tx.execute("INSERT OR REPLACE INTO service_trash_children SELECT session,version,? FROM service_trash_moves WHERE session=?",(root,s))?;
    Ok(())
}
pub(super) fn back(tx: &Transaction<'_>, s: &str, now: u64) -> Result<()> {
    super::timers::restored(tx, s, now)?;
    tx.execute("DELETE FROM service_trash_children WHERE session=?1 OR root_version=(SELECT version FROM service_trash_moves WHERE session=?1)",[s])?;
    tx.execute("DELETE FROM service_trash_moves WHERE session=?", [s])?;
    Ok(())
}
/// The number of the move that has it in the Trash now.
pub(super) fn version(tx: &Transaction<'_>, s: &str) -> Result<Option<u64>> {
    Ok(tx
        .query_row(
            "SELECT version FROM service_trash_moves JOIN service_trash USING(session,since) WHERE session=?",
            [s],
            |r| r.get(0),
        )
        .optional()?)
}
/// The same, if this operation moved it.
pub(super) fn version_of(tx: &Transaction<'_>, s: &str, operation: &str) -> Result<Option<u64>> {
    Ok(tx
        .query_row(
            "SELECT version FROM service_trash_moves WHERE session=? AND operation=?",
            (s, operation),
            |r| r.get(0),
        )
        .optional()?)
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

/// The session itself, or once it is deleted what still shows its beginning:
/// every copy of it, also through copies that are deleted too.
pub(super) fn shown_by(tx: &Transaction<'_>, session: &str) -> Result<Vec<String>> {
    if Joined::registration_in(tx, session)?.is_some() {
        return Ok(vec![session.to_owned()]);
    }
    archive(tx, session)?.context("unknown session")?;
    Ok(tx
        .prepare(
            "WITH RECURSIVE past(id) AS (SELECT ?1 UNION SELECT d.session FROM past
               JOIN service_deletions d ON d.source=past.id WHERE d.archive>0)
             SELECT f.session FROM past JOIN service_forks f ON f.source=past.id
             JOIN service_sessions USING(session)
             WHERE NOT EXISTS(SELECT 1 FROM service_cleared c WHERE c.session=f.session AND c.position>0)",
        )?
        .query_map([session], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

/// What an obstacle waits for.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Until {
    /// The Machine or the account, which answer by themselves.
    Soon,
    /// The work of another session.
    Later,
    Person,
}

/// What stays, and whether the same order can succeed a moment later.
pub struct Kept {
    pub item: KeptItem,
    pub soon: bool,
}

/// Why a session cannot go.
pub(super) struct Obstacle {
    pub until: Until,
    pub reason: String,
}

fn exists(tx: &Transaction<'_>, sql: &str, session: &str) -> Result<bool> {
    Ok(tx.query_row(&format!("SELECT EXISTS({sql})"), [session], |r| r.get(0))?)
}

/// Nobody may lose a prompt that was not sent yet.
pub(super) fn prompts_wait(tx: &Transaction<'_>, s: &str, cursor: &Value) -> Result<bool> {
    Ok(cursor["queue"].as_array().is_none_or(|q| !q.is_empty())
        || !cursor["current"].is_null()
        || exists(tx, "SELECT 1 FROM service_idle_queue WHERE session=?", s)?)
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

/// The fields that hold attachments, as `uploads::More`. A title or a prompt can
/// have the same characters and is still only a text.
const ATTACHMENTS: [&str; 3] = [
    "service_prompt_more",
    "service_drafts",
    "steer_reservations",
];

/// One that cannot be read names nothing that may go.
fn digests(body: &[u8]) -> Vec<String> {
    let more = serde_json::from_slice::<uploads::More>(body).ok();
    more.and_then(|more| more.content)
        .into_iter()
        .flatten()
        .map(|part| part.digest.to_string())
        .collect()
}

/// Which of these uploads a text names, in any way. That is no reference, but it
/// is a doubt, and in doubt an upload stays.
fn mentioned(text: &[u8], left: &mut BTreeSet<String>) {
    for run in runs(text) {
        left.retain(|digest| !run.windows(64).any(|w| w == digest.as_bytes()));
    }
}

fn runs(text: &[u8]) -> impl Iterator<Item = Vec<u8>> {
    text.split(|b| !b.is_ascii_hexdigit())
        .filter(|run| run.len() >= 64)
        .map(<[u8]>::to_ascii_lowercase)
}

fn names_one(text: &[u8], uploads: &BTreeSet<String>) -> bool {
    runs(text).any(|run| {
        run.windows(64)
            .any(|w| uploads.iter().any(|digest| w == digest.as_bytes()))
    })
}

/// Where these uploads are named, found before the deletion and beside all
/// other work. The deletion looks at these rows and at newer ones alone.
pub(super) struct Mentions {
    uploads: BTreeSet<String>,
    rows: ledger::Rows,
    since: Option<ledger::Follow>,
    /// The links between sessions and uploads are short and have no numbers.
    linked: bool,
}

impl Mentions {
    /// The rows that others wrote since. Ask at the beginning of the deletion:
    /// what it removes itself names nothing and can be any number of rows.
    pub(super) fn newer(&self) -> Result<ledger::Rows> {
        match &self.since {
            Some(since) => since.rows().context(CHANGED),
            None => Ok(ledger::Rows::new()),
        }
    }
}

fn each(
    tx: &Transaction<'_>,
    sql: &str,
    values: &[&dyn rusqlite::ToSql],
    mut see: impl FnMut(&[u8]),
) -> Result<()> {
    let mut rows = tx.prepare(sql)?;
    let width = rows.column_count();
    let mut rows = rows.query(values)?;
    while let Some(row) = rows.next()? {
        for column in 0..width {
            if let Some(bytes) = text(row, column)? {
                see(bytes);
            }
        }
    }
    Ok(())
}

fn text<'a>(row: &'a rusqlite::Row<'_>, column: usize) -> Result<Option<&'a [u8]>> {
    use rusqlite::types::ValueRef::{Blob, Text};
    Ok(match row.get_ref(column)? {
        Text(bytes) | Blob(bytes) => Some(bytes),
        _ => None,
    })
}

fn refers(table: &str) -> bool {
    ![&NO_UPLOADS[..], &TRANSCRIPT, &ledger::OWN]
        .concat()
        .contains(&table)
}

/// Every table, and whether its rows have numbers.
fn names(tx: &Transaction<'_>) -> Result<Vec<(String, bool)>> {
    Ok(tx
        .prepare(
            "SELECT name,sql NOT LIKE '%WITHOUT ROWID%' FROM sqlite_schema WHERE type='table'
             AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

/// What goes with the decision: the registration, all that a session has only
/// one of, and its place in the lists. `rest` takes the others.
fn remove(tx: &Transaction<'_>, tables: &[ledger::Table], session: &str) -> Result<()> {
    let has = |name: &str| tables.iter().any(|t| t.name == name);
    if has("automation_runs") {
        automations::forget(tx, session)?;
    }
    rest::keys(tx, &has, session)?;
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

/// The person of a session, or of the one that started it.
pub(super) fn person_of(tx: &Transaction<'_>, session: &str) -> Result<Option<String>> {
    let mut found = vec![session.to_owned()];
    let mut next = 0;
    while let Some(one) = found.get(next).cloned() {
        next += 1;
        if let Some(reg) = Joined::registration_in(tx, &one)?
            && let Some(subject) = reg.owner.manager()
        {
            return Ok(Some(subject.to_owned()));
        }
        add(
            tx,
            "SELECT caller FROM agent_calls WHERE child=? ORDER BY caller",
            &one,
            &mut found,
        )?;
    }
    Ok(None)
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

/// So much is overwritten in one turn. What a session said has no limit, and
/// whoever sends, stops or approves waits behind this.
const STEP: i64 = 256 << 10;
/// So at most 256 rows.
const ROW: i64 = 1 << 10;
/// One look for the names of uploads reads for so long at once.
const PIECE: std::time::Duration = std::time::Duration::from_millis(200);

/// Overwrites a piece of what no copy shows of this deleted session. Without
/// anything left its record goes too. False once nothing is to be done.
fn settle_some(tx: &Transaction<'_>, session: &str) -> Result<bool> {
    let kept = archive(tx, session)?.unwrap_or(0);
    let end = needed(tx)?.get(session).copied().unwrap_or(0).min(kept);
    if end < kept {
        if !trim_some(tx, session, end)? {
            trim(tx, session, end)?;
            tx.execute(
                "UPDATE service_deletions SET archive=? WHERE session=?",
                (end, session),
            )?;
        }
        return Ok(true);
    }
    tx.execute(
        "DELETE FROM service_deletions WHERE session=? AND archive=0 AND cleaned=1",
        [session],
    )?;
    Ok(false)
}

/// The deleted sessions for which `settle_some` has anything to do.
fn unsettled(tx: &Transaction<'_>) -> Result<Vec<String>> {
    let needed = needed(tx)?;
    let mut rows =
        tx.prepare("SELECT session,archive FROM service_deletions WHERE archive>0 OR cleaned=1")?;
    let mut rows = rows.query([])?;
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        let (session, kept): (String, u64) = (row.get(0)?, row.get(1)?);
        let end = needed.get(&session).copied().unwrap_or(0);
        if kept == 0 || end < kept {
            found.push(session);
        }
    }
    Ok(found)
}

/// The newest frames first, then events that never got a position. False when
/// only the few rows are left that `trim` takes.
fn trim_some(tx: &Transaction<'_>, session: &str, before: u64) -> Result<bool> {
    for sql in [
        "SELECT f.epoch,f.seq,octet_length(e.frame) FROM service_frames f
         LEFT JOIN transcript_events e USING(session,epoch,seq)
         WHERE f.session=?1 AND f.position>=?2 ORDER BY f.position DESC",
        "SELECT e.epoch,e.seq,octet_length(e.frame) FROM transcript_events e
         WHERE e.session=?1 AND ?2 IS NOT NULL AND NOT EXISTS(SELECT 1 FROM service_frames f
         WHERE f.session=e.session AND f.epoch=e.epoch AND f.seq=e.seq)",
    ] {
        let mut piece: Vec<(String, i64)> = Vec::new();
        let mut size = 0;
        let mut rows = tx.prepare(sql)?;
        let mut rows = rows.query((session, before))?;
        while size < STEP
            && let Some(row) = rows.next()?
        {
            // A row costs something even when it says nothing, four tables hold it.
            size += row.get::<_, Option<i64>>(2)?.unwrap_or(0) + ROW;
            piece.push((row.get(0)?, row.get(1)?));
        }
        if piece.is_empty() {
            continue;
        }
        for table in [
            "service_frames",
            "transcript_numbers",
            "transcript_opaque",
            "transcript_events",
        ] {
            // Once for all: preparing takes longer than deleting a row.
            let mut delete = tx.prepare(&format!(
                "DELETE FROM {table} WHERE session=? AND epoch=? AND seq=?"
            ))?;
            for (epoch, seq) in &piece {
                delete.execute((session, epoch, seq))?;
            }
        }
        return Ok(true);
    }
    Ok(false)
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
    pub owner: Option<String>,
    pub linked: bool,
    pub request: Option<machine_wire::RetireCheckout>,
}

/// Deletions of the last minutes, and whether they were looked at again.
pub(super) type Fresh = Arc<aside::Mutex<BTreeMap<String, (clock::Instant, bool)>>>;
/// No request that began before the deletion takes this long.
const LATE: std::time::Duration = std::time::Duration::from_secs(600);

/// A session that nothing speaks against, its revision and its person.
struct Seen {
    session: String,
    revision: u64,
    owner: Option<String>,
    remains: remains::Remaining,
}

/// How the Trash was looked at before. Only a wait that this service saw counts.
#[derive(Default)]
pub(super) struct Looks {
    /// Both clocks, and all that was in the Trash before they were read.
    last: Option<(u64, u64, Plan, Held)>,
    /// What was due at the last look.
    due: (Plan, Held),
}
pub(super) type Observed = Arc<aside::Mutex<Looks>>;

/// A checked plan: each session with the number of its move to the Trash, and
/// what a person saw of its content.
pub(super) type Plan = BTreeMap<String, (u64, u64)>;
#[derive(Default)]
struct Outcome {
    gone: Vec<String>,
    drafts: Vec<DraftGone>,
}

/// What was asked for, see `erase_also`.
#[derive(Clone, Copy)]
struct Asked<'a> {
    who: Option<(&'a Principal, &'a str)>,
    digest: &'a [u8],
    plan: &'a Plan,
    drafts: &'a [TrashDraft],
    folders: Option<&'a FolderPlan>,
    swept: &'a Swept,
    also: &'a dyn Fn(&Transaction<'_>) -> Result<()>,
}
enum Decided {
    Done(Outcome),
    Kept(Vec<Kept>),
    /// Something beside these sessions, so it has to be looked at again.
    Changed,
}
/// So often in a row.
const AGAIN: usize = 3;
const AGAIN_LATER: &str = "other sessions changed meanwhile, try again";
/// What can speak against a deletion without being a row of the session: a new
/// copy of it, a report of its account, the state of its workspace on another
/// Machine, and what else went to the Trash.
const BESIDE: [&str; 5] = [
    "execution_sessions",
    "link_reports",
    "service_forks",
    "service_trash",
    "service_trash_children",
];

/// Whether it still is what the plan says, or it is kept.
fn same(tx: &Transaction<'_>, plan: &Plan, s: &str, kept: &mut Vec<Kept>) -> Result<bool> {
    let (moved, saw) = *plan.get(s).context("plan")?;
    if version(tx, s)? != Some(moved) {
        keep(kept, s, "it is no longer in Trash as it was shown")?;
        return Ok(false);
    }
    if content::version(tx, s)? != Some(saw) {
        keep(kept, s, "something in it changed since it was shown")?;
        kept.last_mut().context("kept")?.soon = true;
        return Ok(false);
    }
    Ok(true)
}

/// The session and all that it started, also what these started.
fn family(tx: &Transaction<'_>, root: &str) -> Result<Vec<String>> {
    let mut found = vec![root.to_owned()];
    let mut next = 0;
    while let Some(parent) = found.get(next).cloned() {
        next += 1;
        add(tx, CHILDREN, &parent, &mut found)?;
    }
    Ok(found)
}

/// One that is half deleted is no session any more.
const CHILDREN: &str = "SELECT DISTINCT child FROM agent_calls WHERE caller=?
     AND EXISTS(SELECT 1 FROM service_sessions WHERE session=child) ORDER BY child";
fn add(tx: &Transaction<'_>, sql: &str, of: &str, found: &mut Vec<String>) -> Result<()> {
    let more = tx
        .prepare_cached(sql)?
        .query_map([of], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    for one in more {
        if !found.contains(&one) {
            found.push(one);
        }
    }
    Ok(())
}

// Only the original batch counts. A restored fork, or a fork moved separately
// later, no longer shares a deadline with its former parent.
const SAME_MOVE: &str = "WITH batch(root,child) AS NOT MATERIALIZED (
    SELECT p.session,c.session FROM service_trash_children b
    JOIN service_trash_moves p ON p.version=b.root_version
    JOIN service_trash pt ON pt.session=p.session AND pt.since=p.since
    JOIN service_trash_moves c ON c.session=b.session AND c.version=b.child_version
    JOIN service_trash ct ON ct.session=c.session AND ct.since=c.since
) SELECT child FROM batch WHERE root=?1 UNION ALL SELECT root FROM batch WHERE child=?1";

/// Everything in Trash tied by calls or moved together, up and down. Their time is
/// over together, when the last one of them waited long enough.
pub(super) fn circle(tx: &Transaction<'_>, s: &str) -> Result<Vec<String>> {
    let mut found = vec![s.to_owned()];
    let mut next = 0;
    while let Some(one) = found.get(next).cloned() {
        next += 1;
        for sql in [
            "SELECT DISTINCT child FROM agent_calls JOIN service_trash_moves ON session=child WHERE caller=? ORDER BY child",
            "SELECT DISTINCT caller FROM agent_calls JOIN service_trash_moves ON session=caller WHERE child=? ORDER BY caller",
            SAME_MOVE,
        ] {
            add(tx, sql, &one, &mut found)?;
        }
    }
    Ok(found)
}

impl Joined {
    pub(crate) fn erases(&self) -> bool {
        self.offers.delete_permanently || self.offers.empty_trash
    }

    pub(super) fn obstacle(
        &self,
        tx: &Transaction<'_>,
        s: &str,
        cursor: &Value,
        with: &BTreeSet<String>,
    ) -> Result<Option<Obstacle>> {
        let stop = |until, reason: &str| {
            Ok(Some(Obstacle {
                until,
                reason: reason.into(),
            }))
        };
        if let Err(error) = self.check_rest(tx, s, cursor) {
            let text = error.to_string();
            let reason = text
                .strip_prefix("not accepted: ")
                .context("rest unknown")?;
            let until = match cursor["phase"] == "uncertain" {
                true => Until::Person,
                false => Until::Soon,
            };
            return stop(until, reason);
        }
        if prompts_wait(tx, s, cursor)? {
            return stop(
                Until::Person,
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
            return stop(Until::Person, "an outcome is unknown, review it first");
        }
        if crate::execution::reserved_in(tx, s)? && self.closer().is_none() {
            return stop(
                Until::Person,
                "its commands ran on another Machine, and no such Machine is set now",
            );
        }
        if crate::execution::reserved_in(tx, s)?
            && exists(tx, "SELECT 1 FROM execution_pending WHERE session=?", s)?
        {
            return stop(Until::Person, "an outcome is unknown, review it first");
        }
        // Nobody looked yet at how this call ended.
        if exists(
            tx,
            "SELECT 1 FROM agent_calls c WHERE c.state='unclear' AND (c.caller=?1 OR c.child=?1)
             AND NOT EXISTS(SELECT 1 FROM service_ops o JOIN link_targets t ON t.id=o.attempt
             WHERE o.session=c.child AND o.id='command:'||c.prompt AND t.reviewed=1)",
            s,
        )? {
            return stop(
                Until::Person,
                "the outcome of a call is unknown, review it first",
            );
        }
        if exists(
            tx,
            "SELECT 1 FROM agent_calls WHERE state='open' AND (caller=?1 OR child=?1)",
            s,
        )? {
            return stop(Until::Later, "a call between sessions is still open");
        }
        // A result that the caller has not read would be lost for it.
        let callers = tx
            .prepare(&format!(
                "SELECT DISTINCT c.caller FROM {} c WHERE c.child=? AND (c.notice='owed'
                 OR (c.notice='queued' AND NOT EXISTS(SELECT 1 FROM service_ops o LEFT JOIN attempts a ON a.attempt_id=o.attempt
                 LEFT JOIN service_dropped d ON d.session=o.session AND d.id=o.id
                 WHERE o.session=c.caller AND o.id='command:notice:'||c.call AND (a.outcome IS NOT NULL OR d.id IS NOT NULL))))",
                calls_notice::OWING
            ))?
            .query_map([s], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        if callers.iter().any(|caller| !with.contains(caller)) {
            return stop(
                Until::Later,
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
                return stop(Until::Later, "a copy of it has not started yet");
            }
        }
        // What ends by itself comes last, so that it hides nothing else.
        // A worker that was never bound has no process.
        if machine::view(tx, s)?.is_some_and(|v| !v.exited && v.binding.worker.is_some())
            || exists(
                tx,
                "SELECT 1 FROM service_runs WHERE session=? AND exited=0 AND worker IS NOT NULL",
                s,
            )?
        {
            return stop(Until::Soon, "its worker is still ending, try again");
        }
        for actor in actors(s) {
            if exists(
                tx,
                "SELECT 1 FROM deliveries WHERE recipient=? AND consumed IS NULL
                 AND (parked=1 OR json_extract(CAST(payload AS TEXT),'$.tag')<>'timer')",
                &actor,
            )? {
                return stop(Until::Soon, "an input is still being handled, try again");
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
                "SELECT 1 FROM service_provider_updates WHERE session=?",
                "its agent is still being updated, try again",
            ),
            (
                "SELECT 1 FROM link_reports WHERE instr(CAST(body AS TEXT),'\"'||?||'\"')",
                "its account has not heard the last result yet, try again",
            ),
        ] {
            if exists(tx, sql, s)? {
                return stop(Until::Soon, reason);
            }
        }
        // The next sweep turns this into a notice. It drops what never ends.
        let watchers = tx
            .prepare("SELECT DISTINCT caller FROM agent_watches WHERE child=? AND state='open'")?
            .query_map([s], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        if watchers.iter().any(|caller| !with.contains(caller)) {
            return stop(
                Until::Soon,
                "the session that waits for its answer has not been told yet, try again",
            );
        }
        // The last one: nothing else speaks against the deletion.
        if crate::execution::reserved_in(tx, s)? && !crate::execution::closed(tx, s)? {
            return stop(Until::Soon, CLOSES);
        }
        Ok(None)
    }

    /// The same checks once more in the commit of the sweep. All of it waited
    /// long enough as it is now, and nothing goes without what it is tied to.
    fn waited_out(&self, tx: &Transaction<'_>, plan: &Plan, swept: &Swept) -> Result<()> {
        let due = trash_waits::due(tx, &self.offers, retention(tx)?.days * DAY_MS)?;
        ensure!(
            swept
                .held
                .iter()
                .all(|(key, mark)| due.get(key) == Some(mark)),
            "not accepted: its waiting time is not over"
        );
        for s in plan.keys() {
            let unit = trash_waits::unit(tx, Some(s), None)?;
            ensure!(
                unit.folders
                    .iter()
                    .all(|f| swept.held.contains_key(&trash_waits::folder(f))),
                "not accepted: it is in Trash with its folder"
            );
        }
        Ok(())
    }

    /// Everything in the plan or nothing. `who` is a person with the operation
    /// that names this plan, or nobody for the end of the waiting time, which
    /// `swept` is then the rest of.
    fn erase_all(
        &self,
        who: Option<(&Principal, &str)>,
        plan: &Plan,
        drafts: &[TrashDraft],
        folders: Option<&FolderPlan>,
        swept: &Swept,
    ) -> Result<Result<Outcome, Vec<KeptItem>>> {
        Ok(self
            .erase_also(who, plan, drafts, folders, swept, &|_| Ok(()))?
            .map_err(|kept| kept.into_iter().map(|one| one.item).collect()))
    }

    /// The same for `who` with a receipt of its own in the same transaction.
    pub(super) fn erase_for(
        &self,
        who: &Principal,
        operation: &str,
        plan: &Plan,
        folders: Option<&FolderPlan>,
        also: &dyn Fn(&Transaction<'_>) -> Result<()>,
    ) -> Result<Result<(), Vec<Kept>>> {
        let who = Some((who, operation));
        let done = self.erase_also(who, plan, &[], folders, &Swept::default(), also)?;
        if let Err(kept) = &done {
            // The caller asks again soon and finds them closed.
            let kept: Vec<_> = kept.iter().map(|one| one.item.clone()).collect();
            self.close_kept(&kept, std::time::Duration::ZERO)?;
        }
        Ok(done.map(drop))
    }

    fn erase_also(
        &self,
        who: Option<(&Principal, &str)>,
        plan: &Plan,
        drafts: &[TrashDraft],
        folders: Option<&FolderPlan>,
        swept: &Swept,
        also: &dyn Fn(&Transaction<'_>) -> Result<()>,
    ) -> Result<Result<Outcome, Vec<Kept>>> {
        ensure!(!self.db.needs_review(), "review required");
        // Keep old receipts readable across an upgrade.
        let digest = match folders {
            None => serde_json::to_vec(&(plan, drafts))?,
            Some(items) => serde_json::to_vec(&(plan, drafts, items))?,
        };
        if let Some((who, operation)) = who
            && let Some(done) = self
                .db
                .read_with(|tx| planned(tx, who, operation, &digest))?
        {
            // The service can have stopped between the decision and this.
            self.overwrite(&done.gone)?;
            return Ok(Ok(done));
        }
        for _ in 0..AGAIN {
            let asked = Asked {
                who,
                digest: &digest,
                plan,
                drafts,
                folders,
                swept,
                also,
            };
            match self.decide(&asked)? {
                Decided::Done(done) => {
                    self.overwrite(&done.gone)?;
                    return Ok(Ok(done));
                }
                Decided::Kept(kept) => return Ok(Err(kept)),
                Decided::Changed => {}
            }
        }
        // Something else writes all the time, so it is asked once more later.
        let mut kept = Vec::new();
        for s in plan.keys() {
            keep(&mut kept, s, AGAIN_LATER)?;
            kept.last_mut().context("kept")?.soon = true;
        }
        ensure!(!kept.is_empty(), CHANGED);
        Ok(Err(kept))
    }

    /// All that speaks against it, however much there is to look at. This takes
    /// no turn to write. Every row it reads of these sessions raises the number
    /// of their content, which the decision compares.
    fn examine(&self, asked: &Asked<'_>, kept: &mut Vec<Kept>) -> Result<Vec<Seen>> {
        let Asked {
            who, plan, swept, ..
        } = *asked;
        let with: BTreeSet<String> = plan.keys().cloned().collect();
        let wait = who
            .is_none()
            .then(|| self.db.read_with(retention))
            .transpose()?;
        if wait.is_some() {
            self.db.read_with(|tx| self.waited_out(tx, plan, swept))?;
        }
        let mut seen = Vec::new();
        for s in plan.keys() {
            if self
                .db
                .read_with(|tx| Self::registration_in(tx, s))?
                .is_none()
            {
                keep(kept, s, "it was already deleted")?;
                continue;
            }
            if let Some((who, _)) = who {
                self.check_person(who, s)
                    .context("not accepted: person required")?;
            }
            let (revision, state) = self.latest(s)?;
            let cursor = &state["cursor"];
            let found = self.db.read_with(|tx| {
                if !same(tx, plan, s, kept)? {
                    return Ok(None);
                }
                if let Some(wait) = &wait
                    && (waited(tx, s)?.is_none_or(|ms| ms < wait.days * DAY_MS)
                        || circle(tx, s)?.iter().any(|one| !with.contains(one)))
                {
                    keep(kept, s, "its waiting time is not over")?;
                    return Ok(None);
                }
                for child in family(tx, s)? {
                    if !with.contains(&child) {
                        let reason = if version(tx, &child)?.is_some() {
                            "a session it started is in Trash too, but was not named"
                        } else {
                            "a session it started is not in Trash, move that one first"
                        };
                        keep(kept, s, reason)?;
                        return Ok(None);
                    }
                }
                Self::check_revision(tx, s, revision)?;
                if let Some(o) = self.obstacle(tx, s, cursor, &with)? {
                    keep(kept, s, &o.reason)?;
                    kept.last_mut().context("kept")?.soon = o.until == Until::Soon;
                    return Ok(None);
                }
                // Reviewed, but the journal still waits for it.
                ensure!(
                    !exists(
                        tx,
                        "SELECT 1 FROM attempts WHERE destination=? AND outcome IS NULL",
                        s
                    )?,
                    "an attempt has no outcome"
                );
                image_cleanup::check(tx, s)?;
                Ok(Some((person_of(tx, s)?, self.remaining(tx, s)?)))
            })?;
            if let Some((owner, remains)) = found {
                seen.push(Seen {
                    session: s.clone(),
                    revision,
                    owner,
                    remains,
                });
            }
        }
        Ok(seen)
    }

    /// One short commit. Nothing in it is any longer for a long session.
    fn decide(&self, asked: &Asked<'_>) -> Result<Decided> {
        let Asked {
            who,
            digest,
            plan,
            drafts,
            folders,
            swept,
            also,
        } = *asked;
        // Before the first look, so nothing falls between the two.
        let since = self.db.follow()?;
        let mut kept = Vec::new();
        let seen = self.examine(asked, &mut kept)?;
        if !kept.is_empty() {
            return Ok(Decided::Kept(kept));
        }
        let mut changed = false;
        let result = self.db.decide_with(|tx, tables| {
            known(tables)?;
            if let Some((who, operation)) = who
                && let Some(done) = planned(tx, who, operation, digest)?
            {
                return Ok(done);
            }
            // What was looked at is as it was, or all of it is looked at again.
            changed = since.rows().is_none_or(|rows| {
                rows.iter()
                    .any(|(table, _)| BESIDE.contains(&table.as_str()))
            });
            ensure!(!changed, STAYS);
            if who.is_none() {
                self.waited_out(tx, plan, swept)?;
            }
            for one in &seen {
                if same(tx, plan, &one.session, &mut kept)? {
                    Self::check_revision(tx, &one.session, one.revision)?;
                }
            }
            ensure!(kept.is_empty(), STAYS);
            let drafts = match who {
                Some((Principal::Person(owner), _)) => take_drafts(tx, owner, drafts)?,
                Some(_) => Vec::new(),
                None => {
                    let mut gone = Vec::new();
                    for (owner, drafts) in &swept.drafts {
                        gone.extend(take_drafts(tx, owner, drafts)?);
                    }
                    gone
                }
            };
            for one in &seen {
                self.mark(tx, tables, one)?;
            }
            for s in plan.keys() {
                remove(tx, tables, s)?;
            }
            if let Some(items) = folders.or(swept.folders.as_ref()) {
                let operation = match who {
                    Some((_, operation)) => operation.to_owned(),
                    // The next change has another number.
                    None => format!("time/{}", items.revision),
                };
                folder_erase::erase(tx, &self.offers, &operation, items)?;
            }
            let done = Outcome {
                gone: plan.keys().cloned().collect(),
                drafts,
            };
            if let Some((who, operation)) = who {
                record(tx, who, operation, Some((digest, &done)))?;
            }
            also(tx)?;
            Ok(done)
        });
        if changed || !kept.is_empty() {
            // The transaction refused itself. Any other failure stays one.
            return match result {
                Err(error) if error.to_string() == STAYS && changed => Ok(Decided::Changed),
                Err(error) if error.to_string() == STAYS => Ok(Decided::Kept(kept)),
                Err(error) => Err(error),
                Ok(_) => bail!("a refused plan was deleted"),
            };
        }
        let done = result?;
        for s in &done.gone {
            let mut fresh = self.erased.lock().expect("fresh deletions");
            fresh.insert(s.clone(), (clock::Instant::now(), false));
            drop(fresh);
            self.changed(s);
        }
        if !done.drafts.is_empty() {
            self.changed("library");
        }
        if folders.is_some() || swept.folders.is_some() {
            self.changed("");
        }
        Ok(Decided::Done(done))
    }

    /// Nobody is told that it is deleted before all of it is overwritten. What
    /// fails here goes on with the sweep, and with the same question again.
    fn overwrite(&self, sessions: &[String]) -> Result<()> {
        self.settle_these(sessions)?;
        self.db.erase_with(|_, _| Ok(()))
    }

    fn own_uploads(
        &self,
        tx: &Transaction<'_>,
        has: &dyn Fn(&str) -> bool,
        s: &str,
        found: &mut BTreeSet<String>,
    ) -> Result<()> {
        for table in ATTACHMENTS.into_iter().filter(|name| has(name)) {
            let sql = format!("SELECT body FROM {table} WHERE session=? AND body IS NOT NULL");
            each(tx, &sql, &[&s], |body| {
                found.extend(digests(body));
            })?;
        }
        if has("service_link_uploads") {
            let sql = "SELECT digest FROM service_link_uploads WHERE session=?";
            let mut rows = tx.prepare(sql)?;
            for digest in rows.query_map([s], |r| r.get(0))? {
                found.insert(digest?);
            }
        }
        Ok(())
    }

    /// The reserved ID and what is still to do for it, before its rows go.
    fn mark(&self, tx: &Transaction<'_>, tables: &[ledger::Table], of: &Seen) -> Result<()> {
        let (s, owner) = (of.session.as_str(), of.owner.as_deref());
        let reg = Self::registration_in(tx, s)?.context("unknown session")?;
        self.note_remains(tx, s, &of.remains)?;
        tx.execute("INSERT OR IGNORE INTO service_tree_names VALUES(?)", [s])?;
        let place: Option<(String, String)> = tx
            .query_row(
                "SELECT machine,name FROM service_projects JOIN service_worktrees USING(session) WHERE session=?",
                [s],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (machine, tree) = match place {
            // An image child inherits a project reservation, but only the
            // managed snapshot exists. Still require the Machine to forget
            // the worker before asking it to close that snapshot.
            Some((machine, tree))
                if tree == s
                    && calls::images::pin(tx, s)?
                        .is_some_and(|p| p.binding.accepts(s, &machine, &p.binding.cwd))
                    && tx
                        .prepare(
                            "SELECT 1 FROM service_projects JOIN service_worktrees USING(session)
                    WHERE session=?1 AND cwd IS NULL AND candidate IS NULL AND failure IS NULL
                    AND NOT EXISTS (SELECT 1 FROM service_checkout_cleanup WHERE session=?1)",
                        )?
                        .exists([s])? =>
            {
                (Some(machine), None)
            }
            // The Machine has removed the files already.
            Some((machine, _)) if calls::rounds::ended(tx, s)? == Some(true) => {
                (Some(machine), None)
            }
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
        if tree.is_some() {
            tx.execute("DELETE FROM service_checkout_cleanup WHERE session=?1 AND NOT EXISTS(
                SELECT 1 FROM service_projects p JOIN service_worktrees w USING(session)
                WHERE p.session=?1 AND w.name=?1 AND p.machine=service_checkout_cleanup.machine
                AND p.root=service_checkout_cleanup.project AND p.cwd=service_checkout_cleanup.checkout)",[s])?;
            tx.execute(
                "INSERT INTO service_checkout_cleanup(session,owner) VALUES(?,?)
                ON CONFLICT(session) DO UPDATE SET owner=excluded.owner",
                (s, owner),
            )?;
        }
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
            (
                s,
                &machine,
                tree,
                source,
                before,
                end,
                rest::begun(machine.is_none()),
            ),
        )?;
        Ok(())
    }

    /// Only uploads that nothing else names. A command that would name one
    /// again checks in its own commit that it is still there.
    /// Looks at every text that could name them, one table after the other.
    pub(super) fn mentions(&self, uploads: BTreeSet<String>) -> Result<Mentions> {
        let mut rows = ledger::Rows::new();
        if uploads.is_empty() {
            return Ok(Mentions {
                uploads,
                rows,
                since: None,
                linked: false,
            });
        }
        let mut linked = false;
        // Before the first look, so nothing falls between the two.
        let since = Some(self.db.follow()?);
        for (table, numbered) in self.db.read_with(names)? {
            let columns = match table.as_str() {
                // Prompts, also those that are not a record of their own.
                "deliveries" => "payload",
                "service_link_uploads" => {
                    linked = true;
                    continue;
                }
                name if !refers(name) => continue,
                _ => "*",
            };
            ensure!(numbered, "{table} has no row numbers");
            // In pieces, since a read ends with an error after some seconds and a
            // table has no bound. What changes between two of them is followed.
            let sql =
                format!("SELECT rowid,{columns} FROM \"{table}\" WHERE rowid>? ORDER BY rowid");
            let mut after = Some(i64::MIN);
            while let Some(last) = after {
                after = self.db.read_with(|tx| {
                    let begun = clock::Instant::now();
                    let mut all = tx.prepare(&sql)?;
                    let width = all.column_count();
                    let mut all = all.query([last])?;
                    while let Some(row) = all.next()? {
                        let number = row.get(0)?;
                        for column in 1..width {
                            if text(row, column)?.is_some_and(|text| names_one(text, &uploads)) {
                                rows.insert((table.clone(), number));
                                break;
                            }
                        }
                        if begun.elapsed() > PIECE {
                            return Ok(Some(number));
                        }
                    }
                    Ok(None)
                })?;
            }
        }
        Ok(Mentions {
            uploads,
            rows,
            since,
            linked,
        })
    }

    /// An upload goes with the last text that names it.
    pub(super) fn drop_uploads(
        &self,
        tx: &Transaction<'_>,
        mut uploads: BTreeSet<String>,
        seen: &Mentions,
        newer: &ledger::Rows,
    ) -> Result<()> {
        ensure!(uploads.is_subset(&seen.uploads), CHANGED);
        if uploads.is_empty() {
            return Ok(());
        }
        for (table, row) in seen.rows.union(newer) {
            let sql = if table == "deliveries" {
                "SELECT payload FROM deliveries WHERE rowid=?".into()
            } else if refers(table) {
                format!("SELECT * FROM \"{table}\" WHERE rowid=?")
            } else {
                continue;
            };
            each(tx, &sql, &[row], |text| mentioned(text, &mut uploads))?;
        }
        for digest in uploads {
            if !seen.linked
                || !exists(
                    tx,
                    "SELECT 1 FROM service_link_uploads WHERE digest=?",
                    &digest,
                )?
            {
                tx.execute("DELETE FROM service_uploads WHERE digest=?", [digest])?;
            }
        }
        Ok(())
    }

    fn trash_state(&self, gone: Vec<GoneItem>, kept: Vec<KeptItem>) -> Result<TrashState> {
        Ok(TrashState {
            done: None,
            gone,
            drafts: None,
            kept,
            retention: self
                .offers
                .empty_trash
                .then(|| self.db.read_with(retention))
                .transpose()?,
        })
    }

    fn told(&self, done: Outcome) -> Result<TrashState> {
        let gone = self
            .db
            .read_with(|tx| done.gone.iter().map(|s| gone(tx, s)).collect())?;
        Ok(TrashState {
            done: Some(true),
            drafts: (!done.drafts.is_empty()).then_some(done.drafts),
            ..self.trash_state(gone, vec![])?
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
                let mut plan = Plan::new();
                for item in &q.sessions {
                    ensure!(
                        plan.insert(item.session.to_string(), (item.version, item.content))
                            .is_none(),
                        "not accepted: a session is named twice"
                    );
                }
                let drafts = q.drafts.as_deref().unwrap_or_default();
                ensure!(
                    !plan.is_empty() || !drafts.is_empty() || q.folders.is_some(),
                    "not accepted: nothing is named"
                );
                let erase = || {
                    self.erase_all(
                        Some((&who, &q.operation)),
                        &plan,
                        drafts,
                        q.folders.as_ref(),
                        &Swept::default(),
                    )
                };
                let mut done = erase()?;
                // The whole deletion takes the turn to write. It is asked once
                // more when the workspaces are closed, not while they close.
                if let Err(kept) = &done
                    && self.close_kept(kept, CLOSE_WAIT)?
                {
                    done = erase()?;
                }
                match done {
                    Ok(done) => self.told(done),
                    Err(kept) => Ok(TrashState {
                        done: Some(false),
                        ..self.trash_state(vec![], kept)?
                    }),
                }
            }
            TrashAsk::Erased(q) => {
                ensure!(!self.db.needs_review(), "review required");
                // A plan that is still on its way comes too late after this.
                let done = self.db.write_with(|tx| {
                    if let Some(row) = plan_row(tx, &who, &q.operation)? {
                        return Ok(row.1);
                    }
                    record(tx, &who, &q.operation, None)?;
                    Ok(None)
                })?;
                match done {
                    Some(done) => {
                        self.overwrite(&done.gone)?;
                        self.told(done)
                    }
                    None => Ok(TrashState {
                        done: Some(false),
                        ..self.trash_state(vec![], vec![])?
                    }),
                }
            }
            TrashAsk::Gone(q) => {
                self.settle_these(&q.sessions)?;
                let gone = self.db.read_with(|tx| {
                    let mut found = Vec::new();
                    for s in &q.sessions {
                        if deleted(tx, s)? && rest::finished(tx, s)? {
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

    /// Counts the time since the last look and deletes what waited long enough.
    /// `steady` never jumps, unlike the clock of the day. Where both disagree
    /// nothing counts, and what is due must be due at two looks after that. A
    /// write to a session begins its time again, see `content`.
    pub(crate) fn expire_trash(&self, steady: impl Fn() -> u64) -> Result<Vec<String>> {
        if !self.offers.empty_trash || self.db.needs_review() {
            return Ok(vec![]);
        }
        // Before the clocks are read: what comes later waited for nothing yet.
        let (held, beside) = self
            .db
            .read_with(|tx| Ok((lying(tx, 0)?, trash_waits::held(tx, &self.offers)?)))?;
        let steady = steady();
        let day = (self.now)();
        let before = {
            let mut looks = self.observed.lock().expect("looks at the Trash");
            let last = looks.last.replace((steady, day, held, beside));
            let due = std::mem::take(&mut looks.due);
            last.map(|last| (last, due))
        };
        let Some(((steady_before, day_before, there, beside), before)) = before else {
            return Ok(vec![]);
        };
        let passed = steady.saturating_sub(steady_before);
        let shown = day.checked_sub(day_before);
        if shown.is_none_or(|shown| shown.abs_diff(passed) > DRIFT_MS) {
            return Ok(vec![]);
        }
        let due = self.db.write_with(|tx| {
            // One that was written to since the last look began again with that.
            for (s, seen) in lying(tx, 0)? {
                if there.get(&s) == Some(&seen) {
                    tx.execute(
                        "UPDATE service_trash_moves SET waited=waited+? WHERE session=?",
                        (passed.min(STEP_MS), &s),
                    )?;
                }
            }
            trash_waits::count(tx, &self.offers, &beside, passed.min(STEP_MS))?;
            let wait = retention(tx)?.days * DAY_MS;
            Ok((lying(tx, wait)?, trash_waits::due(tx, &self.offers, wait)?))
        })?;
        self.observed.lock().expect("looks at the Trash").due = due.clone();
        let (mut both, mut beside) = due;
        both.retain(|s, seen| before.0.get(s) == Some(seen));
        beside.retain(|key, mark| before.1.get(key) == Some(mark));
        let mut done: BTreeSet<String> = BTreeSet::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut opened: BTreeSet<String> = BTreeSet::new();
        // All that are tied together, or none of them.
        let folders = beside
            .keys()
            .filter(|key| key.0 == "folder")
            .map(|key| &key.2);
        let starts = (both.keys().map(|s| (Some(s), None))).chain(folders.map(|f| (None, Some(f))));
        for (session, folder) in starts {
            if session.is_some_and(|s| seen.contains(s))
                || folder.is_some_and(|f| opened.contains(f))
            {
                continue;
            }
            let Ok((unit, swept)) = self.db.read_with(|tx| {
                let unit =
                    trash_waits::unit(tx, session.map(String::as_str), folder.map(String::as_str))?;
                let swept = trash_waits::sweep(tx, &unit.folders, &beside)?;
                Ok((unit, swept))
            }) else {
                eprintln!("Could not inspect a Trash group. Retrying next sweep.");
                continue;
            };
            let plan: Option<Plan> = (unit.sessions.iter())
                .map(|s| both.get(s).map(|seen| (s.clone(), *seen)))
                .collect();
            seen.extend(unit.sessions);
            opened.extend(unit.folders);
            if let (Some(plan), Some(swept)) = (plan, swept) {
                done.extend(self.sweep_group(&plan, &swept));
            }
        }
        for swept in self.db.read_with(|tx| trash_waits::loose(tx, &beside))? {
            self.sweep_group(&Plan::new(), &swept);
        }
        Ok(done.into_iter().collect())
    }

    fn sweep_group(&self, plan: &Plan, swept: &Swept) -> Vec<String> {
        self.expired(plan, swept).unwrap_or_else(|_| {
            eprintln!("Could not erase a Trash group. Checking it next sweep.");
            Vec::new()
        })
    }

    /// Closes the workspaces on other Machines once nothing else keeps any of
    /// these sessions. Says whether all are closed within this time.
    fn close_kept(&self, kept: &[KeptItem], wait: std::time::Duration) -> Result<bool> {
        use crate::execution::Closing;
        let Some(router) = self.closer() else {
            return Ok(false);
        };
        if kept.is_empty() || kept.iter().any(|k| k.reason != CLOSES) {
            return Ok(false);
        }
        let end = clock::Instant::now() + wait;
        loop {
            let (mut closed, mut offline) = (true, false);
            for item in kept {
                let now = router.close(&item.session)?;
                closed &= now == Closing::Done;
                offline |= now == Closing::Offline;
            }
            if closed || offline || clock::Instant::now() >= end {
                return Ok(closed);
            }
            clock::block(std::time::Duration::from_millis(200));
        }
    }

    /// A refusal is asked again at the next look, as it is then.
    fn expired(&self, plan: &Plan, swept: &Swept) -> Result<Vec<String>> {
        match self.erase_all(None, plan, &[], None, swept) {
            Ok(Ok(outcome)) => Ok(outcome.gone),
            // The next look finds them closed.
            Ok(Err(kept)) => self
                .close_kept(&kept, std::time::Duration::ZERO)
                .map(|_| vec![]),
            Err(error) if error.to_string().starts_with("not accepted: ") => Ok(vec![]),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn is_deleted(db: &Journal, session: &str) -> Result<bool> {
        db.read_with(|tx| deleted(tx, session))
    }

    /// A restart can have come between a deletion and what follows it.
    pub(crate) fn recall_deletions(&self) -> Result<()> {
        let left = self.remains()?.into_iter().map(|item| item.session);
        let left: Vec<_> = left.chain(self.db.read_with(rest::unfinished)?).collect();
        let mut fresh = self.erased.lock().expect("fresh deletions");
        for session in left {
            fresh.insert(session, (clock::Instant::now(), false));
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
        // Each on its own: one that fails is tried again with the next sweep.
        let mut failed = None;
        for s in sessions {
            failed = failed.or(self.erase_again(s).err());
        }
        failed.map_or(Ok(()), Err)
    }

    fn erase_again(&self, s: &str) -> Result<()> {
        // One that is not finished is taken whole by `settle_rest`.
        if !self
            .db
            .read_with(|tx| Ok(deleted(tx, s)? && rest::finished(tx, s)?))?
        {
            return Ok(());
        }
        self.take_rows(s)?;
        self.take_attached(&[s.to_owned()])?;
        if self.db.read_with(|tx| archive(tx, s))?.is_some() {
            return Ok(());
        }
        while self.db.secure_write_with(|tx| {
            if trim_some(tx, s, 0)? {
                return Ok(true);
            }
            trim(tx, s, 0).map(|()| false)
        })? {}
        Ok(())
    }

    /// What Machines may still have. The caller asks each of them.
    pub(crate) fn remains(&self) -> Result<Vec<Remains>> {
        self.db.read_with(|tx| {
            // A reader without this offer can still have pending stops from
            // earlier versions. Never infer ownership of those checkouts.
            let sql = if tx.table_exists(None, "service_checkout_cleanup")? {
                "SELECT d.session,d.machine,d.tree,c.owner,
                        d.archive>0 OR EXISTS(SELECT 1 FROM service_projects p JOIN service_worktrees w USING(session)
                            WHERE w.name=d.tree OR (p.machine=d.machine AND (p.cwd=c.checkout OR w.candidate=c.checkout))),
                        c.project,c.checkout,c.proof FROM service_deletions d
                        LEFT JOIN service_checkout_cleanup c ON c.session=d.session AND (c.machine=d.machine OR c.machine IS NULL)
                     WHERE d.cleaned=0 AND d.machine IS NOT NULL
                 UNION ALL
                 -- The copied worktree of a managed call that reads no more.
                 SELECT e.caller,c.machine,w.name,NULL,
                        EXISTS(SELECT 1 FROM service_worktrees o WHERE o.name=w.name AND o.session<>e.caller),
                        c.project,c.checkout,c.proof FROM agent_operations e
                        JOIN service_checkout_cleanup c ON c.session=e.caller
                        JOIN service_worktrees w ON w.session=e.caller
                     WHERE e.operation='reads/ended' AND json_extract(e.receipt,'$.removed')=0
                        AND c.machine IS NOT NULL ORDER BY 1"
            } else {
                "SELECT session,machine,tree,NULL,archive>0,NULL,NULL,NULL FROM service_deletions
                 WHERE cleaned=0 AND machine IS NOT NULL ORDER BY session"
            };
            Ok(tx.prepare(sql)?
                .query_map([], |r| {
                    Ok(Remains {
                        session: r.get(0)?,
                        machine: r.get(1)?,
                        tree: r.get(2)?,
                        owner:r.get(3)?,
                        linked:r.get(4)?,
                        request:match r.get::<_,Option<String>>(7)? {
                            Some(proof)=>Some(machine_wire::RetireCheckout{retire:r.get(0)?,project:r.get(5)?,checkout:r.get(6)?,proof}),
                            None=>None,
                        },
                    })
                })?
                .collect::<rusqlite::Result<_>>()?)
        })
    }

    pub(crate) fn cleaned(&self, session: &str) -> Result<()> {
        self.db.write_with(|tx| {
            if tx.table_exists(None, "service_checkout_cleanup")? {
                tx.execute(
                    "DELETE FROM service_checkout_cleanup WHERE session=?",
                    [session],
                )?;
            }
            tx.execute(
                "UPDATE service_deletions SET cleaned=1 WHERE session=?",
                [session],
            )?;
            calls::rounds::removed(tx, session)
        })?;
        self.settle_these(&[session])
    }

    /// Why it stays there, if so, the number of its move, and how long it
    /// waited. The last one of all that are tied to it counts, as in `expire_trash`.
    pub(super) fn describe_trash(
        &self,
        tx: &Transaction<'_>,
        s: &str,
        cursor: &Value,
    ) -> Result<(Option<String>, Option<u64>, Option<u64>)> {
        if !self.erases() {
            return Ok((None, version(tx, s)?, None));
        }
        let mut kept = self
            .obstacle(tx, s, cursor, &BTreeSet::new())?
            .filter(|o| o.until == Until::Person)
            .map(|o| o.reason);
        // Its folder goes with all that is in it, so the last of them counts.
        let unit = trash_waits::unit(tx, Some(s), None)?;
        let mut least = trash_waits::least(tx, &unit.folders)?;
        for one in &unit.sessions {
            if let Some(ms) = waited(tx, one)? {
                least = Some(least.map_or(ms, |l: u64| l.min(ms)));
            }
        }
        for one in circle(tx, s)? {
            if kept.is_none()
                && exists(
                    tx,
                    "SELECT 1 FROM agent_calls WHERE caller=? AND child NOT IN (SELECT session FROM service_trash_moves JOIN service_trash USING(session,since))
                     AND EXISTS(SELECT 1 FROM service_sessions WHERE session=child)",
                    &one,
                )?
            {
                kept = Some("a session it started is outside Trash, move that one first".into());
            }
        }
        Ok((
            kept,
            version(tx, s)?,
            least.filter(|_| self.offers.empty_trash),
        ))
    }
}

/// What waited at least so long: the number of its move, and of what it holds.
/// One whose number nobody can say is not there, so it never becomes due.
fn lying(tx: &Transaction<'_>, wait: u64) -> Result<Plan> {
    let rows = tx
        .prepare("SELECT session,version FROM service_trash_moves WHERE waited>=?")?
        .query_map([wait], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<Vec<(String, u64)>>>()?;
    let mut all = Plan::new();
    for (s, version) in rows {
        if let Some(content) = content::version(tx, &s)? {
            all.insert(s, (version, content));
        }
    }
    Ok(all)
}

/// How long the service saw it in the Trash, with nothing written to it.
pub(super) fn waited(tx: &Transaction<'_>, s: &str) -> Result<Option<u64>> {
    Ok(tx
        .query_row(
            "SELECT waited FROM service_trash_moves JOIN service_trash USING(session,since) WHERE session=?",
            [s],
            |r| r.get(0),
        )
        .optional()?)
}

fn keep(kept: &mut Vec<Kept>, s: &str, reason: &str) -> Result<()> {
    kept.push(Kept {
        item: KeptItem {
            session: s.parse().map_err(|_| anyhow::anyhow!("invalid session"))?,
            reason: reason.chars().take(256).collect(),
        },
        soon: false,
    });
    Ok(())
}

/// Checks all of them before the first one goes.
fn take_drafts(tx: &Transaction<'_>, owner: &str, drafts: &[TrashDraft]) -> Result<Vec<DraftGone>> {
    // Keep the library request bound. The enclosing erase transaction rolls
    // back earlier batches and the rest of the tree if even the last row fails.
    let mut gone = Vec::with_capacity(drafts.len());
    for batch in drafts.chunks(library::PURGE_LIMIT) {
        gone.extend(take_batch(tx, owner, batch)?);
    }
    Ok(gone)
}

fn take_batch(tx: &Transaction<'_>, owner: &str, drafts: &[TrashDraft]) -> Result<Vec<DraftGone>> {
    let targets = drafts.iter().map(|d| {
        Ok(library::Target {
            id: d.id.to_string(),
            expected_revision: d.revision.try_into()?,
            expected_trashed_at_ms: d.trashed_ms.try_into()?,
        })
    });
    let targets = targets.collect::<Result<Vec<_>>>()?;
    let (code, said) = library::purge(tx, owner, library::Purge { targets }, true)?;
    ensure!(
        code.is_success(),
        "not accepted: a draft changed since Trash was opened. Nothing was deleted"
    );
    let gone = said["entries"].as_array().into_iter().flatten();
    Ok(serde_json::from_value(
        gone.map(|d| json!({"id":d["id"],"revision":d["revision"]}))
            .collect(),
    )?)
}

/// How long a person waits for that. A Machine needs at most this to end one.
const CLOSE_WAIT: std::time::Duration = std::time::Duration::from_secs(25);
/// The Machine with its files has to confirm this first.
const CLOSES: &str = "its workspace on another Machine is not closed yet, try again";
const CHANGED: &str = "not accepted: its files changed meanwhile, try again";
const STAYS: &str = "not accepted: something in the plan stays in Trash";

type PlanRow = (Option<Vec<u8>>, Option<Outcome>);
/// A plan that ended, or that was asked for before it arrived.
fn plan_row(tx: &Transaction<'_>, who: &Principal, operation: &str) -> Result<Option<PlanRow>> {
    type Raw = (String, Option<Vec<u8>>, Option<Vec<u8>>);
    let row: Option<Raw> = tx
        .query_row(
            "SELECT owner,plan,done FROM service_trash_plans WHERE operation=?",
            [operation],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((owner, plan, done)) = row else {
        return Ok(None);
    };
    ensure!(
        owner == serde_json::to_string(who)?,
        "not accepted: person required"
    );
    let done = done
        .map(|raw| {
            let (gone, drafts) = serde_json::from_slice(&raw)?;
            anyhow::Ok(Outcome { gone, drafts })
        })
        .transpose()?;
    Ok(Some((plan, done)))
}
fn planned(
    tx: &Transaction<'_>,
    who: &Principal,
    operation: &str,
    plan: &[u8],
) -> Result<Option<Outcome>> {
    let Some((prior, done)) = plan_row(tx, who, operation)? else {
        return Ok(None);
    };
    ensure!(
        prior.as_deref() == Some(plan) && done.is_some(),
        "not accepted: this plan came too late. Nothing was deleted"
    );
    Ok(done)
}
fn record(
    tx: &Transaction<'_>,
    who: &Principal,
    operation: &str,
    done: Option<(&[u8], &Outcome)>,
) -> Result<()> {
    let body = done
        .map(|(_, done)| serde_json::to_vec(&(&done.gone, &done.drafts)))
        .transpose()?;
    tx.execute(
        "INSERT INTO service_trash_plans VALUES(?,?,?,?)",
        (
            operation,
            serde_json::to_string(who)?,
            done.map(|(plan, _)| plan),
            body,
        ),
    )?;
    tx.execute(
        "DELETE FROM service_trash_plans WHERE rowid<=(SELECT max(rowid) FROM service_trash_plans)-?",
        [RECEIPTS],
    )?;
    Ok(())
}

impl Joined {
    /// Whether what this person reads can come from this session.
    pub(crate) fn may_read(tx: &Transaction<'_>, person: &str, session: &str) -> Result<bool> {
        Ok(Self::registration_in(tx, session)?
            .is_some_and(|reg| reg.owner.manager().is_none_or(|subject| subject == person)))
    }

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
pub(crate) mod tests {
    mod documents;
    use super::*;

    pub(crate) struct Shelf {
        _dir: tempfile::TempDir,
        pub(super) path: std::path::PathBuf,
        joined: Joined,
        now: Arc<std::sync::atomic::AtomicU64>,
        steady: std::sync::atomic::AtomicU64,
    }
    impl Shelf {
        pub(crate) fn new() -> Result<Self> {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("ledger");
            let db = Journal::create(&path, &dir.path().join("witness"))?;
            Joined::install_events(&db)?;
            db.write_with(project::install_cleanup)?;
            db.write_with(|tx| {
                tx.execute_batch(include_str!("../host/login/schema.sql"))?;
                tx.execute_batch(include_str!("../host/login/resets.sql"))?;
                super::super::renewal::install(tx)?;
                crate::host::install_reader_schema(tx)?;
                Ok(tx.execute_batch(session_push::SCHEMA)?)
            })?;
            Ok(Self::from_db(dir, path, db))
        }

        pub(super) fn root(&self) -> std::path::PathBuf {
            self._dir.path().to_owned()
        }

        pub(crate) fn close(self) -> tempfile::TempDir {
            drop(self.joined);
            self._dir
        }

        // Only copy a closed fixture. Each case owns its database, witness,
        // owner counter, locks, clock and subsequent transactions.
        pub(crate) fn copy_from(seed: &tempfile::TempDir) -> Result<Self> {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("ledger");
            std::fs::create_dir(&path)?;
            for entry in std::fs::read_dir(seed.path().join("ledger"))? {
                let entry = entry?;
                std::fs::copy(entry.path(), path.join(entry.file_name()))?;
            }
            for name in ["witness", "witness.lock"] {
                std::fs::copy(seed.path().join(name), dir.path().join(name))?;
            }
            let db = Journal::open(&path, &dir.path().join("witness"))?;
            ensure!(!db.needs_review(), "fixture did not reopen cleanly");
            // The content counters and triggers live only on the connection.
            content::install(&db)?;
            Ok(Self::from_db(dir, path, db))
        }

        pub(super) fn from_db(
            dir: tempfile::TempDir,
            path: std::path::PathBuf,
            db: Journal,
        ) -> Self {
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
            Self {
                _dir: dir,
                path,
                joined,
                now,
                steady: Default::default(),
            }
        }
        /// A quiet session with this queue, in Trash since the first moment.
        pub(crate) fn add(&self, s: &str, queue: &Value, effects: &Value) -> Result<()> {
            let reg = Registration {
                delegation: None,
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
                moved(tx, s, 1, s)
            })
        }
        pub(crate) fn db(&self) -> Journal {
            self.joined.db.clone()
        }
        pub(crate) fn texts(&self, sql: &str) -> Result<Vec<String>> {
            self.joined.db.read_with(|tx| {
                Ok(tx
                    .prepare(sql)?
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?)
            })
        }
        /// What the page is told of it: how many days it waited.
        fn shown(&self, s: &str) -> Result<Option<u64>> {
            let cursor = json!({"phase":"idle","queue":[],"current":null});
            let (_, _, ms) = self
                .joined
                .db
                .read_with(|tx| self.joined.describe_trash(tx, s, &cursor))?;
            Ok(ms.map(|ms| ms / DAY_MS))
        }
        pub(crate) fn run(&self, sql: &str) -> Result<()> {
            self.joined.db.write_with(|tx| Ok(tx.execute_batch(sql)?))
        }
        pub(crate) fn service(&self) -> &Joined {
            &self.joined
        }
        pub(crate) fn with(
            mut self,
            change: impl FnOnce(Joined) -> Result<Joined>,
        ) -> Result<Self> {
            self.joined = change(self.joined)?;
            Ok(self)
        }
        /// Out of the Trash, with nothing else changed.
        pub(crate) fn lift(&self, s: &str) -> Result<()> {
            self.joined.db.write_with(|tx| {
                tx.execute("DELETE FROM service_trash WHERE session=?", [s])?;
                back(tx, s, (self.joined.now)())
            })
        }
        fn call(&self, caller: &str, child: &str, notice: &str) -> Result<()> {
            self.run(&format!(
                "INSERT INTO agent_calls VALUES('{caller}-{child}','{caller}','{child}','d',NULL,NULL,'task',
                 'scope','{child}','{caller}','t',1,'finished',2,'done','{notice}')"
            ))
        }
        pub(crate) fn plan(&self, sessions: &[&str]) -> Result<Vec<Value>> {
            sessions
                .iter()
                .map(|s| {
                    self.joined.db.read_with(|tx| {
                        let (version, content) = (version(tx, s)?, content::version(tx, s)?);
                        Ok(json!({"session":s,"version":version.unwrap_or(0),"content":content.unwrap_or(0)}))
                    })
                })
                .collect()
        }
        pub(super) fn ask(&self, ask: &Value) -> Result<TrashState> {
            let who = Caller::Person {
                subject: "owner".into(),
            };
            self.joined
                .trash_change(&who, &serde_json::from_value(ask.clone())?)
        }
        pub(crate) fn erase_as(&self, operation: &str, plan: &[Value]) -> Result<TrashState> {
            self.ask(&json!({"tag":"erase","operation":operation,"sessions":plan}))
        }
        pub(crate) fn erase(&self, sessions: &[&str]) -> Result<Vec<String>> {
            let state =
                self.erase_as(&format!("e-{}", sessions.join("-")), &self.plan(sessions)?)?;
            ensure!(state.kept.is_empty(), "{:?}", state.kept[0].reason);
            Ok(state.gone.iter().map(|g| g.session.to_string()).collect())
        }
        fn refusal(&self, s: &str) -> Result<String> {
            Ok(self.erase(&[s]).err().context("was deleted")?.to_string())
        }
        /// Back and to the Trash again, at the same moment as before.
        fn replace(&self, s: &str) -> Result<()> {
            self.joined.db.write_with(|tx| {
                back(tx, s, (self.joined.now)())?;
                moved(tx, s, 1, "again")
            })
        }
        fn waited(&self, s: &str, days: u64) -> Result<()> {
            self.run(&format!(
                "UPDATE service_trash_moves SET waited={} WHERE session='{s}'",
                days * DAY_MS
            ))
        }
        /// One look after both clocks went on by a minute.
        fn look(&self) -> Result<Vec<String>> {
            self.jump(60_000, 60_000)
        }
        fn jump(&self, day: i64, steady: u64) -> Result<Vec<String>> {
            use std::sync::atomic::Ordering::Relaxed;
            self.now
                .store(self.now.load(Relaxed).saturating_add_signed(day), Relaxed);
            self.joined
                .expire_trash(|| self.steady.fetch_add(steady, Relaxed) + steady)
        }
        fn count(&self, table: &str) -> Result<u64> {
            self.joined.db.read_with(|tx| {
                Ok(tx.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?)
            })
        }
        pub(crate) fn left(&self) -> Result<Vec<String>> {
            self.joined.db.read_with(|tx| {
                Ok(tx
                    .prepare("SELECT session FROM service_sessions ORDER BY session")?
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?)
            })
        }
    }

    #[test]
    fn what_the_translator_has_of_a_deleted_session_is_still_to_be_erased() -> Result<()> {
        let shelf = Shelf::new()?;
        for s in ["a", "b"] {
            shelf.add(s, &json!([]), &json!([]))?;
        }
        let shown = shelf.plan(&["a"])?;
        // Reading a translation is no change of the session.
        shelf.run(
            "INSERT INTO reader_sent VALUES(1,'p','la','here','a','pin',NULL),(2,'q','la','here','a',NULL,NULL),
             (3,'p','lb','here','b',NULL,NULL)",
        )?;
        assert_eq!(shelf.erase_as("one", &shown)?.gone.len(), 1);
        assert_eq!(
            shelf.texts("SELECT person||' '||library||' '||ifnull(session,'open') FROM reader_sent ORDER BY id")?,
            ["p la open", "q la open", "p lb b"]
        );
        Ok(())
    }

    #[test]
    fn only_the_named_sessions_go_and_only_as_they_were_shown() -> Result<()> {
        let shelf = Shelf::new()?;
        for s in ["child", "other", "root"] {
            shelf.add(s, &json!([]), &json!([]))?;
        }
        shelf.call("root", "child", "dropped")?;
        // A finished child that the plan does not name.
        assert!(shelf.refusal("root")?.contains("was not named"));
        // One that moved again since, here even at the same millisecond.
        let shown = shelf.plan(&["child", "other", "root"])?;
        shelf.replace("child")?;
        let state = shelf.erase_as("stale", &shown)?;
        assert_eq!((state.done, state.gone.len()), (Some(false), 0));
        assert_eq!(state.kept.len(), 1);
        assert!(state.kept[0].reason.contains("as it was shown"));
        // One that a person took back.
        let shown = shelf.plan(&["child", "other", "root"])?;
        shelf.run("DELETE FROM service_trash WHERE session='other'")?;
        assert_eq!(shelf.erase_as("back", &shown)?.gone.len(), 0);
        assert_eq!(shelf.left()?, ["child", "other", "root"]);
        assert_eq!(shelf.erase(&["root", "child"])?, ["child", "root"]);
        assert_eq!(shelf.left()?, ["other"]);
        Ok(())
    }

    #[test]
    fn one_question_deletes_once_and_its_answer_stays() -> Result<()> {
        let shelf = Shelf::new()?;
        for s in ["a", "b"] {
            shelf.add(s, &json!([]), &json!([]))?;
        }
        let plan = shelf.plan(&["a"])?;
        let ask = |operation: &str| shelf.ask(&json!({"tag":"erased","operation":operation}));
        // It was asked for before it arrived, so it never counts.
        assert_eq!(ask("late")?.done, Some(false));
        assert!(shelf.erase_as("late", &plan).is_err());
        assert_eq!(shelf.left()?.len(), 2);
        assert_eq!(shelf.erase_as("one", &plan)?.done, Some(true));
        for state in [ask("one")?, shelf.erase_as("one", &plan)?] {
            assert_eq!(state.done, Some(true));
            assert_eq!(state.gone[0].session.to_string(), "a");
        }
        assert!(shelf.erase_as("one", &shelf.plan(&["b"])?).is_err());
        assert!(
            shelf.erase_as("two", &plan)?.kept[0]
                .reason
                .contains("already deleted")
        );
        let other = Caller::Person {
            subject: "other".into(),
        };
        let ask = serde_json::from_value(json!({"tag":"erased","operation":"one"}))?;
        assert!(shelf.joined.trash_change(&other, &ask).is_err());
        assert_eq!(shelf.left()?, ["b"]);
        Ok(())
    }

    #[test]
    fn drafts_go_with_the_sessions_or_stay() -> Result<()> {
        let shelf = Shelf::new()?;
        shelf.add("a", &json!([]), &json!([]))?;
        let doc = json!({"id":"d","kind":"document","title":"t","parent_id":null,"body":"b","revision":3,
            "body_revision":1,"metadata_revision":1,"updated_at_ms":5,"deleted":true,"trashed_at_ms":5});
        shelf.run(&format!("INSERT INTO library_documents VALUES('owner','d',CAST('{doc}' AS BLOB),CAST('{doc}' AS BLOB))"))?;
        let erase = |operation: &str, revision: u64, plan: Vec<Value>| {
            shelf.ask(&json!({"tag":"erase","operation":operation,"sessions":plan,
                "drafts":[{"id":"d","revision":revision,"trashed_ms":5}]}))
        };
        let plan = shelf.plan(&["a"])?;
        shelf.replace("a")?;
        assert_eq!(erase("stale", 3, plan)?.done, Some(false));
        assert_eq!(shelf.count("library_documents")?, 1);
        assert!(erase("draft", 2, shelf.plan(&["a"])?).is_err());
        assert_eq!(
            (shelf.count("library_documents")?, shelf.left()?.len()),
            (1, 1)
        );
        let state = erase("both", 3, shelf.plan(&["a"])?)?;
        assert_eq!(state.drafts.context("drafts")?[0].revision, 4);
        assert_eq!(
            (shelf.count("library_documents")?, shelf.left()?.len()),
            (0, 0)
        );
        Ok(())
    }

    /// Folder `f` with `inner` inside. Session `a` is in the first one, `b` in the
    /// second, and both hold a draft. All of it went to Trash as one folder.
    fn filed() -> Result<Shelf> {
        filed_with(0)
    }

    fn folder_offers(mut shelf: Shelf) -> Shelf {
        shelf.joined.offers = manage::Offers {
            folders: true,
            folder_trash: true,
            draft_library: true,
            ..shelf.joined.offers.clone()
        };
        shelf
    }

    fn filed_with(extra: usize) -> Result<Shelf> {
        let shelf = folder_offers(Shelf::new()?);
        shelf.run(
            "INSERT INTO service_folders VALUES('f','First',NULL,0,NULL),('inner','Inner','f',0,NULL);",
        )?;
        for (s, folder) in [("a", "f"), ("b", "inner")] {
            shelf.add(s, &json!([]), &json!([]))?;
            shelf.lift(s)?;
            shelf.run(&format!(
                "INSERT INTO service_places VALUES('{s}','{folder}')"
            ))?;
            shelf.draft(&format!("d-{s}"), Some(folder), "text")?;
        }
        if extra > 0 {
            // Only seed the pre-existing documents. Going to Trash, waiting,
            // both purge batches and any rollback still use the real writes.
            shelf.draft("extra-0", Some("inner"), "more")?;
            shelf.db().write_with(|tx| {
                let mut doc = library::document(tx, "owner", "extra-0")?.context("seed draft")?;
                for i in 1..extra {
                    doc.id = format!("extra-{i}");
                    doc.title.clone_from(&doc.id);
                    library::save(tx, "owner", &doc)?;
                }
                Ok(())
            })?;
        }
        shelf.away("f", "one")?;
        Ok(shelf)
    }
    impl Shelf {
        fn mutate(&self, id: &str, expected: i64, change: Value) -> Result<Value> {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let m =
                serde_json::from_value(json!({"operation_id":format!("m-{n}"),"document_id":id,
                "expected_revision":expected,"change":change}))?;
            let now = i64::try_from((self.joined.now)())?;
            let (code, said) =
                (self.joined.db).write_with(|tx| library::mutate(tx, "owner", m, now, false))?;
            ensure!(code.is_success(), "{said}");
            Ok(said)
        }
        fn draft(&self, id: &str, folder: Option<&str>, body: &str) -> Result<Value> {
            self.mutate(
                id,
                0,
                json!({"type":"create","kind":"document","title":id,"parent_id":folder,"body":body}),
            )
        }
        fn folder_change(&self, operation: &str, mut change: Value) -> Result<Folders> {
            let who = Caller::Person {
                subject: "owner".into(),
            };
            change["revision"] = json!(self.joined.folders(&who)?.revision);
            let ask = json!({"operation":operation,"change":change});
            self.joined.arrange(&who, &serde_json::from_value(ask)?)
        }
        fn away(&self, folder: &str, operation: &str) -> Result<Folders> {
            self.folder_change(operation, json!({"tag":"folder_trash","id":folder}))
        }
        /// All that the page shows of Trash, as it names it.
        fn all(&self, operation: &str) -> Result<Value> {
            let who = Caller::Person {
                subject: "owner".into(),
            };
            let now = self.joined.folders(&who)?;
            let folders: Vec<Value> = (now.folders.iter())
                .filter(|f| f.trashed_ms.is_some())
                .map(|f| json!({"id":f.id,"batch":f.trash_batch,"trashed_ms":f.trashed_ms}))
                .collect();
            let drafts = self.texts(
                "SELECT json_object('id',id,'revision',json_extract(CAST(metadata AS TEXT),'$.revision'),'trashed_ms',
                 coalesce(json_extract(CAST(metadata AS TEXT),'$.trashed_at_ms'),since)) FROM library_documents
                 LEFT JOIN service_folder_trash ON folder=json_extract(CAST(metadata AS TEXT),'$.parent_id')
                 WHERE since IS NOT NULL OR json_extract(CAST(metadata AS TEXT),'$.deleted') ORDER BY id",
            )?;
            let drafts = drafts
                .iter()
                .map(|d| Ok(serde_json::from_str(d)?))
                .collect::<Result<Vec<Value>>>()?;
            let sessions = self.texts("SELECT session FROM service_trash ORDER BY session")?;
            let sessions: Vec<&str> = sessions.iter().map(String::as_str).collect();
            let mut plan =
                json!({"tag":"erase","operation":operation,"sessions":self.plan(&sessions)?});
            if !drafts.is_empty() {
                plan["drafts"] = json!(drafts);
            }
            if !folders.is_empty() {
                plan["folders"] = json!({"revision":now.revision,"items":folders});
            }
            Ok(plan)
        }
        /// Sessions, folders and drafts that are still there.
        fn there(&self) -> Result<(u64, u64, u64)> {
            Ok((
                self.count("service_sessions")?,
                self.count("service_folders")?,
                self.count("library_documents")?,
            ))
        }
        /// So long as if nothing had happened for these days.
        fn all_waited(&self, days: u64) -> Result<()> {
            let ms = days * DAY_MS;
            self.run(&format!(
                "UPDATE service_trash_moves SET waited={ms};
                 UPDATE service_trash_waits SET waited={ms} WHERE kind<>'last'"
            ))
        }
        fn looks(&self, times: u64) -> Result<Vec<String>> {
            let mut gone = Vec::new();
            for _ in 0..times {
                gone.extend(self.look()?);
            }
            Ok(gone)
        }
    }

    #[test]
    fn a_folder_goes_with_all_that_is_in_it_or_not_at_all() -> Result<()> {
        let shelf = filed()?;
        // With either of the two offers, as for a session.
        for offers in [(true, false), (false, true)] {
            let mut shelf = filed()?;
            (
                shelf.joined.offers.delete_permanently,
                shelf.joined.offers.empty_trash,
            ) = offers;
            let done = shelf.ask(&shelf.all("one-folder")?)?;
            assert_eq!(
                (done.done, done.drafts.map(|d| d.len())),
                (Some(true), Some(2))
            );
            assert_eq!(shelf.there()?, (0, 0, 0));
            assert_eq!(shelf.count("service_folder_trash_items")?, 0);
            assert_eq!(shelf.count("library_history")?, 0);
        }
        // Whatever the plan does not name keeps all of it.
        let plan = shelf.all("part")?;
        for list in ["sessions", "drafts"] {
            for n in 0..2 {
                let mut part = plan.clone();
                part[list].as_array_mut().context(list)?.remove(n);
                assert!(shelf.ask(&part).is_err(), "{part}");
                assert_eq!(shelf.there()?, (2, 2, 2));
            }
        }
        // Another person's draft is nobody's to delete.
        shelf.run(
            "INSERT INTO library_documents SELECT 'other','theirs',metadata,document FROM library_documents WHERE id='d-a'",
        )?;
        assert!(shelf.ask(&shelf.all("theirs")?).is_err());
        assert_eq!(shelf.there()?, (2, 2, 3));
        Ok(())
    }

    #[test]
    fn a_plan_for_a_folder_is_only_good_for_what_was_shown() -> Result<()> {
        type News = fn(&Shelf) -> Result<()>;
        let news: [(&str, News, (u64, u64, u64)); 7] = [
            (
                "an edited draft",
                |it| {
                    it.mutate("d-b", 1, json!({"type":"write","body":"more"}))
                        .map(drop)
                },
                (2, 2, 2),
            ),
            (
                "a draft that was moved out",
                |it| {
                    it.mutate("d-a", 1, json!({"type":"move","parent_id":null}))
                        .map(drop)
                },
                (2, 2, 2),
            ),
            (
                "a restored session",
                |it| {
                    let q = json!({"tag":"restore_shown","session":"b","operation":"back"});
                    let who = Principal::Person("owner".into());
                    it.joined
                        .restore_shown(&who, &serde_json::from_value(q)?)
                        .map(drop)
                },
                (2, 2, 2),
            ),
            (
                "a restored folder",
                |it| {
                    it.folder_change("back", json!({"tag":"folder_restore","id":"f"}))
                        .map(drop)
                },
                (2, 2, 2),
            ),
            // At the very same time by the clock.
            (
                "a folder that was moved again",
                |it| {
                    it.folder_change("back", json!({"tag":"folder_restore","id":"f"}))?;
                    it.away("f", "two").map(drop)
                },
                (2, 2, 2),
            ),
            (
                "a session that got something",
                |it| it.run("INSERT INTO service_drafts VALUES('a','late',1,x'01')"),
                (2, 2, 2),
            ),
            (
                "a new draft",
                |it| {
                    it.run("INSERT INTO library_documents SELECT owner,'late',CAST(replace(CAST(metadata AS TEXT),'d-a','late') AS BLOB),
                        CAST(replace(CAST(document AS TEXT),'d-a','late') AS BLOB) FROM library_documents WHERE id='d-a'")
                },
                (2, 2, 3),
            ),
        ];
        let seed = filed()?.close();
        for (name, change, left) in news {
            let shelf = folder_offers(Shelf::copy_from(&seed)?);
            let plan = shelf.all("stale")?;
            change(&shelf).context(name)?;
            assert_ne!(
                shelf.ask(&plan).ok().and_then(|s| s.done),
                Some(true),
                "{name}"
            );
            assert_eq!(shelf.there()?, left, "{name}");
        }
        Ok(())
    }

    #[test]
    fn disabled_purge_keeps_both_kinds_of_draft_and_explains_why() -> Result<()> {
        let shelf = filed()?;
        shelf.draft("loose", None, "alone")?;
        let moved = shelf.mutate("loose", 1, json!({"type":"trash"}))?;
        for (id, revision, at) in [
            ("loose", 2, moved["trashed_at_ms"].clone()),
            (
                "d-a",
                1,
                shelf.all("whole")?["folders"]["items"][0]["trashed_ms"].clone(),
            ),
        ] {
            let target =
                serde_json::from_value(json!({"targets":[{"id":id,"expected_revision":revision,
                "expected_trashed_at_ms":at}]}))?;
            let (code, body) = shelf
                .joined
                .db
                .write_with(|tx| library::purge(tx, "owner", target, false))?;
            assert_eq!(code.as_u16(), 409);
            assert!(body.to_string().contains("switched off"));
        }
        assert_eq!(shelf.there()?, (2, 2, 3));
        Ok(())
    }

    #[test]
    fn stale_direct_purge_cannot_match_a_move_after_clock_rollback() -> Result<()> {
        let shelf = filed()?;
        let at = shelf.all("whole")?["folders"]["items"][0]["trashed_ms"].clone();
        shelf.folder_change("back", json!({"tag":"folder_restore","id":"f"}))?;
        shelf.run("INSERT INTO service_folders VALUES('other','Other',NULL,0,NULL)")?;
        shelf.jump(-2000, 10)?;
        shelf.away("other", "second")?;
        shelf.jump(2000, 10)?;
        shelf.away("f", "again")?;
        let target = serde_json::from_value(json!({"targets":[{"id":"d-a","expected_revision":1,
            "expected_trashed_at_ms":at}]}))?;
        let (code, _) = shelf
            .joined
            .db
            .write_with(|tx| library::purge(tx, "owner", target, true))?;
        assert_eq!(code.as_u16(), 409);
        assert_eq!(shelf.count("library_documents")?, 2);
        Ok(())
    }

    #[test]
    fn a_draft_in_a_trashed_folder_can_go_alone() -> Result<()> {
        let mut shelf = filed()?;
        let plan = shelf.all("whole")?;
        let target = |revision: u64, at: &Value| -> Result<library::Purge> {
            Ok(serde_json::from_value(json!({"targets":[
                {"id":"d-a","expected_revision":revision,"expected_trashed_at_ms":at}]}))?)
        };
        let at = plan["folders"]["items"][0]["trashed_ms"].clone();
        let purge = |it: &Shelf, p: library::Purge| {
            let on = it.joined.erases();
            (it.joined.db)
                .write_with(|tx| library::purge(tx, "owner", p, on))
                .map(|(code, _)| code.as_u16())
        };
        // Not another text, another move or, without its offer, a live draft at all.
        assert_eq!(purge(&shelf, target(2, &at)?)?, 409);
        assert_eq!(purge(&shelf, target(1, &json!(5))?)?, 409);
        let offers = shelf.joined.offers.clone();
        shelf.joined.offers = manage::Offers::default();
        assert_eq!(purge(&shelf, target(1, &at)?)?, 409);
        shelf.joined.offers = offers;
        // The same millisecond is another move.
        shelf.folder_change("back", json!({"tag":"folder_restore","id":"f"}))?;
        assert_eq!(purge(&shelf, target(1, &at)?)?, 409);
        shelf.away("f", "again")?;
        assert_eq!(purge(&shelf, target(1, &at)?)?, 409);
        let at = shelf.all("now")?["folders"]["items"][0]["trashed_ms"].clone();
        assert_eq!(purge(&shelf, target(1, &at)?)?, 200);
        assert_eq!(shelf.there()?, (2, 2, 1));
        // What is left comes back with its folder.
        shelf.folder_change("home", json!({"tag":"folder_restore","id":"f"}))?;
        assert_eq!(shelf.count("service_trash")?, 0);
        Ok(())
    }

    #[test]
    fn a_session_in_a_trashed_folder_can_go_alone() -> Result<()> {
        let shelf = filed()?;
        let cursor = json!({"phase":"idle","queue":[],"current":null});
        let (kept, ..) =
            (shelf.joined.db).read_with(|tx| shelf.joined.describe_trash(tx, "a", &cursor))?;
        assert_eq!(kept, None, "the page would offer no deletion");
        assert_eq!(shelf.erase(&["a"])?, ["a"]);
        assert_eq!(shelf.there()?, (1, 2, 2));
        let back = shelf.folder_change("home", json!({"tag":"folder_restore","id":"f"}))?;
        assert_eq!(back.places.len(), 1);
        assert_eq!(shelf.count("service_trash")?, 0);
        assert_eq!(shelf.left()?, ["b"]);
        Ok(())
    }

    #[test]
    fn trash_clocks_use_the_last_member_and_only_own_loose_drafts() -> Result<()> {
        let shelf = filed()?;
        shelf.draft("loose", None, "alone")?;
        shelf.mutate("loose", 1, json!({"type":"trash"}))?;
        shelf.looks(2)?;
        shelf.all_waited(17)?;
        shelf.waited("b", 4)?;
        let shown = shelf.joined.trash_clocks("owner")?;
        assert_eq!(shown.len(), 3);
        for row in shown {
            let days = if row["draft"] == "loose" { 17 } else { 4 };
            assert_eq!(row["waited"], days * DAY_MS);
        }
        shelf.mutate("d-a", 1, json!({"type":"write","body":"changed"}))?;
        let public = shelf.joined.trash_clocks("other")?;
        assert_eq!(public.len(), 2);
        assert!(
            public
                .iter()
                .all(|r| r["waited"] == 0 && r["folder"].is_string())
        );
        Ok(())
    }

    #[test]
    fn sweep_large_folder_keeps_one_transaction_across_batches() -> Result<()> {
        let shelf = filed_with(499)?;
        shelf.looks(2)?;
        shelf.all_waited(31)?;
        assert_eq!(shelf.looks(2)?, ["a", "b"]);
        assert_eq!(shelf.there()?, (0, 0, 0));
        assert_eq!(shelf.count("library_purged")?, 501);
        Ok(())
    }

    #[test]
    fn sweep_large_folder_failure_does_not_block_other_entries() -> Result<()> {
        let shelf = filed_with(499)?;
        shelf.draft("loose", None, "alone")?;
        shelf.mutate("loose", 1, json!({"type":"trash"}))?;
        // Make the last insert fail, after all of the first batch.
        shelf.run("INSERT INTO library_purged VALUES('owner','extra-99',2)")?;
        shelf.looks(2)?;
        shelf.all_waited(31)?;
        shelf.looks(2)?;
        assert_eq!(shelf.there()?, (2, 2, 501));
        assert_eq!(
            shelf.texts("SELECT id FROM library_purged ORDER BY id")?,
            ["extra-99", "loose"]
        );
        shelf.run("DELETE FROM library_purged WHERE id='extra-99'")?;
        assert_eq!(shelf.looks(2)?, ["a", "b"]);
        Ok(())
    }

    #[test]
    fn the_sweep_takes_a_whole_folder_and_each_deleted_draft() -> Result<()> {
        let shelf = filed()?;
        shelf.draft("loose", None, "alone")?;
        shelf.mutate("loose", 1, json!({"type":"trash"}))?;
        shelf.draft("live", None, "never")?;
        assert!(shelf.looks(3)?.is_empty());
        assert_eq!(shelf.shown("a")?, Some(0));
        // One day before the end, and one that began later, keep the folder.
        shelf.all_waited(29)?;
        assert!(shelf.looks(3)?.is_empty());
        for late in [
            "UPDATE service_trash_waits SET waited=0 WHERE id='d-b'",
            "UPDATE service_trash_waits SET waited=0 WHERE id='inner'",
            "UPDATE service_trash_moves SET waited=0 WHERE session='b'",
        ] {
            shelf.all_waited(31)?;
            shelf.run(late)?;
            shelf.run("UPDATE service_trash_waits SET waited=0 WHERE id='loose'")?;
            assert_eq!(shelf.shown("a")?, Some(0), "{late}");
            assert!(shelf.looks(3)?.is_empty());
            assert_eq!(shelf.there()?, (2, 2, 4), "{late}");
        }
        // A session that must stay keeps its folder and all that is in it.
        shelf.run("INSERT INTO service_idle_queue VALUES('b',1)")?;
        shelf.all_waited(31)?;
        assert!(shelf.looks(3)?.is_empty());
        assert_eq!(shelf.there()?, (2, 2, 3), "only the loose draft went");
        shelf.run("DELETE FROM service_idle_queue")?;
        shelf.all_waited(31)?;
        assert!(shelf.look()?.is_empty(), "due at one look only");
        assert_eq!(shelf.look()?, ["a", "b"]);
        assert_eq!(shelf.there()?, (0, 0, 1));
        assert_eq!(shelf.texts("SELECT id FROM library_documents")?, ["live"]);
        shelf.look()?;
        assert_eq!(shelf.count("service_trash_waits WHERE kind<>'last'")?, 0);
        Ok(())
    }

    #[test]
    fn a_change_begins_the_time_of_a_draft_and_a_folder_again() -> Result<()> {
        type News = fn(&Shelf) -> Result<()>;
        let news: [News; 4] = [
            |it| {
                it.mutate("d-a", 1, json!({"type":"write","body":"new"}))
                    .map(drop)
            },
            |it| {
                it.folder_change("back", json!({"tag":"folder_restore","id":"f"}))?;
                it.away("f", "two").map(drop)
            },
            |it| {
                it.mutate("loose", 2, json!({"type":"restore"}))?;
                it.mutate("loose", 3, json!({"type":"trash"}))?;
                it.mutate("d-a", 1, json!({"type":"rename","title":"other"}))
                    .map(drop)
            },
            // The page is off, so nobody could take it back.
            |_| Ok(()),
        ];
        let shelf = filed()?;
        shelf.draft("loose", None, "alone")?;
        shelf.mutate("loose", 1, json!({"type":"trash"}))?;
        let seed = shelf.close();
        for (n, change) in news.into_iter().enumerate() {
            // Before the last look, and between the last look and the deletion.
            for looks in [1, 2] {
                let mut shelf = folder_offers(Shelf::copy_from(&seed)?);
                shelf.looks(2)?;
                shelf.all_waited(31)?;
                if n < 3 {
                    shelf.looks(looks - 1)?;
                    change(&shelf)?;
                    let seen = (shelf.joined.db)
                        .read_with(|tx| trash_waits::due(tx, &shelf.joined.offers, 30 * DAY_MS))?;
                    let is = |id: &str| seen.keys().any(|key| key.2 == id);
                    assert!(!is(if n == 1 { "f" } else { "d-a" }), "{n}");
                    assert_eq!(is("loose"), n != 2);
                } else {
                    shelf.joined.offers.draft_library = false;
                    shelf.joined.offers.folder_trash = false;
                }
                assert!(shelf.looks(4)?.is_empty(), "{n}");
                assert_eq!((shelf.there()?.0, shelf.there()?.1), (2, 2), "{n}");
                assert!(shelf.there()?.2 >= 2, "{n}");
            }
        }
        // The clocks count as they do for a session.
        let shelf = filed()?;
        shelf.looks(2)?;
        shelf.all_waited(29)?;
        let years = i64::try_from(4000 * DAY_MS)?;
        for jump in [years, -years] {
            assert!(shelf.jump(jump, 60_000)?.is_empty());
        }
        assert!(shelf.looks(3)?.is_empty());
        assert_eq!(shelf.there()?, (2, 2, 2));
        Ok(())
    }

    #[test]
    fn the_sweep_checks_the_state_again_in_its_own_commit() -> Result<()> {
        let shelf = filed()?;
        shelf.looks(2)?;
        shelf.all_waited(31)?;
        let (plan, swept) = shelf.joined.db.read_with(|tx| {
            let due = trash_waits::due(tx, &shelf.joined.offers, 30 * DAY_MS)?;
            let unit = trash_waits::unit(tx, Some("a"), None)?;
            assert_eq!((unit.sessions.len(), unit.folders.len()), (2, 2));
            let swept = trash_waits::sweep(tx, &unit.folders, &due)?.context("due")?;
            Ok((lying(tx, 30 * DAY_MS)?, swept))
        })?;
        // A session never goes without its folder by time.
        assert!(shelf.joined.expired(&plan, &Swept::default())?.is_empty());
        shelf.mutate("d-a", 1, json!({"type":"write","body":"new"}))?;
        assert!(shelf.joined.expired(&plan, &swept)?.is_empty());
        assert_eq!(shelf.there()?, (2, 2, 2));
        Ok(())
    }

    #[test]
    fn only_a_copy_names_the_beginning_of_a_deleted_session() -> Result<()> {
        let shelf = Shelf::new()?;
        for s in ["source", "middle", "copy", "other"] {
            shelf.add(s, &json!([]), &json!([]))?;
        }
        for (s, source) in [("middle", "source"), ("copy", "middle")] {
            shelf.run(&format!(
                "INSERT INTO service_forks VALUES('{s}','{source}',x'00','thread',NULL,'tree',3);
                 INSERT INTO service_frames(session,position,changed,epoch,seq) SELECT '{source}',value,1,'w',value FROM json_each('[1,2,3,4]')"
            ))?;
        }
        let by = |s: &str| shelf.joined.db.read_with(|tx| shown_by(tx, s));
        assert_eq!(by("source")?, ["source"]);
        shelf.run("INSERT INTO service_runs(session,revision,epoch,worker,exited) VALUES('copy',1,1,'w',1)")?;
        for s in ["middle", "source"] {
            shelf.run(&format!(
                "DELETE FROM service_sessions WHERE session='{s}';
                 DELETE FROM service_forks WHERE session='{s}';
                 INSERT INTO service_deletions VALUES('{s}',NULL,NULL,{},3,3,1)",
                if s == "middle" { "'source'" } else { "NULL" }
            ))?;
        }
        assert_eq!(by("source")?, ["copy"]);
        assert_eq!(by("middle")?, ["copy"]);
        shelf
            .run("DELETE FROM service_forks; DELETE FROM service_sessions WHERE session='copy'")?;
        assert!(by("source")?.is_empty(), "nobody shows it any more");
        assert!(by("unknown").is_err());
        Ok(())
    }

    #[test]
    fn trash_follows_visible_forks_but_not_separate_rows() -> Result<()> {
        let mut shelf = Shelf::new()?;
        shelf.joined.offers.trash_children = true;
        let who = Principal::Person("owner".into());
        let restore = |s: &str, operation: &str| {
            let q = serde_json::from_value(
                json!({"tag":"restore_shown","session":s,"operation":operation}),
            )?;
            shelf.joined.restore_shown(&who, &q)
        };
        for s in ["source", "copy", "deep", "apart", "filed", "older"] {
            shelf.add(s, &json!([]), &json!([]))?;
            if s != "older" {
                restore(s, "initial")?;
            }
            if s != "source" {
                let parent = if s == "deep" { "copy" } else { "source" };
                shelf.run(&format!("INSERT INTO service_forks VALUES('{s}','{parent}',x'00','thread',NULL,'tree',1)"))?;
            }
        }
        shelf.run(
            "INSERT INTO service_detached VALUES('apart');
                   INSERT INTO service_places VALUES('filed','elsewhere')",
        )?;
        let q = serde_json::from_value(
            json!({"tag":"trash","session":"source","operation":"away","children":true}),
        )?;
        shelf.joined.trash(&who, &q)?;
        shelf.joined.db.read_with(|tx| {
            let root = version(tx, "source")?.context("missing source")?;
            for child in ["copy", "deep"] {
                assert_eq!(trash_family::root(tx, child)?, Some(root));
            }
            for other in ["apart", "filed"] {
                assert!(version(tx, other)?.is_none());
            }
            assert!(trash_family::root(tx, "older")?.is_none());
            Ok(())
        })?;
        restore("source", "undo")?;
        assert_eq!(shelf.count("service_trash")?, 1);
        assert_eq!(shelf.count("service_trash_children")?, 0);
        Ok(())
    }

    #[test]
    fn parent_trash_is_atomic_and_restores_only_its_own_moves() -> Result<()> {
        let mut shelf = Shelf::new()?;
        for s in ["parent", "child", "deep", "separate"] {
            shelf.add(s, &json!([]), &json!([]))?;
        }
        for (parent, child) in [
            ("parent", "child"),
            ("child", "deep"),
            ("parent", "separate"),
        ] {
            shelf.call(parent, child, "dropped")?;
        }
        let who = Principal::Person("owner".into());
        let restore = |joined: &Joined, s: &str, op: &str| {
            let q =
                serde_json::from_value(json!({"tag":"restore_shown","session":s,"operation":op}))?;
            joined.restore_shown(&who, &q)
        };
        for s in ["parent", "child", "deep"] {
            restore(&shelf.joined, s, "initial")?;
        }
        let q: Trash = serde_json::from_value(
            json!({"tag":"trash","session":"parent","operation":"away","children":true}),
        )?;
        assert!(shelf.joined.trash(&who, &q).is_err());
        shelf.joined.offers.trash_children = true;
        shelf.run("UPDATE agent_calls SET state='needs_person' WHERE child='deep'")?;
        assert!(shelf.joined.trash(&who, &q).is_err());
        assert_eq!(shelf.count("service_trash")?, 1);
        shelf.run("UPDATE agent_calls SET state='finished' WHERE child='deep'")?;
        shelf.joined.trash(&who, &q)?;
        shelf.joined.trash(&who, &q)?;
        assert_eq!(shelf.count("service_trash")?, 4);
        shelf.joined.db.read_with(|tx| {
            let parent = version(tx, "parent")?.context("missing parent")?;
            for s in ["child", "deep"] {
                assert_eq!(trash_family::root(tx, s)?, Some(parent));
            }
            assert_eq!(trash_family::root(tx, "separate")?, None);
            Ok(())
        })?;
        restore(&shelf.joined, "deep", "alone")?;
        shelf.joined.trash(
            &who,
            &serde_json::from_value(json!({"tag":"trash","session":"deep","operation":"later"}))?,
        )?;
        restore(&shelf.joined, "parent", "undo")?;
        shelf.joined.trash(&who, &q)?;
        shelf.joined.db.read_with(|tx| {
            for s in ["parent", "child"] {
                assert!(version(tx, s)?.is_none());
            }
            for s in ["deep", "separate"] {
                assert!(version(tx, s)?.is_some());
            }
            let cursor = json!({"phase":"idle","queue":[]});
            assert_eq!(
                shelf.joined.describe_trash(tx, "separate", &cursor)?.0,
                None
            );
            Ok(())
        })?;
        Ok(())
    }

    #[test]
    fn a_held_parent_names_what_stops_it() -> Result<()> {
        let shelf = Shelf::new()?;
        for s in ["parent", "child"] {
            shelf.add(s, &json!([]), &json!([]))?;
        }
        shelf.call("parent", "child", "dropped")?;
        shelf.run("DELETE FROM service_trash WHERE session='child'")?;
        shelf.joined.db.read_with(|tx| {
            let reason = |queue: Value| {
                shelf
                    .joined
                    .describe_trash(tx, "parent", &json!({"phase":"idle","queue":queue}))?
                    .0
                    .context("missing reason")
            };
            assert!(reason(json!([]))?.contains("outside Trash"));
            assert!(reason(json!(["waiting"]))?.contains("prompts"));
            Ok(())
        })
    }

    #[test]
    fn stale_restore_leaves_due_draft_active() -> Result<()> {
        let shelf = Shelf::new()?;
        shelf.add("a", &json!([]), &json!([]))?;
        let who = Principal::Person("owner".into());
        let button = |op: &str| {
            let q = json!({"tag":"restore_shown","operation":op,"session":"a"});
            shelf
                .joined
                .restore_shown(&who, &serde_json::from_value(q)?)
        };
        let prior = shelf.joined.db.read_with(|tx| version(tx, "a"))?.unwrap();
        button("elsewhere")?;
        // Between the due time and the dispatcher's next poll.
        shelf.run(
            "INSERT INTO service_drafts VALUES('a','d',1,x'01');
            INSERT INTO draft_timers VALUES('a','d',1,1,x'01','schedule','demo')",
        )?;
        button("stale-button")?;
        let q = json!({"tag":"restore","operation":"undo","session":"a","version":prior});
        shelf.joined.restore(&who, &serde_json::from_value(q)?)?;
        shelf.joined.db.read_with(|tx| {
            let current: (i64, i64, i64) = tx.query_row(
                "SELECT d.revision,t.revision,t.due FROM service_drafts d
                 JOIN draft_timers t USING(session,id) WHERE d.session='a' AND d.id='d'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            assert_eq!(current, (1, 1, 1));
            Ok(())
        })
    }

    #[test]
    fn an_undo_never_takes_back_a_newer_move() -> Result<()> {
        let shelf = Shelf::new()?;
        shelf.add("a", &json!([]), &json!([]))?;
        let who = Principal::Person("owner".into());
        let restore = |operation: &str, version: Option<u64>| {
            let q = json!({"tag":"restore","operation":operation,"session":"a"});
            let mut q: Restore = serde_json::from_value(q)?;
            q.version = version;
            shelf.joined.restore(&who, &q)
        };
        let trash = |operation: &str| {
            let q = json!({"tag":"trash","operation":operation,"session":"a"});
            match shelf.joined.trash(&who, &serde_json::from_value(q)?)? {
                Response::Stored(stored) => Ok(stored.trash_version),
                _ => bail!("not stored"),
            }
        };
        let there = || shelf.joined.db.read_with(|tx| version(tx, "a"));
        // Without the number nobody knows which move it means.
        let error = restore("first", None).unwrap_err().to_string();
        assert!(error.contains("which move"), "{error}");
        assert!(there()?.is_some());
        // The button in Trash means what lies there.
        let q = json!({"tag":"restore_shown","operation":"button","session":"a"});
        shelf
            .joined
            .restore_shown(&who, &serde_json::from_value(q)?)?;
        assert_eq!(there()?, None);
        let mine = trash("mine")?;
        assert_eq!(mine, trash("mine")?, "the same receipt");
        restore("elsewhere", mine)?;
        let theirs = trash("theirs")?;
        assert!(theirs > mine);
        assert_eq!(trash("mine")?, None, "that move is over");
        assert!(restore("undo", mine).is_err());
        assert!(restore("undo", None).is_err());
        assert_eq!(there()?, theirs);
        restore("right", theirs)?;
        assert_eq!(there()?, None);
        Ok(())
    }

    fn trashed_fork(queue: Value) -> Result<Shelf> {
        let mut shelf = Shelf::new()?;
        shelf.joined.offers.trash_children = true;
        shelf.add("parent", &queue, &json!([]))?;
        shelf.add("fork", &json!([]), &json!([]))?;
        shelf.lift("parent")?;
        shelf.lift("fork")?;
        shelf.run(
            "INSERT INTO service_forks VALUES('fork','parent',x'00','thread',NULL,'tree',1)",
        )?;
        let q = serde_json::from_value(
            json!({"tag":"trash","session":"parent","operation":"away","children":true}),
        )?;
        shelf.joined.trash(&Principal::Person("owner".into()), &q)?;
        assert_eq!(shelf.count("service_trash_children")?, 1);
        Ok(shelf)
    }

    #[test]
    fn fork_expiry_keeps_the_child_of_a_kept_parent() -> Result<()> {
        let shelf = trashed_fork(json!([{"id":"waiting"}]))?;
        for s in ["parent", "fork"] {
            shelf.waited(s, 30)?;
        }
        for _ in 0..4 {
            assert!(shelf.look()?.is_empty());
        }
        assert_eq!(shelf.left()?, ["fork", "parent"]);
        Ok(())
    }

    #[test]
    fn fork_expiry_checks_both_moves_at_commit_and_uses_the_later_deadline() -> Result<()> {
        for (first, last) in [("parent", "fork"), ("fork", "parent")] {
            let shelf = trashed_fork(json!([]))?;
            shelf.waited(first, 30)?;
            shelf.waited(last, 12)?;
            let part = shelf.joined.db.read_with(|tx| lying(tx, 30 * DAY_MS))?;
            assert_eq!(part.len(), 1);
            assert!(
                shelf
                    .joined
                    .erase_all(None, &part, &[], None, &Swept::default())?
                    .is_err()
            );
            assert_eq!(shelf.shown(first)?, Some(12));
            shelf.waited(last, 30)?;
            assert!(shelf.look()?.is_empty());
            assert!(shelf.look()?.is_empty());
            assert_eq!(shelf.look()?, ["fork", "parent"]);
        }
        Ok(())
    }

    #[test]
    fn fork_expiry_does_not_bind_a_new_move_to_the_old_batch() -> Result<()> {
        let shelf = trashed_fork(json!([{"id":"waiting"}]))?;
        let old =
            shelf.texts("SELECT child_version||','||root_version FROM service_trash_children")?;
        shelf.lift("fork")?;
        let q =
            serde_json::from_value(json!({"tag":"trash","session":"fork","operation":"separate"}))?;
        shelf.joined.trash(&Principal::Person("owner".into()), &q)?;
        // An obsolete link cannot bind the new move, even with the same timestamp.
        shelf.run(&format!(
            "INSERT INTO service_trash_children VALUES('fork',{})",
            old[0]
        ))?;
        shelf.waited("fork", 30)?;
        assert!(shelf.look()?.is_empty());
        assert!(shelf.look()?.is_empty());
        assert_eq!(shelf.look()?, ["fork"]);
        assert_eq!(shelf.left()?, ["parent"]);
        Ok(())
    }

    #[test]
    fn each_session_waits_for_its_own_time() -> Result<()> {
        let shelf = Shelf::new()?;
        for s in ["alone", "child", "parent", "root", "used", "waits"] {
            let queue = if s == "waits" {
                json!([{"id":"x"}])
            } else {
                json!([])
            };
            shelf.add(s, &queue, &json!([]))?;
        }
        shelf.call("parent", "child", "dropped")?;
        shelf.call("root", "used", "dropped")?;
        shelf.run("DELETE FROM service_trash WHERE session='used'")?;
        for s in ["alone", "parent", "root", "waits"] {
            shelf.waited(s, 30)?;
        }
        // The first look only starts the count, the second one finds it due.
        assert!(shelf.look()?.is_empty());
        assert!(shelf.look()?.is_empty());
        assert_eq!(shelf.look()?, ["alone"]);
        shelf.waited("child", 30)?;
        assert!(shelf.look()?.is_empty());
        assert_eq!(shelf.look()?, ["child", "parent"]);
        assert!(shelf.look()?.is_empty());
        assert_eq!(shelf.left()?, ["root", "used", "waits"]);
        Ok(())
    }

    #[test]
    fn what_is_tied_together_goes_at_the_later_time_that_is_shown() -> Result<()> {
        for (old, young) in [("child", "parent"), ("parent", "child")] {
            let shelf = Shelf::new()?;
            for s in ["child", "grandchild", "parent"] {
                shelf.add(s, &json!([]), &json!([]))?;
            }
            shelf.call("parent", "child", "dropped")?;
            shelf.call("child", "grandchild", "dropped")?;
            shelf.waited("grandchild", 30)?;
            shelf.waited(old, 30)?;
            shelf.waited(young, 12)?;
            for s in ["child", "grandchild", "parent"] {
                assert_eq!(shelf.shown(s)?, Some(12), "{s}, {young} is young");
            }
            for _ in 0..4 {
                assert!(shelf.look()?.is_empty(), "{young} still waits");
            }
            // What is due does not go without the one that still waits.
            let part = shelf.joined.db.read_with(|tx| {
                let mut part = Plan::new();
                part.extend(lying(tx, 30 * DAY_MS)?);
                Ok(part)
            })?;
            assert_eq!(part.len(), 2);
            assert!(
                shelf
                    .joined
                    .erase_all(None, &part, &[], None, &Swept::default())?
                    .is_err()
            );
            shelf.waited(young, 30)?;
            assert!(shelf.look()?.is_empty());
            assert_eq!(shelf.look()?, ["child", "grandchild", "parent"]);
        }
        Ok(())
    }

    #[test]
    fn a_wrong_clock_makes_nothing_due() -> Result<()> {
        let shelf = Shelf::new()?;
        shelf.add("a", &json!([]), &json!([]))?;
        let day = i64::try_from(DAY_MS)?;
        shelf.look()?;
        for (wall, steady) in [
            (5000 * day, 60_000),
            (60_000, 60_000),
            (-4000 * day, 60_000),
            (60_000, 60_000),
            // The service was held up. Only a bounded part counts.
            (100 * day, 100 * DAY_MS),
            (60_000, 60_000),
            (60_000, 60_000),
        ] {
            assert!(shelf.jump(wall, steady)?.is_empty());
        }
        let ms = || shelf.joined.db.read_with(|tx| waited(tx, "a"));
        assert_eq!(ms()?, Some(4 * 60_000 + STEP_MS));
        // Due, but a jump asks for two more looks.
        shelf.waited("a", 30)?;
        assert!(shelf.look()?.is_empty());
        assert!(shelf.jump(day, 60_000)?.is_empty());
        assert!(shelf.look()?.is_empty());
        // A longer time chosen meanwhile counts, also for what was due.
        let shown = shelf.joined.db.read_with(|tx| lying(tx, 0))?;
        shelf.ask(&json!({"tag":"keep_for","operation":"k","revision":0,"days":31}))?;
        assert!(
            shelf
                .joined
                .erase_all(None, &shown, &[], None, &Swept::default())?
                .is_err()
        );
        assert!(shelf.look()?.is_empty());
        shelf.waited("a", 31)?;
        assert!(shelf.look()?.is_empty());
        assert_eq!(shelf.look()?, ["a"]);
        Ok(())
    }

    #[test]
    fn no_time_counts_from_before_the_move() -> Result<()> {
        let shelf = Shelf::new()?;
        shelf.add("old", &json!([]), &json!([]))?;
        assert!(shelf.look()?.is_empty());
        // Between two looks, however short before the second one.
        shelf.add("new", &json!([]), &json!([]))?;
        shelf.jump(120_000, 120_000)?;
        let ms = |s: &'static str| shelf.joined.db.read_with(move |tx| waited(tx, s));
        assert_eq!((ms("old")?, ms("new")?), (Some(120_000), Some(0)));
        shelf.look()?;
        assert_eq!((ms("old")?, ms("new")?), (Some(180_000), Some(60_000)));
        // Moved again: the same again, also at a look that counts nothing.
        shelf.replace("old")?;
        shelf.jump(-60_000, 60_000)?;
        assert_eq!(ms("old")?, Some(0));
        shelf.look()?;
        assert_eq!(ms("old")?, Some(60_000));
        // One that comes while the clocks are read has waited for nothing yet.
        shelf.joined.expire_trash(|| {
            shelf.add("late", &json!([]), &json!([])).expect("late");
            shelf
                .now
                .fetch_add(60_000, std::sync::atomic::Ordering::Relaxed);
            shelf
                .steady
                .fetch_add(60_000, std::sync::atomic::Ordering::Relaxed)
                + 60_000
        })?;
        assert_eq!(ms("late")?, Some(0));
        shelf.look()?;
        assert_eq!(ms("late")?, Some(0));
        shelf.look()?;
        assert_eq!(ms("late")?, Some(60_000));
        Ok(())
    }

    #[test]
    fn a_write_begins_the_waiting_time_again() -> Result<()> {
        type Write<'a> = &'a dyn Fn(&Shelf) -> Result<()>;
        let title = "UPDATE service_activity SET title=title||'x' WHERE session='a'";
        let writes: [Write<'_>; 3] = [
            &|shelf| shelf.run("INSERT INTO service_drafts VALUES('a','late',1,x'01')"),
            &|shelf| shelf.run(title),
            // The journal writes this one itself.
            &|shelf| {
                let input = serde_json::from_value(json!({"tag":"message","payload":"more"}))?;
                shelf.db().accept("steer:a", "two", &input).map(|_| ())
            },
        ];
        // Content versions belong to the connection. Write the two sessions
        // only after opening the copy, before starting the retention clock.
        let seed = Shelf::new()?.close();
        for (n, write) in writes.into_iter().enumerate() {
            for looks in 0..3 {
                let shelf = Shelf::copy_from(&seed)?;
                for s in ["a", "b"] {
                    shelf.add(s, &json!([]), &json!([]))?;
                }
                shelf.run(
            "INSERT INTO service_activity(session,created,changed,title) VALUES('a',0,0,'one')",
        )?;
                let ms = |s: &'static str| shelf.joined.db.read_with(move |tx| waited(tx, s));
                shelf.look()?;
                shelf.look()?;
                assert_eq!(ms("a")?, Some(60_000));
                for s in ["a", "b"] {
                    shelf.waited(s, 30)?;
                }
                // Before it is due, and at any moment while it is.
                for _ in 0..looks.min(1) {
                    assert!(shelf.look()?.is_empty());
                }
                let due = shelf.joined.db.read_with(|tx| lying(tx, 0))?;
                write(&shelf)?;
                assert_eq!(
                    (ms("a")?, ms("b")?.is_some_and(|ms| ms >= 30 * DAY_MS)),
                    (Some(0), true)
                );
                // Also when it came between the look and the deletion.
                let plan: Plan = due.into_iter().filter(|(s, _)| s == "a").collect();
                assert!(
                    shelf
                        .joined
                        .erase_all(None, &plan, &[], None, &Swept::default())?
                        .is_err()
                );
                let mut gone = Vec::new();
                for _ in 0..3 {
                    gone.extend(shelf.look()?);
                }
                assert_eq!(gone, ["b"], "{n}");
                // Its time counts from the first look after the write, and shows.
                assert_eq!(ms("a")?, Some(2 * 60_000), "{n}");
                shelf.waited("a", 30)?;
                if looks == 2 {
                    // The number alone holds it as well.
                    let seen = shelf.joined.db.read_with(|tx| lying(tx, 0))?;
                    let old = seen
                        .into_iter()
                        .map(|(s, (v, c))| (s, (v, c - 1)))
                        .collect();
                    assert!(
                        shelf
                            .joined
                            .erase_all(None, &old, &[], None, &Swept::default())?
                            .is_err()
                    );
                }
                if n != 2 {
                    shelf.look()?;
                    assert_eq!(shelf.look()?, ["a"], "{n}");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn checkout_table_is_absent_without_permanent_deletion() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Journal::create(&dir.path().join("ledger"), &dir.path().join("witness"))?;
        Joined::install_events(&db)?;
        assert!(!db.read_with(|tx| Ok(tx.table_exists(None, "service_checkout_cleanup")?))?);
        let joined = Joined::new(db, Arc::new(Catalog::default()), "scope".into());
        assert!(joined.remains()?.is_empty());
        Ok(())
    }

    /// Whoever adds a table says here what it has to do with a session.
    #[test]
    fn every_table_of_the_service_is_known() -> Result<()> {
        const NAMES: [&str; 7] = [
            "session",
            "source",
            "child",
            "caller",
            "parent",
            "destination",
            "attempt",
        ];
        // The journal empties its own rows, see `erase_with`.
        const JOURNAL: [&str; 9] = [
            "home",
            "log",
            "effects",
            "interruptions",
            "deliveries",
            "attempts",
            "snapshots",
            "reviews",
            "backup_history",
        ];
        // They mean something else in these tables.
        const OTHER: [(&str, &str); 11] = [
            // Goes with `forget_session`, and reading is no change of the session.
            ("reader_sent", "session"),
            ("steer_sources", "source"),
            ("service_reloads", "caller"),
            ("service_again", "caller"),
            ("service_provider_updates", "caller"),
            ("service_provider_updates", "source"),
            ("service_forks", "source"),
            ("service_folders", "parent"),
            ("service_direct_turns", "attempt"),
            ("service_deletions", "source"),
            ("service_agent_budget", "attempt"),
        ];
        let (_dir, db) = super::super::return_check::reference()?;
        let names = db
            .prepare(
                "SELECT name FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite%'",
            )?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        assert!(names.len() > 120);
        let mut open = Vec::new();
        // Also one that only some releases install, straight from its source.
        let written = super::super::return_check::written()?;
        assert!(written.len() > 120, "{}", written.len());
        let numbered = super::names(&db.unchecked_transaction()?)?;
        for (name, numbered) in numbered.into_iter().chain(written.clone()) {
            // `mentions` reads it by number, and would refuse every deletion.
            if !numbered && refers(&name) && name != "service_link_uploads" {
                open.push(format!("{name} may not be WITHOUT ROWID"));
            }
        }
        for name in written.into_keys() {
            if !JOURNAL.contains(&name.as_str()) && !TABLES.iter().any(|(known, _)| *known == name)
            {
                open.push(format!("say what {name} holds of a session"));
            }
        }
        for name in &names {
            if JOURNAL.contains(&name.as_str()) {
                continue;
            }
            let rule = TABLES.iter().find(|(known, _)| known == name);
            let Some((_, rule)) = rule else {
                open.push(format!("say what {name} holds of a session"));
                continue;
            };
            let columns = db
                .prepare("SELECT name FROM pragma_table_info(?)")?
                .query_map([name], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?;
            for column in columns.iter().filter(|c| NAMES.contains(&c.as_str())) {
                let covered = match rule {
                    Own(own) => {
                        own.contains(&column.as_str())
                            || (column == "attempt" && own.contains(&"session"))
                    }
                    One(sql, _) | Where(sql, _) => sql.contains(column.as_str()),
                    Apart(_) => true,
                    Not => false,
                };
                if !covered && !OTHER.contains(&(name.as_str(), column.as_str())) {
                    open.push(format!("{column} of {name}"));
                }
            }
            // Each condition fits the table as it is installed.
            let Some(sql) = rest::condition(*rule) else {
                continue;
            };
            db.prepare(&format!("DELETE FROM {name} WHERE {sql}"))?;
        }
        assert!(open.is_empty(), "{open:?}");
        let double = TABLES.iter().map(|(name, _)| name).collect::<BTreeSet<_>>();
        assert_eq!(double.len(), TABLES.len());
        Ok(())
    }

    #[test]
    fn a_table_that_nobody_described_refuses() -> Result<()> {
        let shelf = Shelf::new()?;
        shelf.add("a", &json!([]), &json!([]))?;
        shelf.run("CREATE TABLE service_future(session TEXT PRIMARY KEY) STRICT")?;
        assert!(shelf.refusal("a")?.contains("cannot delete yet"));
        assert_eq!(shelf.left()?, ["a"]);
        Ok(())
    }

    #[test]
    fn only_an_attachment_goes_and_only_if_nothing_names_it() -> Result<()> {
        let shelf = Shelf::new()?;
        for s in ["a", "b"] {
            shelf.add(s, &json!([]), &json!([]))?;
        }
        let id = |c: &str| c.repeat(64);
        // `a` has 1 to 4 attached and only writes down 5 and 6. A document of the
        // library needs no upload.
        let parts: Vec<Value> = ["1", "2", "3", "4"]
            .iter()
            .map(|c| json!({"type":"file","name":"n","digest":id(c)}))
            .collect();
        let more = json!({"text":format!("see {}", id("5")),"content":parts});
        shelf.run(
            &format!(
                "INSERT INTO service_prompt_more VALUES('a','p',CAST('{more}' AS BLOB));
             INSERT INTO service_drafts VALUES('a','d',1,CAST('{}' AS BLOB));
             INSERT INTO service_drafts VALUES('b','d',1,CAST('{}' AS BLOB));
             INSERT INTO library_documents VALUES('owner','l','','{}');",
                json!({"text":id("6")}),
                json!({"text":format!("the file{}", id("2"))}),
                "",
            )
            .replace(
                "'','')",
                &format!("CAST('' AS BLOB),CAST('{}' AS BLOB))", id("3")),
            ),
        )?;
        for c in ["1", "2", "3", "4", "5", "6"] {
            shelf.run(&format!(
                "INSERT INTO service_uploads VALUES('{}','text/plain',x'00')",
                id(c)
            ))?;
        }
        // A short prompt is only in the inbox of its session.
        let db = shelf.joined.db.clone();
        let input = serde_json::from_value(
            json!({"tag":"message","payload":format!("look at {}", id("4"))}),
        )?;
        db.accept(&key("b"), "two", &input)?;
        // A title that reads like an attachment names none.
        let title = json!({"type":"file","name":"n","digest":id("7")}).to_string();
        shelf.joined.db.write_with(|tx| {
            tx.execute(
                "INSERT INTO service_uploads VALUES(?,'text/plain',x'00')",
                [id("7")],
            )?;
            tx.execute(
                "INSERT INTO service_activity(session,created,changed,title) VALUES('a',0,0,?)",
                [title],
            )?;
            Ok(())
        })?;
        shelf.erase(&["a"])?;
        let left = shelf.joined.db.read_with(|tx| {
            Ok(tx
                .prepare("SELECT substr(digest,1,1) FROM service_uploads ORDER BY digest")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?)
        })?;
        assert_eq!(left, ["2", "4", "5", "6", "7"]);
        Ok(())
    }

    /// A session can have said any amount. No turn overwrites more than a piece
    /// of it, and a restart in between goes on where the last one stopped.
    #[test]
    fn a_long_transcript_goes_in_pieces() -> Result<()> {
        let shelf = Shelf::new()?;
        shelf.run(&format!(
            "INSERT INTO service_deletions VALUES('a',NULL,NULL,NULL,NULL,8,1);
             INSERT INTO transcript_heads VALUES('a','e',9,9,9,0);
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<9)
             INSERT INTO transcript_events(session,epoch,seq,frame) SELECT 'a','e',i,hex(zeroblob({})) FROM n;
             INSERT INTO transcript_numbers SELECT session,epoch,seq,seq FROM transcript_events;
             INSERT INTO transcript_opaque SELECT session,epoch,seq FROM transcript_events;
             INSERT INTO service_frames SELECT session,seq,epoch,seq,0,NULL FROM transcript_events WHERE seq<9",
            STEP / 4
        ))?;
        let db = &shelf.joined.db;
        let left = || {
            db.read_with(|tx| {
                Ok(tx.query_row(
                    "SELECT (SELECT count(*) FROM service_frames),(SELECT count(*) FROM transcript_events),
                     (SELECT count(*) FROM service_deletions)",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?)
            })
        };
        assert!(db.secure_write_with(|tx| settle_some(tx, "a"))?);
        assert_eq!(left()?, (6, 7, 1));
        shelf.joined.settle_rest()?;
        assert_eq!(left()?, (0, 0, 0));
        assert!(db.read_with(unsettled)?.is_empty());
        Ok(())
    }

    /// The long look is before the deletion. What is written after it counts.
    #[test]
    fn an_upload_named_while_the_deletion_looked_stays() -> Result<()> {
        let shelf = Shelf::new()?;
        shelf.add("b", &json!([]), &json!([]))?;
        let ids: Vec<String> = ["1", "2", "3", "4"].iter().map(|c| c.repeat(64)).collect();
        for id in &ids {
            shelf.run(&format!(
                "INSERT INTO service_uploads VALUES('{id}','text/plain',x'00')"
            ))?;
        }
        let draft = |name: &str, id: &str| {
            shelf.run(&format!(
                "INSERT INTO service_drafts VALUES('b','{name}',1,CAST('{{\"text\":\"{id}\"}}' AS BLOB))"
            ))
        };
        draft("old", &ids[0])?;
        draft("gone", &ids[1])?;
        // The change itself can remove more rows than are followed.
        shelf.run(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<10001)
             INSERT INTO service_drafts SELECT 'b','own'||i,1,x'7b7d' FROM n",
        )?;
        let joined = &shelf.joined;
        let all: BTreeSet<String> = ids.iter().cloned().collect();
        let seen = joined.mentions(all.clone())?;
        draft("new", &ids[2])?;
        shelf.run("DELETE FROM service_drafts WHERE id='gone'")?;
        let drop = || {
            joined.db.erase_with(|tx, _| {
                let newer = seen.newer()?;
                tx.execute("DELETE FROM service_drafts WHERE id GLOB 'own*'", [])?;
                joined.drop_uploads(tx, all.clone(), &seen, &newer)
            })
        };
        drop()?;
        let left = joined.db.read_with(|tx| {
            Ok(tx
                .prepare("SELECT digest FROM service_uploads ORDER BY digest")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?)
        })?;
        assert_eq!(left, [ids[0].clone(), ids[2].clone()]);
        // Too much to look at again: nothing goes, and it can be asked anew.
        shelf.run(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<10001)
             INSERT INTO service_drafts SELECT 'b','many'||i,1,x'7b7d' FROM n",
        )?;
        let error = drop().unwrap_err().to_string();
        assert_eq!(error, CHANGED);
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
            "INSERT INTO hidden_calls VALUES('a-b'),('c-b');
             INSERT INTO service_continuations VALUES('b','c'),('x','a');
             INSERT INTO service_handoffs VALUES('c',1,x'',NULL),('a',1,x'',NULL),('x',1,x'',NULL);
             INSERT INTO service_handoff_receipts VALUES('b','1','x',x'',x''),('c','2','b',x'',x''),('c','3','x',x'',x'');
             INSERT INTO service_links VALUES('c','b',1,NULL),('b','c',1,NULL),('c','x',1,NULL);
             INSERT INTO child_positions VALUES('c','b',1,1),('b','x',1,1),('c','x',1,1);
             INSERT INTO selection_reviews VALUES('a-b','a','t','c',x''),('c-b','c','t','c',x'');",
        )?;
        assert!(shelf.refusal("a")?.contains("was not named"));
        shelf.erase(&["b"])?;
        let left = shelf.joined.db.read_with(|tx| {
            Ok(tx
                .prepare(
                    "SELECT 'call '||call FROM agent_calls UNION ALL SELECT 'hidden '||call FROM hidden_calls
                     UNION ALL SELECT session||' '||source FROM service_continuations
                     UNION ALL SELECT 'handoff '||session FROM service_handoffs
                     UNION ALL SELECT 'receipt '||operation FROM service_handoff_receipts
                     UNION ALL SELECT session||' '||source FROM service_links
                     UNION ALL SELECT session||' '||child FROM child_positions
                     UNION ALL SELECT 'review '||call FROM selection_reviews",
                )?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?)
        })?;
        assert_eq!(
            left,
            ["x a", "handoff a", "handoff x", "receipt 3", "c x", "c x"]
        );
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
        assert_eq!(shelf.erase(&["asks", "answers"])?, ["answers", "asks"]);
        assert!(shelf.left()?.is_empty());
        // The older release can read what is left.
        let db = rusqlite::Connection::open(shelf.path.join("ledger.sqlite"))?;
        super::super::return_check::contents(&db)
    }

    /// The deletion that a session orders. It asks again itself, so here the
    /// test does, and no time has to pass.
    #[test]
    fn an_ordered_deletion_waits_until_the_other_machine_closed() -> Result<()> {
        use crate::execution::tests::{all_up, asked, line, reply_to, start_on};
        use machine_link::Execution;
        use machine_wire::execution::{Action, Response};
        let mut shelf = Shelf::new()?;
        for s in ["asks", "n-one"] {
            shelf.add(s, &json!([]), &json!([]))?;
        }
        let db = shelf.joined.db.clone();
        let network = Arc::new(all_up(&db));
        let mut worker = start_on(&network, &db, "n-one", "code");
        worker.exited = true;
        assert!(network.worker(&line("worker"), &worker).is_ok());
        shelf.joined.relay = Some(network.clone());
        let owner = shelf.joined.registration("n-one")?.owner;
        let plan = || {
            shelf.joined.db.read_with(|tx| {
                let now = (version(tx, "n-one")?, content::version(tx, "n-one")?);
                Ok(Plan::from([(
                    "n-one".into(),
                    (now.0.unwrap_or(0), now.1.unwrap_or(0)),
                )]))
            })
        };
        let order = |plan: &Plan| {
            shelf
                .joined
                .erase_for(&owner, "one", plan, None, &|_| Ok(()))
        };
        // Something else keeps it, so its workspace stays as well.
        shelf.call("asks", "n-one", "owed")?;
        let kept = order(&plan()?)?.err().context("was deleted")?;
        assert!(kept[0].item.reason.contains("has not read it yet"));
        assert!(asked(&network, "code").is_empty());

        shelf.run("DELETE FROM agent_calls")?;
        let plan = plan()?;
        for _ in 0..2 {
            let kept = order(&plan)?.err().context("was deleted")?;
            assert!(kept[0].soon && kept[0].item.reason == CLOSES);
            assert_eq!(shelf.left()?, ["asks", "n-one"]);
        }
        // It was asked once. Only the answer lets the deletion go on.
        let close = reply_to(&network, "code", Response::Closed);
        assert!(matches!(close, Action::Close { .. }));
        assert_eq!(shelf.left()?, ["asks", "n-one"]);
        assert!(order(&plan)?.is_ok());
        assert_eq!(shelf.left()?, ["asks"]);
        Ok(())
    }

    #[test]
    fn a_session_stays_until_the_one_that_waits_for_it_was_told() -> Result<()> {
        let shelf = Shelf::new()?;
        for s in ["asks", "answers"] {
            shelf.add(s, &json!([]), &json!([]))?;
        }
        shelf.run(
            "INSERT INTO agent_watches(call,caller,child,prompt,created_ms)
             VALUES('w','asks','answers','p',1)",
        )?;
        assert!(shelf.refusal("answers")?.contains("has not been told yet"));
        // Nobody is left to tell when both go.
        assert_eq!(shelf.erase(&["asks", "answers"])?, ["answers", "asks"]);
        assert!(shelf.left()?.is_empty());
        Ok(())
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
        shelf.waited("a", 365)?;
        for _ in 0..4 {
            assert!(shelf.look()?.is_empty());
        }
        assert_eq!(shelf.left()?, ["a"]);
        Ok(())
    }

    #[test]
    fn empty_trash_checks_all_folders_and_rolls_back_the_other_deletions() -> Result<()> {
        let mut shelf = Shelf::new()?;
        shelf.add("a", &json!([]), &json!([]))?;
        shelf.run(
            "INSERT INTO service_folders VALUES('f','First',NULL,0,NULL),('g','Inside','f',0,NULL);
             INSERT INTO service_folder_trash VALUES('f','one',5,0,NULL),('g','two',5,0,NULL);
             INSERT INTO service_folder_defaults VALUES('g','[]');
             INSERT INTO service_folder_ops(operation,intent) VALUES('one',''),('two','');",
        )?;
        let first = json!({"id":"f","batch":"one","trashed_ms":5});
        let child = json!({"id":"g","batch":"two","trashed_ms":5});
        let plan = json!({"tag":"erase","operation":"explicit","sessions":shelf.plan(&["a"])?,
            "folders":{"revision":2,"items":[first,child]}});
        assert!(shelf.ask(&plan).is_err());
        shelf.joined.offers.folders = true;
        shelf.joined.offers.folder_trash = true;
        for items in [json!([first]), json!([first, child, child]), json!([])] {
            let mut bad = plan.clone();
            bad["folders"]["items"] = items;
            assert!(shelf.ask(&bad).is_err());
        }
        for (path, bad) in [
            ("/folders/revision", json!(1)),
            ("/folders/items/0/batch", json!("again")),
            ("/folders/items/1/trashed_ms", json!(6)),
        ] {
            let mut stale = plan.clone();
            *stale.pointer_mut(path).unwrap() = bad;
            assert!(shelf.ask(&stale).is_err());
        }
        shelf.run("INSERT INTO service_folder_trash_items VALUES('kept','two','g',0,0)")?;
        assert!(shelf.ask(&plan).is_err());
        shelf.run(
            "DELETE FROM service_folder_trash_items;
                   INSERT INTO service_places VALUES('new','g')",
        )?;
        assert!(shelf.ask(&plan).is_err());
        assert_eq!(shelf.left()?, ["a"]);
        assert_eq!(shelf.count("service_folders")?, 2);
        shelf.run(r#"DELETE FROM service_places;
            INSERT INTO library_documents VALUES('owner','d',CAST('{"parent_id":"f"}' AS BLOB),X'00')"#)?;
        assert!(shelf.ask(&plan).is_err());
        assert_eq!(shelf.left()?, ["a"]);
        shelf.run("DELETE FROM library_documents")?;
        assert_eq!(shelf.ask(&plan)?.done, Some(true));
        assert_eq!(shelf.ask(&plan)?.done, Some(true));
        assert!(shelf.left()?.is_empty());
        assert_eq!(shelf.count("service_folders")?, 0);
        assert_eq!(shelf.count("service_folder_defaults")?, 0);
        assert_eq!(shelf.count("service_folder_trash")?, 0);
        assert_eq!(shelf.count("service_folder_ops")?, 3);
        Ok(())
    }

    #[test]
    fn empty_trash_forgets_only_the_lift_receipt_and_preserves_the_contents() -> Result<()> {
        let mut shelf = Shelf::new()?;
        shelf.joined.offers.folders = true;
        shelf.joined.offers.folder_trash = true;
        shelf.run(
            "INSERT INTO service_folders VALUES('f','First',NULL,0,NULL),('other','Other',NULL,1,NULL);
             INSERT INTO service_folder_trash VALUES('f','one',5,1,NULL);
             INSERT INTO service_folder_trash_items VALUES('live','one','f',0,1);
             INSERT INTO service_places VALUES('live','other');
             INSERT INTO service_folder_lifts VALUES('one','','other',0,0);",
        )?;
        let mut plan = json!({"tag":"erase","operation":"only","sessions":[],
            "folders":{"revision":0,"items":[{"id":"f","batch":"one","trashed_ms":5}]}});
        assert_eq!(shelf.ask(&plan)?.done, Some(true));
        assert_eq!(
            shelf.ask(&json!({"tag":"erased","operation":"only"}))?.done,
            Some(true)
        );
        plan["folders"]["items"][0]["batch"] = json!("again");
        assert!(shelf.ask(&plan).is_err());
        assert_eq!(shelf.texts("SELECT folder FROM service_places")?, ["other"]);
        assert_eq!(shelf.texts("SELECT id FROM service_folders")?, ["other"]);
        assert_eq!(shelf.count("service_folder_trash_items")?, 0);
        assert_eq!(shelf.count("service_folder_lifts")?, 0);
        Ok(())
    }

    #[test]
    fn what_went_with_its_folder_waits_for_the_folder() -> Result<()> {
        let shelf = Shelf::new()?;
        for s in ["a", "child", "lifted"] {
            shelf.add(s, &json!([]), &json!([]))?;
        }
        shelf.call("a", "child", "dropped")?;
        shelf.run(
            "INSERT INTO service_folder_trash_items VALUES('child','one','f',0,0),('lifted','two','g',0,1);",
        )?;
        for s in ["a", "child", "lifted"] {
            shelf.waited(s, 365)?;
        }
        // By time neither it nor what is tied to it goes without the folder.
        assert_eq!(shelf.looks(4)?, ["lifted"]);
        assert_eq!(shelf.count("service_folder_trash_items")?, 1);
        assert_eq!(shelf.shown("a")?, Some(0));
        assert_eq!(shelf.erase(&["a", "child"])?, ["a", "child"]);
        Ok(())
    }

    #[test]
    fn an_unclear_call_waits_for_a_person() -> Result<()> {
        let shelf = Shelf::new()?;
        for s in ["asks", "answers"] {
            shelf.add(s, &json!([]), &json!([]))?;
        }
        shelf.call("asks", "answers", "dropped")?;
        shelf.run("UPDATE agent_calls SET state='unclear'")?;
        let error = shelf.erase(&["asks", "answers"]).unwrap_err().to_string();
        assert!(error.contains("outcome of a call is unknown"), "{error}");
        assert_eq!(shelf.left()?.len(), 2);
        Ok(())
    }

    #[test]
    fn image_purge_keeps_machine_cleanup_until_confirmation() -> Result<()> {
        let shelf = Shelf::new()?;
        for s in ["asks", "n-c-image"] {
            shelf.add(s, &json!([]), &json!([]))?;
        }
        shelf.call("asks", "n-c-image", "dropped")?;
        shelf
            .run("UPDATE agent_calls SET call='c-image',input_digest='notify:image_generate:d'")?;
        let binding = json!({"binding":{"schema":1,"phase":"managed_child","session_id":"n-c-image","parent_session_id":"asks","machine_id":"fixture","workspace_id":"demo","cwd":"/managed/n-c-image/workspace","profile":"image_v1"},"generation":"pin","account":"scope"});
        shelf.db().write_with(|tx| {
            tx.execute(
                "INSERT INTO agent_image_rounds(call,binding,artifacts) VALUES('c-image',?,?)",
                (serde_json::to_vec(&binding)?, b"[]".as_slice()),
            )?;
            Ok(())
        })?;
        // Like a real image call, it inherits the project but never gets a Git checkout.
        shelf.run("INSERT INTO service_projects(session,machine,root) VALUES('n-c-image','fixture','/project');
            INSERT INTO service_worktrees VALUES('n-c-image','n-c-image',NULL,'ticket')")?;
        shelf.erase(&["asks", "n-c-image"])?;
        assert!(shelf.joined.image_debts()?.is_empty());
        let left = shelf.joined.remains()?;
        let child = left.iter().find(|r| r.session == "n-c-image").unwrap();
        assert_eq!(child.machine, "fixture");
        assert!(child.tree.is_none());
        shelf.joined.cleaned("n-c-image")?;
        assert_eq!(
            shelf.joined.image_debts()?,
            [("n-c-image".into(), "fixture".into())]
        );
        assert_eq!(shelf.count("agent_image_rounds")?, 0);
        assert!(
            shelf
                .db()
                .read_with(|tx| Ok(tx.table_exists(None, "service_image_cleanup")?))?,
            "lost the Machine cleanup obligation"
        );
        assert_eq!(
            shelf.texts(
                "SELECT child FROM service_image_cleanup WHERE machine='fixture' AND retired=1"
            )?,
            ["n-c-image"]
        );
        shelf.joined.image_closed("n-c-image", "elsewhere")?;
        assert_eq!(shelf.count("service_image_cleanup")?, 1);
        shelf.joined.image_closed("n-c-image", "fixture")?;
        assert_eq!(shelf.count("service_image_cleanup")?, 0);
        Ok(())
    }

    #[test]
    fn image_removal_survives_parent_purge_on_the_reader_release() -> Result<()> {
        let shelf = Shelf::new()?;
        shelf.add("asks", &json!([]), &json!([]))?;
        let child = "n-c-unanswered";
        shelf
            .db()
            .write_with(|tx| image_cleanup::remember(tx, "asks", child, "fixture"))?;
        shelf.joined.image_closed(child, "fixture")?;
        assert_eq!(shelf.count("service_image_cleanup")?, 1);
        assert!(shelf.joined.image_debts()?.is_empty());
        shelf.erase(&["asks"])?;
        // The reader release preserves the original debt without marking it retired.
        shelf.run("UPDATE service_image_cleanup SET retired=0,parent='asks'")?;
        assert_eq!(
            shelf.joined.image_debts()?,
            [(child.into(), "fixture".into())]
        );
        shelf.joined.image_closed(child, "other")?;
        assert_eq!(shelf.count("service_image_cleanup")?, 1);
        shelf.joined.image_closed(child, "fixture")?;
        assert!(shelf.joined.image_debts()?.is_empty());
        assert_eq!(shelf.count("service_image_cleanup")?, 0);
        Ok(())
    }

    #[test]
    fn orphaned_image_preparation_awaits_permanent_deletion() -> Result<()> {
        let shelf = Shelf::new()?;
        shelf.add("asks", &json!([]), &json!([]))?;
        shelf
            .db()
            .write_with(|tx| image_cleanup::remember(tx, "asks", "n-c-unanswered", "fixture"))?;
        assert!(shelf.joined.image_debts()?.is_empty());
        shelf.erase(&["asks"])?;
        assert_eq!(
            shelf.joined.image_debts()?,
            [("n-c-unanswered".into(), "fixture".into())]
        );
        Ok(())
    }
}

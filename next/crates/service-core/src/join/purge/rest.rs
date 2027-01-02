//! What is left of a session once its deletion is decided. The decision is one
//! short commit, and everything that grew with the session goes after it, one
//! piece in each turn. `service_deletions.cleaned` is below zero until the last
//! piece is gone, so a restart or a restored copy goes on, and nobody hears
//! "deleted" before.
//!
//! No reader may take these rows for open work: the session has no registration
//! any more, and the decision was only made since nothing of it was open.
use super::*;
use std::collections::btree_map::Entry;

/// One piece deletes at most so many rows, and `STEP` bytes of them.
const ROWS: usize = 256;
/// One look at a table without an index for the session goes over so many.
const LOOK: usize = 4096;

/// A statement would read all of such a table for each piece.
pub(super) const SCANNED: [&str; 11] = [
    "child_positions",
    "link_private",
    "push_queue",
    "service_auto_hold",
    "service_end",
    "service_handoff_receipts",
    "service_invalid_events",
    "service_late_events",
    "service_links",
    "service_reported_crashes",
    "service_wrap_pending",
];
/// Found through the attempts of the session, which stay as empty reservations.
pub(super) const ATTEMPTED: [(&str, &str); 4] = [
    ("agent_call_wait", "attempt"),
    ("link_targets", "id"),
    ("service_reasked", "answer"),
    ("service_checkpoints", "effect"),
];
/// Found through its calls, and gone before them.
const CALLED: [&str; 3] = ["hidden_calls", "agent_image_rounds", "selection_reviews"];

/// What a session attached, so its uploads are looked for in them.
const ATTACHED: [&str; 4] = [
    "service_prompt_more",
    "service_drafts",
    "steer_reservations",
    "service_link_uploads",
];

/// What names one row of a table.
type Key = Vec<rusqlite::types::Value>;

/// The stored value while rows are left.
pub(super) fn begun(cleaned: bool) -> i64 {
    -1 - i64::from(cleaned)
}

pub(super) fn unfinished(tx: &Transaction<'_>) -> Result<Vec<String>> {
    Ok(tx
        .prepare("SELECT session FROM service_deletions WHERE cleaned<0 ORDER BY session")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

pub(super) fn finished(tx: &Transaction<'_>, s: &str) -> Result<bool> {
    Ok(!exists(
        tx,
        "SELECT 1 FROM service_deletions WHERE session=? AND cleaned<0",
        s,
    )?)
}

/// Where the ledger is. Whatever else the settings hold is not looked at.
#[derive(serde::Deserialize)]
struct Place {
    ledger: std::path::PathBuf,
    witness: std::path::PathBuf,
}

/// For a stopped service whose release does not start: the rest of every decided
/// deletion, so that the release before can take the ledger again. It needs the
/// ledger and its witness, and no network, sign-in, Pack or other setting.
pub fn finish_deletions(settings: &std::path::Path) -> Result<()> {
    let place: Place = serde_json::from_slice(&std::fs::read(settings)?)
        .map_err(|_| anyhow::anyhow!("the settings do not name the ledger"))?;
    let db = Journal::open(&place.ledger, &place.witness)?;
    ensure!(!db.needs_review(), "the ledger awaits a review");
    let before = db.read_with(unfinished)?.len();
    let joined = Joined::new(db, Arc::new(Catalog::default()), String::new());
    let done = joined.settle_rest();
    let left = joined.db.read_with(unfinished)?.len();
    if left > 0 {
        done?;
        bail!("{left} deletion(s) have rows left");
    }
    // The release before knows how to go on with a transcript.
    if let Err(error) = done {
        eprintln!("a transcript is left for the next start: {error:#}");
    }
    println!("finished {before} deletion(s)");
    Ok(())
}

/// What finds the rows of the session `?1`.
pub(super) fn condition(rule: Rule) -> Option<String> {
    match rule {
        Apart(_) | Not => None,
        Own(columns) => Some(
            columns
                .iter()
                .map(|c| format!("{c}=?1"))
                .collect::<Vec<_>>()
                .join(" OR "),
        ),
        One(sql, _) | Where(sql, _) => Some(sql.to_owned()),
    }
}

/// The rows that no session has more of, however long it is.
pub(super) fn keys(tx: &Transaction<'_>, has: &dyn Fn(&str) -> bool, session: &str) -> Result<()> {
    for (name, rule) in TABLES {
        if let One(sql, _) = rule
            && has(name)
        {
            tx.execute(&format!("DELETE FROM {name} WHERE {sql}"), [session])?;
        }
    }
    Ok(())
}

/// The bytes of a row without reading them.
fn bytes(tx: &Transaction<'_>, table: &str) -> Result<String> {
    Ok(tx
        .prepare(&format!("SELECT * FROM {table} LIMIT 0"))?
        .column_names()
        .map(|c| format!("ifnull(octet_length(\"{c}\"),0)"))
        .collect::<Vec<_>>()
        .join("+"))
}

/// Takes rows until a piece is full. What is beyond it is found by the next look.
#[derive(Default)]
struct Piece {
    rows: Vec<(&'static str, Key)>,
    size: i64,
}
impl Piece {
    fn full(&self) -> bool {
        self.rows.len() >= ROWS || self.size >= STEP
    }
    fn add(&mut self, table: &'static str, key: Key, size: i64) {
        self.size += size;
        self.rows.push((table, key));
    }
    /// Each row once more by its condition: another one can have its number now.
    fn remove(&self, tx: &Transaction<'_>, s: &str) -> Result<()> {
        let mut delete: BTreeMap<&str, rusqlite::Statement<'_>> = BTreeMap::new();
        let session = rusqlite::types::Value::from(s.to_owned());
        for (table, key) in &self.rows {
            let delete = match delete.entry(table) {
                Entry::Occupied(known) => known.into_mut(),
                Entry::Vacant(new) => {
                    let rule = TABLES.iter().find(|(name, _)| name == table);
                    let condition = rule
                        .and_then(|(_, rule)| condition(*rule))
                        .context("rule")?;
                    new.insert(tx.prepare(&format!(
                        "DELETE FROM {table} WHERE ({})=({}) AND ({condition})",
                        names_of(table).join(","),
                        marks(key.len()),
                    ))?)
                }
            };
            let values = std::iter::once(&session).chain(key);
            delete.execute(rusqlite::params_from_iter(values))?;
        }
        Ok(())
    }
}

/// The session is always the first value.
fn marks(keys: usize) -> String {
    (2..keys + 2)
        .map(|n| format!("?{n}"))
        .collect::<Vec<_>>()
        .join(",")
}

fn names_of(table: &str) -> &'static [&'static str] {
    match table {
        // Without row numbers.
        "child_positions" => &["session", "child", "snapshot", "position"],
        "work_events" => &["session", "epoch", "seq"],
        "service_link_uploads" => &["person", "session", "digest"],
        _ => &["rowid"],
    }
}

fn key_of(row: &rusqlite::Row<'_>, table: &str) -> rusqlite::Result<Key> {
    (0..names_of(table).len()).map(|n| row.get(n)).collect()
}

/// Rows that an index finds.
pub(super) fn find(table: &str, condition: &str, bytes: &str) -> String {
    let keys = names_of(table).join(",");
    format!("SELECT {keys},{bytes} FROM {table} WHERE {condition}")
}

/// A table that is not there has nothing.
fn there(tx: &Transaction<'_>, table: &str) -> Result<bool> {
    Ok(tx.table_exists(None, table)?)
}

impl Joined {
    /// Deletions whose rows are not all gone, then the transcripts of deleted
    /// sessions, a piece in each turn. The record of a deletion says until the
    /// end what is still to do, also after a restart. One that fails holds up no
    /// other. The first error comes at the end.
    pub(crate) fn settle_rest(&self) -> Result<()> {
        if self.db.needs_review() {
            return Ok(());
        }
        let _one = self.settling.lock().expect("settling");
        let mut failed = None;
        let mut tried = BTreeSet::new();
        loop {
            let mut open = self.db.read_with(unfinished)?;
            open.retain(|s| tried.insert(s.clone()));
            if open.is_empty() {
                break;
            }
            let mut ready = Vec::new();
            for s in open {
                match self.take_own(&s) {
                    Ok(()) => ready.push(s),
                    Err(error) => failed = failed.or(Some(error)),
                }
            }
            if self.take_last(&ready).is_err() {
                for s in &ready {
                    failed = failed.or(self.take_last(std::slice::from_ref(s)).err());
                }
            }
        }
        tried.clear();
        loop {
            let mut open = self.db.read_with(unsettled)?;
            open.retain(|s| tried.insert(s.clone()));
            if open.is_empty() {
                break;
            }
            for s in &open {
                failed = failed.or(self.settle_transcript(s).err());
            }
        }
        failed.map_or(Ok(()), Err)
    }

    /// The same for who waits for these. What fails elsewhere is not theirs.
    pub(super) fn settle_these<S: AsRef<str>>(&self, sessions: &[S]) -> Result<()> {
        let done = self.settle_rest();
        if done.is_ok() {
            return Ok(());
        }
        let whole = self.db.read_with(|tx| {
            let open = unsettled(tx)?;
            for s in sessions.iter().map(AsRef::as_ref) {
                if !finished(tx, s)? || open.iter().any(|o| o == s) {
                    return Ok(false);
                }
            }
            Ok(true)
        })?;
        if whole { Ok(()) } else { done }
    }

    fn settle_transcript(&self, s: &str) -> Result<()> {
        while self.db.secure_write_with(|tx| settle_some(tx, s))? {}
        Ok(())
    }

    /// What only this session has.
    fn take_own(&self, s: &str) -> Result<()> {
        self.take_rows(s)?;
        for actor in actors(s) {
            let mut walk = self.db.forget(&actor, None)?;
            while walk.is_some() {
                walk = self.db.forget(&actor, walk)?;
            }
        }
        Ok(())
    }

    /// Only now nothing else of them can name an upload. Then they are finished.
    fn take_last(&self, sessions: &[String]) -> Result<()> {
        self.take_attached(sessions)?;
        for s in sessions {
            self.db.write_with(|tx| {
                tx.execute(
                    "UPDATE service_deletions SET cleaned=-1-cleaned WHERE session=? AND cleaned<0",
                    [s],
                )?;
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Everything but the actors and what can name an upload.
    pub(super) fn take_rows(&self, s: &str) -> Result<()> {
        self.note_rest(s)?;
        self.db.secure_write_with(|tx| {
            let names = names(tx)?;
            keys(tx, &|name| names.iter().any(|(n, _)| n == name), s)
        })?;
        while self
            .db
            .secure_write_with(|tx| crate::host::forget_session(tx, s))?
        {}
        while self.take_calls(s)? {}
        // One without its call, which only a broken copy can have.
        while self.take_found("selection_reviews", "parent=?1", s)? {}
        while self.db.write_with(|tx| image_cleanup::retire(tx, s))? {}
        self.take_attempted(s)?;
        for (table, rule) in TABLES {
            let skip = matches!(rule, One(..))
                || CALLED.contains(table)
                || ATTACHED.contains(table)
                || ATTEMPTED.iter().any(|(name, _)| name == table);
            let Some(condition) = condition(*rule).filter(|_| !skip) else {
                continue;
            };
            if !self.db.read_with(|tx| there(tx, table))? {
                continue;
            }
            if SCANNED.contains(table) {
                self.take_scanned(table, &condition, s)?;
            } else {
                while self.take_found(table, &condition, s)? {}
            }
        }
        Ok(())
    }

    fn take_piece(&self, piece: &Piece, s: &str) -> Result<bool> {
        if piece.rows.is_empty() {
            return Ok(false);
        }
        self.db.secure_write_with(|tx| piece.remove(tx, s))?;
        Ok(true)
    }

    /// Looking takes no turn to write. False when nothing was left.
    fn take_found(&self, table: &'static str, condition: &str, s: &str) -> Result<bool> {
        let piece = self.db.read_with(|tx| {
            if !there(tx, table)? {
                return Ok(Piece::default());
            }
            let mut rows = tx.prepare(&find(table, condition, &bytes(tx, table)?))?;
            let mut rows = rows.query([s])?;
            let mut piece = Piece::default();
            while !piece.full()
                && let Some(row) = rows.next()?
            {
                let key = key_of(row, table)?;
                let size = row.get(key.len())?;
                piece.add(table, key, size);
            }
            Ok(piece)
        })?;
        self.take_piece(&piece, s)
    }

    /// The looks go on from row to row, so each row is seen once.
    fn take_scanned(&self, table: &'static str, condition: &str, s: &str) -> Result<()> {
        let session = rusqlite::types::Value::from(s.to_owned());
        let names = names_of(table).join(",");
        let mut after: Key = Vec::new();
        loop {
            let (piece, last) = self.db.read_with(|tx| {
                let begin = match after.len() {
                    0 => String::new(),
                    n => format!("WHERE ({names})>({})", marks(n)),
                };
                let sql = format!(
                    "SELECT {names},{},({condition}) IS TRUE FROM {table} {begin} ORDER BY {names} LIMIT {LOOK}",
                    bytes(tx, table)?
                );
                let mut rows = tx.prepare(&sql)?;
                let values = std::iter::once(&session).chain(&after);
                let mut rows = rows.query(rusqlite::params_from_iter(values))?;
                let (mut piece, mut last) = (Piece::default(), Key::new());
                while !piece.full()
                    && let Some(row) = rows.next()?
                {
                    last = key_of(row, table)?;
                    if row.get(last.len() + 1)? {
                        piece.add(table, last.clone(), row.get(last.len())?);
                    }
                }
                Ok((piece, last))
            })?;
            self.take_piece(&piece, s)?;
            if last.is_empty() {
                return Ok(());
            }
            after = last;
        }
    }

    /// What names a call goes with it, and what its pictures leave on a Machine
    /// is noted before.
    fn take_calls(&self, s: &str) -> Result<bool> {
        let calls = self.db.read_with(|tx| {
            if !there(tx, "agent_calls")? {
                return Ok(Vec::new());
            }
            let sql = find(
                "agent_calls",
                "caller=?1 OR child=?1",
                &format!("call,{}", bytes(tx, "agent_calls")?),
            );
            let mut rows = tx.prepare(&sql)?;
            let mut rows = rows.query([s])?;
            let (mut calls, mut size) = (Vec::new(), 0);
            while calls.len() < ROWS / 4
                && size < STEP
                && let Some(row) = rows.next()?
            {
                calls.push(row.get::<_, String>(1)?);
                size += row.get::<_, i64>(2)?;
            }
            Ok(calls)
        })?;
        if calls.is_empty() {
            return Ok(false);
        }
        self.db.secure_write_with(|tx| {
            image_cleanup::owe(tx, &calls)?;
            for table in CALLED.into_iter().chain(["agent_calls"]) {
                if there(tx, table)? {
                    let mut delete = tx.prepare(&format!("DELETE FROM {table} WHERE call=?"))?;
                    for call in &calls {
                        delete.execute([call])?;
                    }
                }
            }
            Ok(())
        })?;
        Ok(true)
    }

    fn take_attempted(&self, s: &str) -> Result<()> {
        let (mut scope, mut after) = (String::new(), 0i64);
        loop {
            let (found, last, next) = self.db.read_with(|tx| {
                let page = tx
                    .prepare(
                        "SELECT rowid,attempt_id FROM attempts
                         WHERE destination=? AND scope=? AND rowid>? ORDER BY rowid LIMIT 256",
                    )?
                    .query_map((s, &scope, after), |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<rusqlite::Result<Vec<(i64, String)>>>()?;
                let mut found = Vec::new();
                for (table, column) in ATTEMPTED {
                    if !there(tx, table)? {
                        continue;
                    }
                    let sql = find(table, &format!("{column}=?1"), &bytes(tx, table)?);
                    let mut rows = tx.prepare(&sql)?;
                    for (_, attempt) in &page {
                        let mut rows = rows.query([attempt])?;
                        while let Some(row) = rows.next()? {
                            found.push((table, key_of(row, table)?, row.get(1)?));
                        }
                    }
                }
                // One destination has one scope, and only an old copy had more.
                let next: Option<String> = tx.query_row(
                    "SELECT min(scope) FROM attempts WHERE destination=? AND scope>?",
                    (s, &scope),
                    |r| r.get(0),
                )?;
                Ok((found, page.last().map(|(row, _)| *row), next))
            })?;
            let mut found = found.into_iter().peekable();
            while found.peek().is_some() {
                let mut piece = Piece::default();
                while !piece.full()
                    && let Some((table, key, size)) = found.next()
                {
                    piece.add(table, key, size);
                }
                self.take_piece(&piece, s)?;
            }
            match (last, next) {
                (Some(last), _) => after = last,
                (None, Some(next)) => (scope, after) = (next, 0),
                (None, None) => return Ok(()),
            }
        }
    }

    /// What these sessions attached, with the uploads that nothing else names.
    /// An upload goes before the row that names it, so a restart finds it again.
    pub(super) fn take_attached(&self, sessions: &[String]) -> Result<()> {
        let mut free: Option<Free> = None;
        for s in sessions {
            for table in ATTACHED {
                loop {
                    let (piece, named) = self.db.read_with(|tx| attached(tx, table, s))?;
                    if piece.rows.is_empty() {
                        break;
                    }
                    if !named.is_empty() {
                        while !self.drop_free(&mut free, sessions, &named)? {}
                    }
                    self.take_piece(&piece, s)?;
                }
            }
        }
        Ok(())
    }

    /// Drops a piece of those that are free. False while there can be more.
    fn drop_free(
        &self,
        known: &mut Option<Free>,
        sessions: &[String],
        named: &BTreeSet<String>,
    ) -> Result<bool> {
        let free = match known {
            Some(free) => free,
            None => known.insert(self.unnamed(sessions)?),
        };
        let (mut piece, mut size) = (BTreeSet::new(), 0);
        for digest in named {
            if size < STEP
                && let Some(bytes) = free.uploads.get(digest)
            {
                size += bytes;
                piece.insert(digest.clone());
            }
        }
        if piece.is_empty() {
            return Ok(true);
        }
        // What was written since the last look is looked at here, so the turn
        // below has only what comes between the two.
        let since = self.db.follow()?;
        let Some(rows) = std::mem::replace(&mut free.since, since).rows() else {
            *known = None;
            return Ok(false);
        };
        self.keep_named(rows, &mut free.uploads)?;
        piece.retain(|digest| free.uploads.contains_key(digest));
        let since = &free.since;
        let done = self.db.secure_write_with(|tx| {
            let Some(rows) = since.rows() else {
                return Ok(false);
            };
            let mut left = piece.clone();
            for row in &rows {
                look(tx, row, &mut left)?;
            }
            if there(tx, "service_link_uploads")? {
                let mut linked = tx.prepare(&format!(
                    "SELECT 1 FROM service_link_uploads WHERE digest=? AND NOT {}",
                    lost("service_link_uploads.session")
                ))?;
                let mut kept = BTreeSet::new();
                for digest in &left {
                    if !linked.exists([digest])? {
                        kept.insert(digest.clone());
                    }
                }
                left = kept;
            }
            for digest in left {
                tx.execute("DELETE FROM service_uploads WHERE digest=?", [digest])?;
            }
            Ok(true)
        })?;
        if done {
            // Gone, or named by something else.
            free.uploads.retain(|digest, _| !piece.contains(digest));
        } else {
            *known = None;
        }
        Ok(false)
    }

    /// The uploads of these sessions that nothing else names.
    fn unnamed(&self, sessions: &[String]) -> Result<Free> {
        let mut uploads = BTreeSet::new();
        for s in sessions {
            self.db.read_with(|tx| {
                let names = names(tx)?;
                let has = |name: &str| names.iter().any(|(n, _)| n == name);
                self.own_uploads(tx, &has, s, &mut uploads)
            })?;
        }
        let Mentions {
            uploads,
            rows,
            since,
            ..
        } = self.mentions(uploads)?;
        let since = match since {
            Some(since) => since,
            None => self.db.follow()?,
        };
        let mut uploads = self.db.read_with(|tx| {
            let mut size =
                tx.prepare("SELECT octet_length(data) FROM service_uploads WHERE digest=?")?;
            let mut found = BTreeMap::new();
            for digest in uploads {
                if let Some(bytes) = size.query_row([&digest], |r| r.get(0)).optional()? {
                    found.insert(digest, bytes);
                }
            }
            Ok(found)
        })?;
        self.keep_named(rows, &mut uploads)?;
        Ok(Free { uploads, since })
    }

    fn keep_named(&self, rows: ledger::Rows, uploads: &mut BTreeMap<String, i64>) -> Result<()> {
        let mut left: BTreeSet<String> = uploads.keys().cloned().collect();
        let rows: Vec<_> = rows.into_iter().collect();
        for rows in rows.chunks(ROWS) {
            self.db
                .read_with(|tx| rows.iter().try_for_each(|row| look(tx, row, &mut left)))?;
        }
        uploads.retain(|digest, _| left.contains(digest));
        Ok(())
    }
}

/// Uploads with their bytes, and what was written since somebody looked.
struct Free {
    uploads: BTreeMap<String, i64>,
    since: ledger::Follow,
}

/// Whether this session was deleted, its rows here or not.
fn lost(session: &str) -> String {
    format!(
        "(EXISTS(SELECT 1 FROM service_tree_names WHERE name={session})
         AND NOT EXISTS(SELECT 1 FROM service_sessions s WHERE s.session={session}))"
    )
}

/// Takes those away that this row names. A deleted session keeps none.
fn look(tx: &Transaction<'_>, row: &(String, i64), left: &mut BTreeSet<String>) -> Result<()> {
    let (table, number) = row;
    let sql = match table.as_str() {
        "deliveries" => "SELECT payload FROM deliveries WHERE rowid=?".to_owned(),
        name if ATTACHMENTS.contains(&name) => format!(
            "SELECT * FROM {name} WHERE rowid=? AND NOT {}",
            lost(&format!("{name}.session"))
        ),
        name if refers(name) => format!("SELECT * FROM \"{name}\" WHERE rowid=?"),
        _ => return Ok(()),
    };
    if left.is_empty() {
        return Ok(());
    }
    each(tx, &sql, &[number], |text| mentioned(text, left))
}

/// The next rows of the session in this table, and the uploads in them.
fn attached(
    tx: &Transaction<'_>,
    table: &'static str,
    s: &str,
) -> Result<(Piece, BTreeSet<String>)> {
    let (mut piece, mut named) = (Piece::default(), BTreeSet::new());
    if !there(tx, table)? {
        return Ok((piece, named));
    }
    let what = match table {
        "service_link_uploads" => "digest",
        _ => "body",
    };
    let sql = find(
        table,
        "session=?1",
        &format!("{},{what}", bytes(tx, table)?),
    );
    let mut rows = tx.prepare(&sql)?;
    let mut rows = rows.query([s])?;
    while !piece.full()
        && let Some(row) = rows.next()?
    {
        let key = key_of(row, table)?;
        let size = row.get(key.len())?;
        if let Some(found) = text(row, key.len() + 1)? {
            match table {
                "service_link_uploads" => {
                    named.insert(std::str::from_utf8(found)?.to_owned());
                }
                _ => named.extend(digests(found)),
            }
        }
        piece.add(table, key, size);
    }
    Ok((piece, named))
}

#[cfg(test)]
mod tests {
    use super::super::tests::Shelf;
    use super::*;
    use rusqlite::Connection;
    use std::sync::atomic::Ordering::Relaxed;

    const UPLOAD: &str = "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";

    /// Rows with these would speak against the deletion, or need more than a row.
    const OTHERWISE: [&str; 4] = [
        "agent_image_rounds",
        "service_answer_refusals",
        "service_invalid_events",
        "service_unbound",
    ];

    fn linked() -> Result<Shelf> {
        Shelf::new()?.with(|service| service.with_uploads().with_link("owner"))
    }

    /// A finished session `a` with `n` rows wherever it can have many, and a
    /// short one beside it. Some tables have `more`. Uploads that only it names,
    /// and one that both name.
    fn long(n: usize, more: usize) -> Result<Shelf> {
        let shelf = linked()?;
        for s in ["a", "b"] {
            shelf.add(s, &json!([]), &json!([]))?;
        }
        let db = Connection::open(shelf.path.join("ledger.sqlite"))?;
        db.execute_batch(&format!(
            "PRAGMA foreign_keys=OFF; PRAGMA ignore_check_constraints=ON; BEGIN;
             CREATE TEMP TABLE k AS WITH RECURSIVE k(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM k WHERE i<{n}) SELECT i FROM k;
             INSERT INTO deliveries(id,recipient,input_id,payload,due_at_ms,consumed)
               SELECT 1000+i,'session:a','d'||i,(SELECT payload FROM deliveries LIMIT 1),0,1000+i FROM k;
             INSERT INTO deliveries(recipient,input_id,payload,due_at_ms,origin)
               SELECT 'session:a','t'||i,CAST('{{\"tag\":\"timer\",\"timer_id\":\"t'||i||'\",\"payload\":\"\"}}' AS BLOB),1<<50,1000+i FROM k;
             INSERT INTO log SELECT 1000+i,'session:a',1+i,'d'||i,1+i,CAST(json_set(CAST((SELECT body FROM log WHERE actor='session:a') AS TEXT),
               '$.expected_rev',i,'$.input_id','d'||i,'$.source_pos',1+i) AS BLOB) FROM k;
             INSERT INTO effects SELECT 'e'||i,1000+i,CAST('{{\"effect_id\":\"e'||i||'\",\"kind\":\"write_prompt\",\"class\":\"never_repeat\",\"payload\":\"text\"}}' AS BLOB),1000+i,0 FROM k;
             INSERT INTO attempts SELECT 'e'||i,'scope',i,'a',1,1000+i,CAST('{{\"tag\":\"written\"}}' AS BLOB) FROM k;
             INSERT INTO service_frames SELECT 'a',i,'w',i,0,NULL FROM k;
             INSERT INTO transcript_events(session,epoch,seq,frame) SELECT 'a','w',i,'said' FROM k;
             INSERT INTO link_targets(id,worker,action,reviewed) SELECT 'e'||i,'w',CAST('\"Cancel\"' AS BLOB),0 FROM k;
             INSERT INTO service_drafts VALUES('b','d',1,CAST('{{\"text\":\"{UPLOAD}\"}}' AS BLOB));"
        ))?;
        for (table, rule) in TABLES {
            let many = matches!(rule, Own(_)) && !OTHERWISE.contains(table);
            let found = [
                "hidden_calls",
                "service_reasked",
                "service_checkpoints",
                "agent_call_wait",
            ];
            let columns = db
                .prepare("SELECT name,type FROM pragma_table_info(?)")?
                .query_map([table], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<(String, String)>>>()?;
            if columns.is_empty() || !(many || found.contains(table)) {
                continue;
            }
            let value = |(name, kind): &(String, String)| {
                match (*table, name.as_str()) {
                // Each in every second row, and a call only between known ones.
                ("service_links" | "child_positions" | "service_handoff_receipts", "session") => {
                    "iif(i%2,'a','x'||i)".to_owned()
                }
                ("service_links" | "child_positions" | "service_handoff_receipts", "source" | "child" | "destination") => {
                    "iif(i%2,'x'||i,'a')".into()
                }
                _ if matches!(rule, Own(own) if own.contains(&name.as_str())) => "'a'".into(),
                ("agent_calls" | "service_steers" | "agent_watches", "state") => "'finished'".into(),
                ("side_questions", "state") => "'answered'".into(),
                (_, "notice") => "'dropped'".into(),
                (_, "pending") => "0".into(),
                (_, "receipt" | "metadata") => "'{}'".into(),
                ("hidden_calls" | "agent_calls", "call") => "'x'||i".into(),
                (_, "attempt" | "answer" | "effect") if found.contains(table) => "'e'||i".into(),
                ("service_prompt_more" | "service_drafts" | "steer_reservations", "body") => format!(
                    "CAST('{{\"text\":\"\",\"content\":[{{\"type\":\"file\",\"name\":\"n\",\"digest\":\"'||printf('%064x',i%40)||'\"}},
                     {{\"type\":\"file\",\"name\":\"n\",\"digest\":\"{UPLOAD}\"}}]}}' AS BLOB)"
                ),
                ("service_link_uploads", "digest") => "printf('%064x',i%40+40)".into(),
                _ if kind == "BLOB" => "CAST('{\"i\":'||i||'}' AS BLOB)".into(),
                _ if kind == "INTEGER" => "i".into(),
                _ => "'x'||i".into(),
            }
            };
            let values: Vec<_> = columns.iter().map(value).collect();
            let rows = match *table {
                "agent_calls" | "service_drafts" | "service_end" | "service_ops" => more,
                _ => n,
            };
            db.execute(
                &format!(
                    "WITH RECURSIVE k(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM k WHERE i<{rows})
                     INSERT INTO {table} SELECT {} FROM k",
                    values.join(",")
                ),
                [],
            )
            .with_context(|| (*table).to_owned())?;
        }
        db.execute_batch(&format!(
            "INSERT INTO service_uploads SELECT printf('%064x',i),'text/plain',x'00' FROM k WHERE i<40;
             INSERT INTO service_uploads SELECT digest,'text/plain',x'00' FROM service_link_uploads GROUP BY digest;
             INSERT INTO service_uploads VALUES('{UPLOAD}','text/plain',x'00'); COMMIT;"
        ))?;
        drop(db);
        again(&shelf.close())
    }

    fn again(seed: &tempfile::TempDir) -> Result<Shelf> {
        let shelf = Shelf::copy_from(seed)?;
        // The contents are counted from the first change on.
        shelf.run("UPDATE service_trash_moves SET waited=1")?;
        Ok(shelf)
    }

    /// Everything that is stored, without what is different each time.
    fn all(shelf: &Shelf) -> Result<BTreeMap<String, Vec<String>>> {
        let db = Connection::open(shelf.path.join("ledger.sqlite"))?;
        let tx = db.unchecked_transaction()?;
        let mut found = BTreeMap::new();
        for (table, _) in names(&tx)? {
            // The plan has the numbers that the contents had, and a backup is noted.
            if ["backup_history", "home", "service_trash_plans"].contains(&table.as_str()) {
                continue;
            }
            let mut rows = tx.prepare(&format!("SELECT * FROM \"{table}\""))?;
            let width = rows.column_count();
            let mut rows: Vec<String> = rows
                .query_map([], |r| {
                    let row = (0..width)
                        .map(|n| r.get::<_, rusqlite::types::Value>(n))
                        .collect::<rusqlite::Result<Vec<_>>>()?;
                    Ok(format!("{row:?}"))
                })?
                .collect::<rusqlite::Result<_>>()?;
            rows.sort();
            if !rows.is_empty() {
                found.insert(table, rows);
            }
        }
        Ok(found)
    }

    /// Where each call of the ledger came from, and the steps of SQLite that it
    /// took for a turn to write.
    fn counted(shelf: &Shelf, work: impl FnOnce() -> Result<()>) -> Result<Vec<(String, u64)>> {
        let steps = ledger::steps::count(&shelf.db())?;
        let calls = Arc::new(std::sync::Mutex::new(Vec::<(String, u64)>::new()));
        let (seen, now) = (calls.clone(), steps.clone());
        ledger::steps::each(Some(Box::new(move |place| {
            let mut calls = seen.lock().expect("calls");
            let took = now.swap(0, Relaxed);
            if let Some(last) = calls.last_mut() {
                last.1 = took;
            }
            calls.push((format!("{place}"), 0));
        })));
        let done = work();
        ledger::steps::each(None);
        done?;
        let mut calls = std::mem::take(&mut *calls.lock().expect("calls"));
        if let Some(last) = calls.last_mut() {
            last.1 = steps.load(Relaxed);
        }
        Ok(calls)
    }

    #[test]
    fn no_turn_of_a_deletion_grows_with_the_session() -> Result<()> {
        let mut decided = Vec::new();
        for n in [3, 600] {
            let shelf = long(n, n)?;
            let other = shelf.texts("SELECT hex(body) FROM service_drafts WHERE session='b'")?;
            let plan = shelf.plan(&["a"])?;
            let calls = counted(&shelf, || {
                let state = shelf.erase_as("one", &plan)?;
                let kept = state.kept.first().map(|one| &one.reason);
                ensure!(state.gone.len() == 1, "{kept:?}");
                Ok(())
            })?;
            let most = calls
                .iter()
                .max_by_key(|(_, steps)| *steps)
                .context("call")?
                .clone();
            assert!(most.1 < 60_000, "{most:?}");
            // In this file are the pieces, in the other one what comes before.
            let (rest, first): (Vec<_>, Vec<_>) = calls
                .into_iter()
                .partition(|(place, _)| place.contains("purge/rest.rs"));
            assert!(!rest.is_empty());
            decided.push(
                first
                    .iter()
                    .map(|(_, steps)| *steps)
                    .max()
                    .context("turn")?,
            );
            let left = all(&shelf)?;
            // Empty reservations, and the other session.
            for (table, rows) in &left {
                let own = rows
                    .iter()
                    .filter(|row| row.contains("Text(\"a\")"))
                    .count();
                let kept = match table.as_str() {
                    "attempts" => n,
                    "service_tree_names" => 1,
                    _ => 0,
                };
                assert_eq!(own, kept, "{table}");
            }
            assert_eq!(left["service_uploads"].len(), 1);
            assert_eq!(
                shelf.texts("SELECT hex(body) FROM service_drafts WHERE session='b'")?,
                other
            );
            assert_eq!(shelf.left()?, ["b"]);
        }
        assert_eq!(decided[0], decided[1]);
        Ok(())
    }

    /// A piece would read a whole table of all sessions otherwise, and the
    /// decision would take as many rows as there are.
    #[test]
    fn an_index_finds_the_rows_of_a_session() -> Result<()> {
        let shelf = linked()?;
        let db = Connection::open(shelf.path.join("ledger.sqlite"))?;
        db.execute_batch(crate::execution::SCHEMA)?;
        let names = names(&db.unchecked_transaction()?)?;
        let mut wrong = Vec::new();
        for (table, rule) in TABLES {
            let Some(condition) = condition(*rule) else {
                continue;
            };
            ensure!(names.iter().any(|(name, _)| name == table), "no {table}");
            if matches!(rule, One("session=?1", _)) {
                let keys: String = db.query_row(
                    "SELECT group_concat(name) FROM pragma_table_info(?) WHERE pk>0",
                    [table],
                    |r| r.get(0),
                )?;
                if keys != "session" {
                    wrong.push(format!("{table} has more rows: {keys}"));
                }
            }
            let plan: Vec<String> = db
                .prepare(&format!(
                    "EXPLAIN QUERY PLAN SELECT 1 FROM {table} WHERE {condition}"
                ))?
                .query_map(["a"], |r| r.get(3))?
                .collect::<rusqlite::Result<_>>()?;
            let scans = plan.iter().any(|step| step.starts_with("SCAN"));
            let apart = SCANNED.contains(table) || ATTEMPTED.iter().any(|(name, _)| name == table);
            if scans && !apart || !scans && SCANNED.contains(table) {
                wrong.push(format!("{table}: {plan:?}"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
        Ok(())
    }

    fn finish(shelf: &Shelf) -> Result<()> {
        let gone = shelf.ask(&json!({"tag":"gone","sessions":["a"]}))?;
        ensure!(gone.gone.len() == 1);
        Ok(())
    }

    /// What a copy of this moment is once a person took it over.
    fn copy(shelf: &Shelf) -> Result<BTreeMap<String, Vec<String>>> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("ledger");
        std::fs::create_dir(&path)?;
        let file = shelf.db().backup(dir.path())?;
        std::fs::rename(file, path.join("ledger.sqlite"))?;
        let db = Journal::restore(&path, &dir.path().join("witness"))?;
        let copy = Shelf::from_db(dir, path, db);
        // Nobody is told "deleted" while nothing may be written.
        assert!(finish(&copy).is_err());
        restored::release(&copy.db(), "owner", 1000, 1)?;
        finish(&copy)?;
        all(&copy)
    }

    /// The files as a lost process leaves them. The log goes first: what moves
    /// to the other file meanwhile is then in both.
    fn killed(shelf: &std::path::Path) -> Result<tempfile::TempDir> {
        let dir = tempfile::tempdir()?;
        std::fs::create_dir(dir.path().join("ledger"))?;
        for name in [
            "ledger/ledger.sqlite-wal",
            "ledger/ledger.sqlite",
            "witness",
            "witness.lock",
        ] {
            // The log can be cut during its copy. Half of it would take back what
            // the other file has by then, and no lost process leaves that.
            while let Ok(file) = shelf.join(name).metadata()
                && std::fs::copy(shelf.join(name), dir.path().join(name))? != file.len()
            {
            }
        }
        Ok(dir)
    }

    /// The process ends after any of the commits. Nothing is gone before the
    /// decision, and after it a new start takes the rest, as does a copy that
    /// was made in between.
    #[test]
    fn wherever_it_stops_it_goes_on_or_never_began() -> Result<()> {
        let shelf = again(&long(5, 300)?.close())?;
        let before = all(&shelf)?;
        let plan = shelf.plan(&["a"])?;
        let steps = ledger::steps::count(&shelf.db())?;
        let (stops, root) = (Arc::new(std::sync::Mutex::new(Vec::new())), shelf.root());
        let seen = stops.clone();
        ledger::steps::each(Some(Box::new(move |_| {
            // Only what was written since the last one is another state.
            if steps.swap(0, Relaxed) > 0 {
                seen.lock().expect("stops").push(killed(&root));
            }
        })));
        let gone = shelf.erase_as("one", &plan);
        ledger::steps::each(None);
        assert_eq!(gone?.gone.len(), 1);
        let done = all(&shelf)?;
        assert!(!done.contains_key("service_deletions"));
        let stops = std::mem::take(&mut *stops.lock().expect("stops"));
        assert!(stops.len() > 60, "{}", stops.len());
        let stops = stops.into_iter().collect::<Result<Vec<_>>>()?;
        let look = |place: usize, stop: &tempfile::TempDir| -> Result<bool> {
            // Every second one without a start, as the release tool does it.
            let offline = place % 2 == 1;
            if offline {
                let settings = stop.path().join("settings");
                let (ledger, witness) = (stop.path().join("ledger"), stop.path().join("witness"));
                let more = json!({"ledger":ledger,"witness":witness,"provider_kinds":7});
                std::fs::write(&settings, more.to_string())?;
                finish_deletions(&settings)?;
            }
            let shelf = Shelf::copy_from(stop).with_context(|| place.to_string())?;
            if shelf.left()? == ["a", "b"] {
                assert_eq!(all(&shelf)?, before, "{place}");
                return Ok(true);
            }
            // In the middle of the rows that were many.
            if place == 30 {
                let image = Connection::open(shelf.path.join("ledger.sqlite"))?;
                assert!(matches!(
                    restored::backup_reader(&image)?,
                    ledger::BackupReader::NewerRelease
                ));
                drop(image);
                let whole = copy(&shelf)?;
                // The other one waits for its whole time again.
                for (table, rows) in done.iter().filter(|(t, _)| *t != "service_trash_moves") {
                    assert_eq!(whole.get(table), Some(rows), "{table}");
                }
                assert!(!whole.contains_key("service_deletions"));
            }
            if !offline {
                finish(&shelf)?;
            }
            assert_eq!(all(&shelf)?, done, "{place}");
            Ok(false)
        };
        // Each is a start of its own.
        let (look, stops) = (&look, &stops);
        let kept = std::thread::scope(|scope| -> Result<Vec<usize>> {
            let parts: Vec<_> = (0..4)
                .map(|part| {
                    scope.spawn(move || -> Result<Vec<usize>> {
                        let mut kept = Vec::new();
                        for (place, stop) in stops.iter().enumerate().skip(part).step_by(4) {
                            if look(place, stop)? {
                                kept.push(place);
                            }
                        }
                        Ok(kept)
                    })
                })
                .collect();
            let mut kept = Vec::new();
            for part in parts {
                kept.extend(part.join().expect("part")?);
            }
            Ok(kept)
        })?;
        assert!(
            kept.len() < 5 && kept.iter().all(|place| *place < 5),
            "{kept:?}"
        );
        Ok(())
    }

    /// The rest of `a` cannot go, first before its calls and then after them. Its
    /// parent is deleted all the same, and nobody is told that `a` is gone.
    #[test]
    fn a_deletion_that_fails_holds_up_no_other() -> Result<()> {
        let shelf = long(3, 3)?;
        let db = Connection::open(shelf.path.join("ledger.sqlite"))?;
        db.execute_batch(
            "PRAGMA foreign_keys=OFF; PRAGMA ignore_check_constraints=ON;
             UPDATE agent_calls SET caller='b',child='a';
             CREATE TRIGGER early BEFORE DELETE ON agent_calls
               WHEN EXISTS(SELECT 1 FROM service_sessions WHERE session='b') BEGIN SELECT RAISE(ABORT,'no'); END;
             CREATE TRIGGER late BEFORE DELETE ON service_ops WHEN OLD.session='a' BEGIN SELECT RAISE(ABORT,'no'); END;",
        )?;
        drop(db);
        let shelf = again(&shelf.close())?;
        let plan = shelf.plan(&["a"])?;
        assert!(shelf.erase_as("one", &plan).is_err());
        assert_eq!(shelf.left()?, ["b"]);
        assert_eq!(shelf.erase(&["b"])?, ["b"]);
        assert_eq!(shelf.db().read_with(unfinished)?, ["a"]);
        assert!(finish(&shelf).is_err());
        Connection::open(shelf.path.join("ledger.sqlite"))?.execute_batch("DROP TRIGGER late")?;
        finish(&shelf)
    }
}

//! The widgets of a session as rows of the Home ledger. The session's actor
//! writes them in the commit of its own turn after an explicit move.
//!
//! A widget is cleared when its publication generation falls behind its session's.
//! Before adding 1022 to WRITES, route /clear, generation locks and all generation
//! reads to the widget owner. After a move the fence on `session_widget_clears`
//! rejects Main's generation writes and locks, and Main reads can be stale.
//! Readers include background commands, managed calls, conversation notices,
//! session export, worker tasks and workflows.
use anyhow::{Context as _, Result, ensure};
use rusqlite::{OptionalExtension as _, Params, Row, params};
use serde_json::Value;

use super::{
    PublishOutcome, StoredWidget, UpdateOutcome,
    interactions::StoredInteraction,
    rules::{self, Click, Head, PublishRefusal, Session, UpdateRefusal},
};
use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx, LocalCas},
    session_rows::Body,
};

pub struct WidgetTables;

impl CoreTables for WidgetTables {
    const NAME: &'static str = "widgets";
    const STEPS: &'static [&'static str] = &[
        "
        CREATE TABLE core_widgets_sessions(
            session_id TEXT PRIMARY KEY,
            -- The most Clears that anyone has told of.
            generation INTEGER NOT NULL
        ) STRICT;
        CREATE TABLE core_widgets_documents(
            session_id TEXT NOT NULL,
            widget_id TEXT NOT NULL,
            -- Shown as w1, w2 and so on.
            number INTEGER NOT NULL,
            generation INTEGER NOT NULL,
            revision INTEGER NOT NULL,
            state_version INTEGER NOT NULL,
            closed INTEGER NOT NULL CHECK(closed IN (0,1)),
            body TEXT,
            object TEXT,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            PRIMARY KEY(session_id, widget_id),
            UNIQUE(session_id, number),
            CHECK((body IS NULL) <> (object IS NULL))
        ) STRICT;
        CREATE TABLE core_widgets_clicks(
            session_id TEXT NOT NULL,
            cmid TEXT NOT NULL,
            widget_id TEXT NOT NULL,
            -- NULL in records from before it was kept.
            generation INTEGER,
            retired INTEGER NOT NULL CHECK(retired IN (0,1)),
            settled INTEGER NOT NULL CHECK(settled IN (0,1)),
            created_at_ms INTEGER NOT NULL,
            record TEXT NOT NULL CHECK(json_valid(record)),
            PRIMARY KEY(session_id, cmid)
        ) STRICT;
        CREATE INDEX core_widgets_clicks_widget
            ON core_widgets_clicks(session_id, widget_id, created_at_ms);
    ",
        "
        CREATE TABLE core_widgets_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            generation TEXT NOT NULL DEFAULT '',
            at_ms INTEGER NOT NULL,
            restored INTEGER
        ) STRICT;
    ",
    ];
}

type Tx<'a> = CoreTx<'a, WidgetTables>;

pub(super) fn holder(session: &str, widget: &str) -> String {
    format!("{}/{session}/{widget}", session.len())
}

/// How often the session was cleared, as far as anyone has told.
///
/// # Errors
/// When the ledger cannot be read.
pub fn generation(db: &Connection, session: &str) -> Result<i64> {
    Ok(db
        .prepare_cached("SELECT generation FROM core_widgets_sessions WHERE session_id=?")?
        .query_row([session], |row| row.get(0))
        .optional()?
        .unwrap_or(0))
}

/// The main Store has counted `clears` Clears of the session. A lower number
/// than before comes from an older copy of it and brings nothing back.
///
/// # Errors
/// When the row cannot be written.
pub fn cleared(tx: &Tx<'_>, session: &str, clears: i64) -> Result<()> {
    if clears > generation(tx, session)? {
        tx.execute(
            "INSERT INTO core_widgets_sessions VALUES(?,?)
             ON CONFLICT(session_id) DO UPDATE SET generation=excluded.generation",
            params![session, clears],
        )?;
    }
    Ok(())
}

/// The session is purged. Repeating it changes nothing.
///
/// # Errors
/// When a row cannot be removed.
pub fn forget(tx: &Tx<'_>, session: &str) -> Result<()> {
    let mut query = tx.prepare(
        "SELECT widget_id FROM core_widgets_documents
         WHERE session_id=? AND object IS NOT NULL",
    )?;
    let held = query.query_map([session], |row| row.get::<_, String>(0))?;
    for widget in held.collect::<Result<Vec<_>, _>>()? {
        tx.release(&holder(session, &widget))?;
    }
    for table in ["documents", "clicks", "sessions"] {
        tx.execute(
            &format!("DELETE FROM core_widgets_{table} WHERE session_id=?"),
            [session],
        )?;
    }
    Ok(())
}

/// A row, before its Object is read.
struct Kept {
    session: String,
    widget: StoredWidget,
    /// Its session was not cleared since it was published.
    live: bool,
    body: Option<String>,
    object: Option<String>,
}

const KEPT: &str = "SELECT d.widget_id, d.number, d.revision, d.state_version, d.closed,
    d.created_at_ms, d.updated_at_ms, d.body, d.object, d.session_id,
    d.generation >= coalesce(s.generation,0)
    FROM core_widgets_documents AS d LEFT JOIN core_widgets_sessions AS s USING(session_id)";

fn kept(row: &Row<'_>) -> rusqlite::Result<Kept> {
    Ok(Kept {
        widget: StoredWidget {
            widget_id: row.get(0)?,
            handle: format!("w{}", row.get::<_, i64>(1)?),
            revision: row.get(2)?,
            state_version: row.get(3)?,
            closed: row.get(4)?,
            document: Value::Null,
            created_at_ms: row.get(5)?,
            updated_at_ms: row.get(6)?,
        },
        body: row.get(7)?,
        object: row.get(8)?,
        session: row.get(9)?,
        live: row.get(10)?,
    })
}

impl Kept {
    fn head(&self) -> Option<Head> {
        self.live.then_some(Head {
            revision: self.widget.revision,
            state_version: self.widget.state_version,
            closed: self.widget.closed,
        })
    }

    fn text(&mut self, cas: &LocalCas) -> Result<String> {
        if let Some(text) = self.body.take() {
            return Ok(text);
        }
        let object = self.object.as_ref().context("a widget has no document")?;
        String::from_utf8(cas.read(object)?)
            .with_context(|| format!("widget {} of {}", self.widget.widget_id, self.session))
    }

    fn read(mut self, cas: &LocalCas) -> Result<StoredWidget> {
        let document = serde_json::from_str(&self.text(cas)?)?;
        Ok(StoredWidget {
            document,
            ..self.widget
        })
    }
}

fn query(db: &Connection, rest: &str, bind: impl Params) -> Result<Vec<Kept>> {
    let mut query = db.prepare_cached(&format!("{KEPT} {rest}"))?;
    let rows = query.query_map(bind, kept)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn row(db: &Connection, session: &str, widget: &str) -> Result<Option<Kept>> {
    let of = "WHERE d.session_id=? AND d.widget_id=?";
    Ok(query(db, of, [session, widget])?.pop())
}

/// A widget that is not cleared.
///
/// # Errors
/// When the ledger or the Object cannot be read.
pub fn widget(
    db: &Connection,
    cas: &LocalCas,
    session: &str,
    id: &str,
) -> Result<Option<StoredWidget>> {
    let found = row(db, session, id)?.filter(|kept| kept.live);
    found.map(|kept| kept.read(cas)).transpose()
}

/// Those that are not cleared, by ID after `after`.
///
/// # Errors
/// When the ledger or an Object cannot be read.
pub fn widgets(
    db: &Connection,
    cas: &LocalCas,
    session: &str,
    after: Option<&str>,
    include_closed: bool,
    limit: i64,
) -> Result<Vec<StoredWidget>> {
    let rest = "WHERE d.session_id=?1 AND d.generation >= coalesce(s.generation,0)
        AND (?2 IS NULL OR d.widget_id > ?2) AND (?3 OR NOT d.closed)
        ORDER BY d.widget_id LIMIT ?4";
    let rows = query(db, rest, params![session, after, include_closed, limit])?;
    rows.into_iter().map(|kept| kept.read(cas)).collect()
}

/// Check only this session before accepting a widget command. A bad document
/// holds the session until repair, without reading any other session's Objects.
///
/// # Errors
/// If any current widget document cannot be read.
pub fn check_documents(db: &Connection, cas: &LocalCas, session: &str) -> Result<()> {
    let rest = "WHERE d.session_id=?1 AND d.generation >= coalesce(s.generation,0)";
    let mut statement = db.prepare_cached(&format!("{KEPT} {rest}"))?;
    for doc in statement.query_map([session], kept)? {
        serde_json::from_str::<serde::de::IgnoredAny>(&doc?.text(cas)?)?;
    }
    Ok(())
}

/// Collect image names one live document at a time.
///
/// # Errors
/// When the ledger or an Object cannot be read.
pub fn live_images(db: &Connection, cas: &LocalCas) -> Result<std::collections::HashSet<String>> {
    let mut images = std::collections::HashSet::new();
    let mut statement = db.prepare_cached(&format!(
        "{KEPT} WHERE d.generation >= coalesce(s.generation,0)"
    ))?;
    for doc in statement.query_map([], kept)? {
        super::collect_document_references(&doc?.text(cas)?, &mut images);
    }
    Ok(images)
}

fn session_now(db: &Connection, session: &str) -> Result<Session> {
    let generation = generation(db, session)?;
    let count = "SELECT count(*), count(*) FILTER (WHERE NOT closed AND generation>=?2)
        FROM core_widgets_documents WHERE session_id=?1";
    let (widgets, open) = db
        .prepare_cached(count)?
        .query_row(params![session, generation], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
    Ok(Session {
        generation,
        widgets,
        open,
    })
}

/// What a write would get. The answer holds as long as nobody else writes the
/// session, so its actor can ask before it stores images and commits.
///
/// # Errors
/// When the ledger cannot be read.
pub fn plan_publish(
    db: &Connection,
    session: &str,
    admitted: i64,
    id: &str,
) -> Result<Result<i64, PublishRefusal>> {
    let taken = row(db, session, id)?.is_some();
    Ok(rules::publish(session_now(db, session)?, admitted, taken))
}

fn put(tx: &Tx<'_>, session: &str, id: &str, body: Body) -> Result<()> {
    let holder = holder(session, id);
    tx.release(&holder)?;
    let (inline, object) = match body {
        Body::Inline(text) => (Some(text), None),
        Body::Object(object) => {
            let digest = object.digest().to_owned();
            tx.hold(&holder, object)?;
            (None, Some(digest))
        }
    };
    let changed = tx.execute(
        "UPDATE core_widgets_documents SET body=?3,object=?4 WHERE session_id=?1 AND widget_id=?2",
        params![session, id, inline, object],
    )?;
    ensure!(changed == 1, "the widget is gone");
    Ok(())
}

/// Store a new widget. `document` is JSON.
///
/// # Errors
/// When a row or the reference to its Object cannot be written.
pub fn publish(
    tx: &Tx<'_>,
    cas: &LocalCas,
    (session, admitted): (&str, i64),
    id: &str,
    document: Body,
    now_ms: i64,
) -> Result<PublishOutcome> {
    let number = match plan_publish(tx, session, admitted, id)? {
        Ok(number) => number,
        Err(PublishRefusal::Cleared) => return Ok(PublishOutcome::Cleared),
        Err(PublishRefusal::Limit) => return Ok(PublishOutcome::Limit),
        Err(PublishRefusal::Exists) => {
            let there = row(tx, session, id)?.context("the widget is gone")?;
            return Ok(PublishOutcome::Exists(there.read(cas)?));
        }
    };
    tx.execute(
        "INSERT INTO core_widgets_documents VALUES(?1,?2,?3,?4,1,1,0,'null',NULL,?5,?5)",
        params![session, id, number, admitted, now_ms],
    )?;
    put(tx, session, id, document)?;
    let stored = row(tx, session, id)?.context("the widget is gone")?;
    Ok(PublishOutcome::Committed(stored.read(cas)?))
}

/// Like [`plan_publish`], for a new document or, with `close`, the last one.
///
/// # Errors
/// When the ledger cannot be read.
pub fn plan_update(
    db: &Connection,
    session: &str,
    admitted: i64,
    id: &str,
    expected: i64,
    close: bool,
) -> Result<Result<Head, UpdateRefusal>> {
    let head = row(db, session, id)?.and_then(|kept| kept.head());
    let generation = generation(db, session)?;
    Ok(rules::update(generation, admitted, head, expected, close))
}

/// Replace the document of a widget, or close it with this one.
///
/// # Errors
/// When a row or the reference to its Object cannot be written.
pub fn update(
    tx: &Tx<'_>,
    cas: &LocalCas,
    (session, admitted): (&str, i64),
    (id, expected): (&str, i64),
    (document, close): (Body, bool),
    now_ms: i64,
) -> Result<UpdateOutcome> {
    let head = match plan_update(tx, session, admitted, id, expected, close)? {
        Ok(head) => head,
        Err(refusal) => return Ok(refusal.into()),
    };
    tx.execute(
        "UPDATE core_widgets_documents SET revision=?3,state_version=?4,closed=?5,updated_at_ms=?6
         WHERE session_id=?1 AND widget_id=?2",
        params![
            session,
            id,
            head.revision,
            head.state_version,
            head.closed,
            now_ms
        ],
    )?;
    put(tx, session, id, document)?;
    let stored = row(tx, session, id)?.context("the widget is gone")?;
    Ok(UpdateOutcome::Committed(stored.read(cas)?))
}

impl From<UpdateRefusal> for UpdateOutcome {
    fn from(refusal: UpdateRefusal) -> Self {
        match refusal {
            UpdateRefusal::Unknown => Self::Unknown,
            UpdateRefusal::Cleared => Self::Cleared,
            UpdateRefusal::Closed => Self::Closed,
            UpdateRefusal::Conflict(revision) => Self::Conflict(revision),
        }
    }
}

/// Record a click once for its message ID, and let every client draw the widget
/// again. The widget after it, or None if nothing was recorded.
///
/// # Errors
/// When a row cannot be written.
pub fn click(
    tx: &Tx<'_>,
    cas: &LocalCas,
    (session, admitted): (&str, i64),
    id: &str,
    record: &StoredInteraction,
) -> Result<Option<StoredWidget>> {
    let live = row(tx, session, id)?.is_some_and(|kept| kept.live);
    let taken = clicked(tx, session, &record.cmid)?.is_some();
    if !rules::click(generation(tx, session)?, admitted, live, taken) {
        return Ok(None);
    }
    tx.execute(
        "INSERT INTO core_widgets_clicks VALUES(?,?,?,?,0,0,?,?)",
        params![
            session,
            record.cmid,
            id,
            admitted,
            record.created_at_ms,
            serde_json::to_string(record)?
        ],
    )?;
    tx.execute(
        "UPDATE core_widgets_documents SET state_version=state_version+1,updated_at_ms=?3
         WHERE session_id=?1 AND widget_id=?2",
        params![session, id, record.created_at_ms],
    )?;
    widget(tx, cas, session, id)
}

struct Clicked {
    widget: String,
    click: Click,
    record: StoredInteraction,
}

fn clicked(db: &Connection, session: &str, cmid: &str) -> Result<Option<Clicked>> {
    let found: Option<(String, Click, String)> = db
        .prepare_cached(
            "SELECT widget_id,generation,retired,settled,record FROM core_widgets_clicks
             WHERE session_id=? AND cmid=?",
        )?
        .query_row([session, cmid], |row| {
            let click = Click {
                generation: row.get(1)?,
                retired: row.get(2)?,
                settled: row.get(3)?,
            };
            Ok((row.get(0)?, click, row.get(4)?))
        })
        .optional()?;
    let Some((widget, click, record)) = found else {
        return Ok(None);
    };
    Ok(Some(Clicked {
        widget,
        click,
        record: serde_json::from_str(&record)?,
    }))
}

/// The click with this message ID, whatever its widget.
///
/// # Errors
/// When the ledger cannot be read.
pub fn interaction(
    db: &Connection,
    session: &str,
    cmid: &str,
) -> Result<Option<StoredInteraction>> {
    Ok(clicked(db, session, cmid)?.map(|found| found.record))
}

/// The clicks on a widget, the newest first. `active`: only those that no
/// update made obsolete.
///
/// # Errors
/// When the ledger cannot be read.
pub fn interactions(
    db: &Connection,
    session: &str,
    id: &str,
    active: bool,
    limit: i64,
) -> Result<Vec<StoredInteraction>> {
    let mut query = db.prepare_cached(
        "SELECT record FROM core_widgets_clicks
         WHERE session_id=? AND widget_id=? AND (NOT ? OR NOT retired)
         ORDER BY created_at_ms DESC, cmid LIMIT ?",
    )?;
    let rows = query.query_map(params![session, id, active, limit], |row| {
        row.get::<_, String>(0)
    })?;
    rows.map(|record| Ok(serde_json::from_str(&record?)?))
        .collect()
}

/// Whether the prompt of a click may be queued now, by a write admitted in
/// `admitted`.
///
/// # Errors
/// When the ledger cannot be read.
pub fn deliverable(db: &Connection, session: &str, admitted: i64, cmid: &str) -> Result<bool> {
    let Some(found) = clicked(db, session, cmid)? else {
        return Ok(false);
    };
    let live = row(db, session, &found.widget)?.is_some_and(|kept| kept.live);
    let now = generation(db, session)?;
    Ok(found.click.deliverable(now, admitted, live))
}

/// An update made these clicks on the widget obsolete.
///
/// # Errors
/// When a row cannot be written.
pub fn retire(tx: &Tx<'_>, session: &str, id: &str, cmids: &[String]) -> Result<()> {
    for cmid in cmids {
        tx.execute(
            "UPDATE core_widgets_clicks SET retired=1
             WHERE session_id=? AND widget_id=? AND cmid=?",
            [session, id, cmid],
        )?;
    }
    Ok(())
}

/// The queue has the prompt of this click, or a person took it back. False if
/// there is no such click.
///
/// # Errors
/// When the row cannot be written.
pub fn settle(tx: &Tx<'_>, session: &str, cmid: &str) -> Result<bool> {
    let settle = "UPDATE core_widgets_clicks SET settled=1 WHERE session_id=? AND cmid=?";
    Ok(tx.execute(settle, [session, cmid])? == 1)
}

/// A click whose prompt a start may have to deliver.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Undelivered {
    pub session: String,
    /// The Clears that it was recorded after.
    pub generation: i64,
    pub cmid: String,
    pub message: String,
}

/// Those since `since_ms`, the oldest first. The caller still has to ask the
/// transcript whether the prompt has arrived.
///
/// # Errors
/// When the ledger cannot be read.
pub fn undelivered(db: &Connection, since_ms: i64) -> Result<Vec<Undelivered>> {
    let mut query = db.prepare_cached(
        "SELECT session_id,cmid FROM core_widgets_clicks
         WHERE created_at_ms>=? AND NOT retired AND NOT settled ORDER BY created_at_ms",
    )?;
    let keys = query.query_map([since_ms], |row| Ok((row.get(0)?, row.get(1)?)))?;
    let keys = keys.collect::<Result<Vec<(String, String)>, _>>()?;
    let mut open = Vec::new();
    for (session, cmid) in keys {
        let found = clicked(db, &session, &cmid)?.context("the click is gone")?;
        let live = row(db, &session, &found.widget)?.is_some_and(|kept| kept.live);
        if !found.click.is_open(live) {
            continue;
        }
        let generation = match found.click.generation {
            Some(generation) => generation,
            None => generation(db, &session)?,
        };
        open.push(Undelivered {
            session,
            generation,
            cmid,
            message: found.record.message,
        });
    }
    Ok(open)
}

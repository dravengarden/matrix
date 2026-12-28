//! Derive a child index from acknowledged frames. Keep no second copy of text.
use super::*;
use axum::{Extension, Json, Router, http::StatusCode as Code, routing::post};
use rusqlite::{OptionalExtension, Transaction};

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS child_positions(
        session TEXT, child TEXT, snapshot INTEGER, position INTEGER,
        PRIMARY KEY(session,child,snapshot,position)) STRICT, WITHOUT ROWID;",
    )?;
    Ok(())
}

pub(super) fn index(tx: &Transaction<'_>, session: &str, epoch: &str, seq: u64) -> Result<()> {
    tx.prepare_cached("INSERT INTO child_positions
        SELECT session, child, snapshot, position FROM (
          SELECT session, position,
            CASE json_extract(frame,'$.frame.event.update.sessionUpdate')
              WHEN 'cowboy_subagent' THEN json_extract(frame,'$.frame.event.update.sessionId')
              WHEN 'cowboy_subagent_event' THEN json_extract(frame,'$.frame.event.update.childSessionId') END AS child,
            json_extract(frame,'$.frame.event.update.sessionUpdate')='cowboy_subagent' AS snapshot
          FROM transcript_events JOIN service_frames USING(session,epoch,seq)
          WHERE session=? AND epoch=? AND seq=? AND instr(frame,'cowboy_subagent') AND json_valid(frame)
          AND json_extract(frame,'$.frame.event.event')='update')
        WHERE typeof(child)='text' AND length(child) BETWEEN 1 AND 256")?
        .execute((session,epoch,seq))?;
    Ok(())
}

const READ: &str =
    "SELECT f.position,f.changed,f.epoch,f.seq,json_extract(e.frame,'$.frame.event.update')
    FROM child_positions c JOIN service_frames f USING(session,position)
    JOIN transcript_events e USING(session,epoch,seq)
    WHERE c.session=? AND c.child=? AND c.snapshot=? AND c.position>?";

fn event(r: &rusqlite::Row<'_>) -> rusqlite::Result<ChildEvent> {
    Ok(ChildEvent {
        position: r.get(0)?,
        changed: r.get(1)?,
        worker: r.get(2)?,
        sequence: r.get(3)?,
        data: r.get(4)?,
    })
}

impl Joined {
    fn child_lookup(&self, who: Caller, q: ChildLookup) -> Result<ChildPage> {
        ensure!(
            self.owns_session(who, &q.session) && !q.ids.is_empty(),
            "missing session"
        );
        self.db.read_with(|tx| {
            let mut stmt = tx.prepare(&format!("{READ} ORDER BY c.position DESC LIMIT 1"))?;
            let cleared = clearing::position(tx, &q.session)?;
            let mut events = Vec::new();
            let mut size = 0;
            for child in q.ids {
                if let Some(row) = stmt
                    .query_row((&q.session, child, true, cleared), event)
                    .optional()?
                {
                    size += row.data.len();
                    ensure!(size <= 4 * 1024 * 1024, "lookup too large");
                    events.push(row);
                }
            }
            Ok(ChildPage {
                events,
                more: false,
            })
        })
    }

    fn child_read(&self, who: Caller, q: ChildRead) -> Result<ChildPage> {
        ensure!(
            self.owns_session(who, &q.session) && !(q.after.is_some() && q.before.is_some()),
            "invalid read"
        );
        self.db.read_with(|tx| {
            let order = if q.after.is_some() { "ASC" } else { "DESC" };
            let mut stmt = tx.prepare(&format!(
                "{READ} AND c.position<? ORDER BY c.position {order} LIMIT 101"
            ))?;
            let cleared = clearing::position(tx, &q.session)?;
            let mut rows = stmt.query((
                q.session,
                q.child,
                false,
                q.after.unwrap_or(0).max(cleared),
                q.before.unwrap_or(9_007_199_254_740_991),
            ))?;
            let mut events = Vec::new();
            let mut size = 0;
            let mut more = false;
            while let Some(r) = rows.next()? {
                let row = event(r)?;
                size += row.data.len();
                if events.len() == 100 || size > 2 * 1024 * 1024 && !events.is_empty() {
                    more = true;
                    break;
                }
                events.push(row);
            }
            if q.after.is_none() {
                events.reverse();
            }
            Ok(ChildPage { events, more })
        })
    }

    pub(crate) fn child_routes(&self, enabled: bool) -> Router {
        if !enabled {
            return Router::new();
        }
        let lookup = self.clone();
        let read = self.clone();
        Router::new()
            .route(
                "/v1/children/lookup",
                post(
                    move |Extension(w): Extension<Caller>, Json(q): Json<ChildLookup>| {
                        run(move || lookup.child_lookup(w, q))
                    },
                ),
            )
            .route(
                "/v1/children/read",
                post(
                    move |Extension(w): Extension<Caller>, Json(q): Json<ChildRead>| {
                        run(move || read.child_read(w, q))
                    },
                ),
            )
    }
}
async fn run(
    f: impl FnOnce() -> Result<ChildPage> + Send + 'static,
) -> Result<Json<ChildPage>, Code> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
        .map(Json)
        .map_err(|_| Code::CONFLICT)
}

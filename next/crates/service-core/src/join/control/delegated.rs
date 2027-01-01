//! What the sessions that one session started or asked are doing, and what
//! they ask the person. A read only: an answer goes to the child itself, as
//! from its own page.
use super::*;
use axum::{
    Extension, Json, Router,
    http::{StatusCode, header},
    routing::post,
};

/// A request of a child that is older than this is reported once.
pub(super) const ASKED_REMINDER_AFTER_MS: u64 = 2 * 60 * 1000;
const MAX_INPUTS: usize = 64;
/// One frame, and all frames of one answer.
const MAX_FRAME: usize = 256 * 1024;
const MAX_FRAMES: usize = 4 * 1024 * 1024;

struct Asked {
    request: String,
    position: u64,
    since: u64,
    frame: Option<String>,
}

/// The name under which this caller delegated to the child: one row by its key.
fn task(tx: &Transaction<'_>, caller: &str, child: &str) -> Result<Option<String>> {
    Ok(tx
        .prepare_cached(TASK)?
        .query_row((caller, child), |r| r.get(0))
        .optional()?)
}
const TASK: &str =
    "SELECT json_extract(receipt,'$.task_id') FROM agent_operations INDEXED BY agent_task
     WHERE caller=? AND json_extract(receipt,'$.result.session_id')=?
       AND json_extract(receipt,'$.task_id') IS NOT NULL LIMIT 1";

/// Whether the page showed the question that this answer names. The frame of a
/// question has one place in its session, and a later one never gets it again.
pub(in crate::join) fn same_question(
    tx: &Transaction<'_>,
    session: &str,
    sequence: u64,
    shown: u64,
) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM transcript_numbers n JOIN service_frames f USING(session,epoch,seq)
         WHERE n.session=? AND n.number=? AND f.position=?)",
        (session, sequence, shown),
        |r| r.get(0),
    )?)
}

/// Neither the receipts of a session nor its ended watches may make this slower.
#[test]
fn a_task_is_found_by_its_key_and_only_open_watches_are_read() -> Result<()> {
    let db = rusqlite::Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE service_sessions(session TEXT PRIMARY KEY)")?;
    let tx = db.unchecked_transaction()?;
    install(&tx)?;
    tx.execute_batch(
        "INSERT INTO service_sessions VALUES('n-a'),('n-b');
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<2000)
         INSERT INTO agent_operations SELECT 'n-a','op-'||i,'d',i,
           json_object('task_id','t-'||i,'result',json_object('session_id','n-'||i)) FROM n;
         INSERT INTO agent_operations VALUES('n-a','other','d',1,'{\"result\":{\"session_id\":\"n-x\"}}');",
    )?;
    assert_eq!(task(&tx, "n-a", "n-7")?.as_deref(), Some("t-7"));
    assert_eq!(task(&tx, "n-a", "n-x")?, None);
    assert_eq!(task(&tx, "n-b", "n-7")?, None);
    let plan = tx.query_row(&format!("EXPLAIN QUERY PLAN {TASK}"), ("n-a", "n-7"), |r| {
        r.get::<_, String>(3)
    })?;
    assert!(
        plan.contains("agent_task (caller=? AND <expr>=?)"),
        "{plan}"
    );
    Ok(())
}

impl Joined {
    /// The service of the account of this session. Without one it is only read.
    fn of(&self, session: &str) -> Self {
        self.lane(session).unwrap_or_else(|_| self.clone())
    }

    /// The open request of this session to a person. A turn takes the answers
    /// one after the other, a later request follows once this one is answered.
    fn asked(&self, session: &str, room: usize) -> Result<Option<Asked>> {
        let active: Option<String> = self.db.read_with(|tx| {
            Ok(tx
                .query_row(
                    "SELECT active FROM service_cursor WHERE session=?",
                    [session],
                    |r| r.get(0),
                )
                .optional()?
                .flatten())
        })?;
        let Some(active) = active else {
            return Ok(None);
        };
        let Some(state) = self.db.read(&key(session), None)? else {
            return Ok(None);
        };
        let state: Value = serde_json::from_str(&state.proposal.state)?;
        for decision in state["decisions"].as_array().into_iter().flatten() {
            if !self.open_question(session, &active, decision)? {
                continue;
            }
            let question = &decision["question"];
            let (Some(request), Some(number)) = (
                question["request"].as_str(),
                question["source"]["sequence"].as_u64(),
            ) else {
                continue;
            };
            return self.db.read_with(|tx| {
                Ok(tx
                    .query_row(
                        "SELECT f.position,f.changed,CASE WHEN length(e.frame)<=?3 THEN e.frame END
                         FROM transcript_numbers n JOIN transcript_events e USING(session,epoch,seq)
                         JOIN service_frames f USING(session,epoch,seq)
                         WHERE n.session=?1 AND n.number=?2",
                        (session, number, MAX_FRAME.min(room)),
                        |r| {
                            Ok(Asked {
                                request: request.into(),
                                position: r.get(0)?,
                                since: r.get(1)?,
                                frame: r.get(2)?,
                            })
                        },
                    )
                    .optional()?)
            });
        }
        Ok(None)
    }

    /// Whether a watched session has waited two minutes for the person since a
    /// result was held back. The results then go out, as in the old Matrix.
    pub(super) fn reminded(&self, caller: &str, now: u64, held: Option<u64>) -> Result<bool> {
        let Some(held) = held else {
            return Ok(false);
        };
        let children = self.db.read_with(|tx| {
            let mut stmt = tx.prepare_cached(
                "SELECT child,min(created_ms) FROM agent_watches INDEXED BY agent_watch_open
                 WHERE caller=? AND state='open' GROUP BY child LIMIT 256",
            )?;
            Ok(stmt
                .query_map([caller], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<(String, u64)>>>()?)
        })?;
        for (child, watched) in children {
            if let Some(asked) = self.of(&child).asked(&child, 0)?
                && (held..=now).contains(&(asked.since.max(watched) + ASKED_REMINDER_AFTER_MS))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Only sessions of the same person, and never one in the Trash.
    fn delegated(&self, who: Caller, ask: &DelegatedAsk) -> Result<Option<Delegated>> {
        let Caller::Person { subject } = who else {
            return Ok(None);
        };
        let person = Principal::Person(subject);
        let session = &ask.session;
        let found = self.db.read_with(|tx| {
            let Some(sender) = Self::registration_in(tx, session)? else {
                return Ok(None);
            };
            if !Self::person_matches(&person, &sender) {
                return Ok(None);
            }
            let visible = |child: &str| -> Result<Option<Registration>> {
                Ok(Self::registration_in(tx, child)?
                    .filter(|reg| Self::person_matches(&person, reg) && reg.owner == sender.owner))
            };
            // At most 256 watches are open in the whole service. The ended
            // ones of this session stay for as long as it does.
            let mut stmt = tx.prepare_cached(
                "SELECT call,child,prompt,created_ms FROM agent_watches INDEXED BY agent_watch_open
                 WHERE caller=? AND state='open' ORDER BY created_ms,call LIMIT 256",
            )?;
            let open = stmt
                .query_map([session], |r| {
                    Ok(Watch {
                        id: r.get(0)?,
                        caller: session.clone(),
                        child: r.get(1)?,
                        prompt: r.get(2)?,
                        created: r.get(3)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut watches = Vec::new();
            let mut asking = Vec::new();
            for w in open {
                let Some(reg) = visible(&w.child)? else {
                    continue;
                };
                if manage::trashed(tx, &w.child)?.is_some() {
                    continue;
                }
                // A person may have put the message into the running turn.
                let running = match steered_into(tx, &w.child, &w.prompt)? {
                    Some((state, _)) => state == "taken",
                    None => tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM service_ops o JOIN service_begin b
                         ON b.attempt=o.attempt WHERE o.session=? AND o.id=?)",
                        (&w.child, command(&w.prompt)),
                        |r| r.get(0),
                    )?,
                };
                let told = tx
                    .query_row(
                        "SELECT created_ms FROM agent_watches WHERE call=?",
                        [format!("{}-idle", w.id)],
                        |r| r.get(0),
                    )
                    .optional()?;
                watches.push(DelegatedWatch {
                    created: reg.creation == w.prompt,
                    running,
                    offline: machine::view(tx, &w.child)?
                        .is_some_and(|v| v.unreachable && !v.exited),
                    started: w.created,
                    task: task(tx, session, &w.child)?,
                    idle_told: told,
                    prompt: w.prompt,
                    child: w.child.clone(),
                });
                asking.push(w.child);
            }
            for child in &ask.children {
                if child != session
                    && visible(child)?.is_some()
                    && manage::trashed(tx, child)?.is_none()
                {
                    asking.push(child.clone());
                }
            }
            Ok(Some((watches, asking)))
        })?;
        let Some((watches, asking)) = found else {
            return Ok(None);
        };
        let mut inputs = Vec::new();
        let mut room = MAX_FRAMES;
        let mut seen = BTreeSet::new();
        for child in asking {
            if inputs.len() == MAX_INPUTS {
                break;
            }
            if !seen.insert(child.clone()) {
                continue;
            }
            if let Some(asked) = self.of(&child).asked(&child, room)? {
                room = room.saturating_sub(asked.frame.as_ref().map_or(0, String::len));
                inputs.push(DelegatedInput {
                    child: child.clone(),
                    request: asked.request,
                    position: asked.position,
                    since: asked.since,
                    frame: asked.frame,
                });
            }
        }
        Ok(Some(Delegated { watches, inputs }))
    }

    pub(crate) fn delegated_routes(&self) -> Router {
        let root = self.clone();
        Router::new().route(
            "/v1/delegated",
            post(
                move |Extension(who): Extension<Caller>, Json(ask): Json<DelegatedAsk>| async move {
                    let answer = tokio::task::spawn_blocking(move || root.delegated(who, &ask))
                        .await
                        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
                        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
                        .ok_or(StatusCode::FORBIDDEN)?;
                    Ok::<_, StatusCode>(([(header::CACHE_CONTROL, "no-store")], Json(answer)))
                },
            ),
        )
    }
}

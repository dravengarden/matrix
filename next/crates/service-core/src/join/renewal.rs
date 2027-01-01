//! A provider keeps what it read of a conversation only for a while. After
//! that the next prompt of a long conversation is paid for in full again. A
//! session that rested longer therefore goes on in a fresh conversation: the
//! first prompt carries a short digest and says where the history is. The
//! transcript, queue, worktree and settings of the session stay.
//!
//! The decision, the marker in the transcript, the forgotten conversation and
//! the start of the worker are one write. Before it the session has its old
//! context, after it the new one. The prompt itself takes its ordinary way.
use super::*;
use rules::{Digest, Policy};
use rusqlite::{OptionalExtension, Transaction};

mod rules;
mod settings;
mod view;
pub(in crate::join) use rules::MARKER;

/// Shorter rests say nothing about a cache.
const RECORDED_MS: u64 = 300_000;
/// Looking costs a few reads. Nothing becomes due within seconds.
const LOOK: std::time::Duration = std::time::Duration::from_secs(5);

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_cache_boundaries(
           session TEXT NOT NULL,position INTEGER NOT NULL,at_ms INTEGER NOT NULL,
           idle_ms INTEGER NOT NULL,context_used INTEGER NOT NULL,preamble TEXT NOT NULL,
           PRIMARY KEY(session,position)) STRICT;
         CREATE TABLE IF NOT EXISTS service_cache_choices(
           session TEXT PRIMARY KEY,enabled INTEGER NOT NULL) STRICT;
         CREATE TABLE IF NOT EXISTS service_cache_settings(
           owner TEXT PRIMARY KEY,revision INTEGER NOT NULL,request TEXT NOT NULL,body TEXT NOT NULL) STRICT;
         CREATE TABLE IF NOT EXISTS service_cache_decisions(
           session TEXT NOT NULL,epoch INTEGER NOT NULL,at_ms INTEGER NOT NULL,outcome TEXT NOT NULL,
           idle_ms INTEGER NOT NULL,context_used INTEGER,PRIMARY KEY(session,epoch)) STRICT;",
    )?;
    Ok(())
}

/// The newest fresh conversation begins after this position.
fn boundary(tx: &Transaction<'_>, session: &str) -> Result<u64> {
    Ok(tx.query_row(
        "SELECT coalesce(max(position),0) FROM service_cache_boundaries WHERE session=?",
        [session],
        |r| r.get(0),
    )?)
}

/// What the agent itself can still know began after this position. Unlike a
/// clear, a renewal hides nothing from a person.
pub(super) fn context_start(tx: &Transaction<'_>, session: &str) -> Result<u64> {
    Ok(boundary(tx, session)?.max(clearing::position(tx, session)?))
}

/// Until the agent answered in the fresh conversation every prompt to it
/// carries the same stored words, also one that follows a failed delivery.
pub(super) fn attach(tx: &Transaction<'_>, session: &str, text: &mut String) -> Result<()> {
    if linked::command(text) {
        return Ok(());
    }
    let newest: Option<(u64, String)> = tx
        .query_row(
            "SELECT position,preamble FROM service_cache_boundaries WHERE session=? ORDER BY position DESC LIMIT 1",
            [session],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((position, preamble)) = newest
        && position > clearing::position(tx, session)?
        && !answered(tx, session, position)?
    {
        text.insert_str(0, &preamble);
    }
    Ok(())
}

fn answered(tx: &Transaction<'_>, session: &str, after: u64) -> Result<bool> {
    Ok(tx.query_row(
        &format!(
            "SELECT EXISTS(SELECT 1 FROM service_frames f JOIN transcript_events e USING(session,epoch,seq)
             WHERE f.session=? AND f.position>? AND {OUTPUT})"
        ),
        (session, after),
        |r| r.get(0),
    )?)
}

/// The quotes of these names are escaped inside any text an agent wrote.
const OUTPUT: &str = r#"(instr(e.frame,'"agent_message_chunk"') OR instr(e.frame,'"agent_thought_chunk"') OR instr(e.frame,'"tool_call"'))"#;

/// The last finished turn of the present conversation.
struct Rest {
    /// The agent did nothing since.
    since: u64,
    used: Option<u64>,
    /// The figure is from before a compaction.
    stale: bool,
}

fn rest(tx: &Transaction<'_>, session: &str) -> Result<Option<Rest>> {
    let start = context_start(tx, session)?;
    let last: Option<(Option<u64>, Option<u64>)> = tx
        .query_row(
            "SELECT e.position,e.changed FROM service_begin b
             JOIN service_frames f ON f.session=b.session AND f.epoch=b.worker AND f.seq=b.position
             LEFT JOIN service_end n ON n.attempt=b.attempt
             LEFT JOIN service_frames e ON e.session=n.session AND e.epoch=n.worker AND e.seq=n.position
             WHERE b.session=? AND f.position>? ORDER BY f.position DESC LIMIT 1",
            (session, start),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    // A turn without an end is unfinished work, whatever became of it.
    let Some((Some(position), Some(ended))) = last else {
        return Ok(None);
    };
    let later: Option<u64> = tx.query_row(
        &format!(
            "SELECT max(f.changed) FROM service_frames f JOIN transcript_events e USING(session,epoch,seq)
             WHERE f.session=? AND f.position>? AND {OUTPUT}"
        ),
        (session, position),
        |r| r.get(0),
    )?;
    // Releases before the page had positions stored no time.
    if ended == 0 {
        return Ok(None);
    }
    let reading: Option<(u64, String)> = tx
        .query_row(
            "SELECT f.position,e.frame FROM service_frames f INDEXED BY service_frame_kind
             JOIN transcript_events e USING(session,epoch,seq)
             WHERE f.session=? AND f.kind='context_usage' AND f.position>? ORDER BY f.position DESC LIMIT 1",
            (session, start),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let (used, stale) = match reading {
        Some((at, frame)) => (
            serde_json::from_str::<Value>(&frame)?["frame"]["event"]["used"].as_u64(),
            tx.query_row(
                r#"SELECT EXISTS(SELECT 1 FROM service_frames f JOIN transcript_events e USING(session,epoch,seq)
                 WHERE f.session=? AND f.position>? AND instr(e.frame,'"compaction_update"'))"#,
                (session, at),
                |r| r.get(0),
            )?,
        ),
        None => (None, false),
    };
    Ok(Some(Rest {
        since: later.unwrap_or(0).max(ended),
        used,
        stale,
    }))
}

fn choice(tx: &Transaction<'_>, session: &str) -> Result<Option<bool>> {
    Ok(tx
        .query_row(
            "SELECT enabled FROM service_cache_choices WHERE session=?",
            [session],
            |r| r.get(0),
        )
        .optional()?)
}

/// Work that refers to what the agent did before. Its end must find the
/// conversation that began it.
fn unfinished(tx: &Transaction<'_>, session: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM agent_calls WHERE caller=?1 AND (state='open' OR notice='owed')
         UNION ALL SELECT 1 FROM agent_watches WHERE caller=?1 AND (state='open' OR notice='owed')
         UNION ALL SELECT 1 FROM side_questions WHERE session=?1 AND state IN ('waiting','pending')
         UNION ALL SELECT 1 FROM service_handoffs WHERE session=?1 AND active=1
         UNION ALL SELECT 1 FROM service_links WHERE session=?1 AND carrier IS NULL
         UNION ALL SELECT 1 FROM service_cleared WHERE session=?1 AND done=0)",
        [session],
        |r| r.get(0),
    )?)
}

/// Why this session never gets a fresh conversation by itself.
fn excluded(
    tx: &Transaction<'_>,
    session: &str,
    reg: &Registration,
) -> Result<Option<&'static str>> {
    if !reg.owner.signed_in() || reg.delegation.is_some() {
        return Ok(Some("ineligible"));
    }
    if clearing::position(tx, session)? == 0 && fork::source(tx, session)?.is_some() {
        return Ok(Some("fork"));
    }
    let child: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM agent_calls WHERE child=?)",
        [session],
        |r| r.get(0),
    )?;
    Ok(child.then_some("ineligible"))
}

struct Decision {
    outcome: &'static str,
    idle_ms: Option<u64>,
    used: Option<u64>,
    stale: bool,
}

const RENEWED: &str = "renewed";

fn decide(
    tx: &Transaction<'_>,
    session: &str,
    reg: &Registration,
    now: u64,
) -> Result<(Policy, Decision)> {
    let owner = reg.owner.manager().unwrap_or_default();
    let policy = Policy::of(
        &settings::values(tx, owner)?,
        choice(tx, session)?,
        &reg.provider,
    );
    let rest = rest(tx, session)?;
    let idle_ms = rest.as_ref().map(|r| now.saturating_sub(r.since));
    let used = rest.as_ref().and_then(|r| r.used);
    let stale = rest.as_ref().is_some_and(|r| r.stale);
    let outcome = if let Some(why) = excluded(tx, session, reg)? {
        why
    } else if policy.idle_minutes.is_none() {
        "no_preset"
    } else if !policy.enabled {
        "disabled"
    } else if idle_ms.is_none() {
        "no_history"
    } else if !idle_ms.is_some_and(|ms| policy.expired(ms)) {
        "cache_warm"
    } else if stale || used.is_none() {
        "usage_unknown"
    } else if used.is_some_and(|n| n < policy.min_context_tokens) {
        "small_context"
    } else if unfinished(tx, session)? {
        "background"
    } else {
        RENEWED
    };
    Ok((
        policy,
        Decision {
            outcome,
            idle_ms,
            used,
            stale,
        },
    ))
}

/// What one start could change, read before its write.
pub(super) struct Plan {
    digest: Option<Digest>,
    why: &'static str,
}

impl Joined {
    /// Ends an idle worker whose conversation would be renewed, so that the
    /// next prompt starts the fresh one. A worker cannot forget by itself.
    pub(super) fn renewal_due(&self, session: &str) -> bool {
        if !self.offers.renewal {
            return false;
        }
        {
            let mut rt = self.runtime.lock().unwrap();
            let now = std::time::Instant::now();
            if rt.cache_look.get(session).is_some_and(|t| now < *t) {
                return rt.cache_due.contains(session);
            }
            rt.cache_look.insert(session.into(), now + LOOK);
        }
        let due = self.rested_too_long(session).unwrap_or(false);
        let mut rt = self.runtime.lock().unwrap();
        if due {
            rt.cache_due.insert(session.into());
        } else {
            rt.cache_due.remove(session);
        }
        due
    }

    fn rested_too_long(&self, session: &str) -> Result<bool> {
        let reg = self.registration(session)?;
        if !self.host_idle(&reg) {
            return Ok(false);
        }
        let now = (self.now)();
        self.db.read_with(|tx| {
            // One that a person just resumed keeps its worker for a while.
            let (policy, found) = decide(tx, session, &reg, now)?;
            let began: u64 = tx.query_row(
                "SELECT coalesce((SELECT f.changed FROM service_runs r JOIN service_frames f
                 ON f.session=r.session AND f.epoch=r.worker WHERE r.session=? ORDER BY f.seq LIMIT 1),0)",
                [session],
                |r| r.get(0),
            )?;
            Ok(found.outcome == RENEWED && policy.expired(now.saturating_sub(began)))
        })
    }

    /// Only the prompt of a person, or one that a person wrote for later.
    /// Commands, reminders, notices and agents go on where they were.
    pub(super) fn plan_renewal(
        &self,
        session: &str,
        i: &Intake,
        start: Option<u64>,
    ) -> Result<Option<Plan>> {
        if !self.offers.renewal || start.is_none() || i.create {
            return Ok(None);
        }
        let a::Input::Message(m) = &i.input else {
            return Ok(None);
        };
        let body: Value = serde_json::from_str(&m.payload)?;
        // A start that a person asks for also follows a crash or an End. Only
        // after a rest may it begin anew.
        let waiting = if i.restart.is_some() {
            if !self.db.read_with(|tx| slept(tx, session))? {
                return Ok(None);
            }
            let (_, state) = self.latest(session)?;
            body["now"]
                .as_str()
                .or_else(|| state["cursor"]["queue"][0].as_str())
                .map(str::to_owned)
        } else {
            body["head"].as_str().map(str::to_owned)
        };
        let (id, text) = match body["tag"].as_str() {
            _ if waiting.is_some() => {
                let id = command(&waiting.unwrap_or_default());
                let text = self
                    .prompt_body(session, &id, &self.message(session, &id)?)?
                    .map(|m| m.text);
                (id, text)
            }
            Some("submit") => (
                i.id.clone(),
                i.more
                    .as_ref()
                    .map(|m| m.text.clone())
                    .or_else(|| body["prompt"]["text"].as_str().map(str::to_owned)),
            ),
            _ => return Ok(None),
        };
        let asked = i.notice.is_none()
            && !notice(&id)
            && self.command_sender(session, &id, Some(i))?.signed_in()
            && text.is_some_and(|t| !linked::command(&t));
        if !asked {
            return Ok(Some(Plan {
                digest: None,
                why: "not_eligible",
            }));
        }
        let now = (self.now)();
        let (found, prompts, reply) = self.db.read_with(|tx| {
            let (_, found) = decide(tx, session, &i.registration, now)?;
            if found.outcome != RENEWED {
                return Ok((found, vec![], String::new()));
            }
            let start = context_start(tx, session)?;
            Ok((
                found,
                prompts(tx, session, start)?,
                reply(tx, session, start)?,
            ))
        })?;
        if found.outcome != RENEWED {
            return Ok(Some(Plan {
                digest: None,
                why: found.outcome,
            }));
        }
        let tail = prompts.len().saturating_sub(3).max(1);
        let mut texts = Vec::new();
        for (n, id) in prompts.iter().enumerate() {
            // Only these are quoted.
            if n > 0 && n < tail {
                continue;
            }
            if let Some(more) = self.prompt_body(session, id, &self.message(session, id)?)? {
                texts.push(more.text);
            }
        }
        Ok(Some(Plan {
            digest: Some(Digest::of(&texts, &reply)),
            why: RENEWED,
        }))
    }

    /// Part of the write that starts the worker.
    pub(super) fn renew(
        &self,
        tx: &Transaction<'_>,
        session: &str,
        reg: &Registration,
        epoch: u64,
        plan: &Plan,
    ) -> Result<()> {
        let now = (self.now)();
        let (_, found) = decide(tx, session, reg, now)?;
        let view = machine::view(tx, session)?;
        let outcome = match &plan.digest {
            None => plan.why,
            Some(_) if found.outcome != RENEWED => found.outcome,
            // The start itself refuses whatever it cannot continue.
            Some(_)
                if !view
                    .as_ref()
                    .is_some_and(|v| v.exited && v.thread_id().is_some()) =>
            {
                "no_conversation"
            }
            Some(_) => RENEWED,
        };
        let idle = found.idle_ms.unwrap_or_default();
        if idle >= RECORDED_MS {
            tx.execute(
                "INSERT OR REPLACE INTO service_cache_decisions VALUES(?,?,?,?,?,?)",
                (session, epoch, now, outcome, idle, found.used),
            )?;
        }
        let (Some(digest), Some(mut view), RENEWED) = (&plan.digest, view, outcome) else {
            return Ok(());
        };
        let used = found.used.context("missing usage")?;
        let stream = format!("renewed:{epoch}");
        let marker = json!({"type":"runtime","frame":{"type":"worker_event","session_id":session,
            "worker_epoch":stream,"runtime_seq":1,"event":{"event":"update",
            "update":{"sessionUpdate":MARKER,"at":now,"idleMs":idle,"contextUsed":used}}}});
        let log = transcript::Stream::new(session, &stream)?;
        log.receive(tx, marker.to_string())?;
        let event = log.next(tx)?.context("missing marker")?;
        reads::advance(tx, session, &stream, &event, now)?;
        let position: u64 = tx.query_row(
            "SELECT max(position) FROM service_frames WHERE session=?",
            [session],
            |r| r.get(0),
        )?;
        // The history tools count from zero.
        let text = rules::preamble(
            session,
            position - 1,
            (idle, used),
            digest,
            self.offers.history_tools,
        );
        tx.execute(
            "INSERT INTO service_cache_boundaries VALUES(?,?,?,?,?,?)",
            (session, position, now, idle, used, text),
        )?;
        view.forget();
        tx.execute(
            "UPDATE link_views SET body=? WHERE session=?",
            (serde_json::to_vec(&view)?, session),
        )?;
        Ok(())
    }
}

/// The last worker ended for lack of use. What waited meanwhile does not count.
fn slept(tx: &Transaction<'_>, session: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM service_runs r WHERE r.session=? AND exited=1
           AND (idle_position IS NOT NULL OR EXISTS(
             SELECT 1 FROM service_ends e JOIN service_hibernated h USING(session,worker,effect)
             WHERE e.session=r.session AND e.epoch=r.epoch AND e.worker=r.worker AND e.effect GLOB 'end:idle:*')))",
        [session],
        |r| r.get(0),
    )?)
}

/// The prompts of persons that began a turn, oldest first.
fn prompts(tx: &Transaction<'_>, session: &str, after: u64) -> Result<Vec<String>> {
    let mut q = tx.prepare(
        "SELECT o.id,o.principal FROM service_begin b
         JOIN service_frames f ON f.session=b.session AND f.epoch=b.worker AND f.seq=b.position
         JOIN service_ops o ON o.attempt=b.attempt AND o.session=b.session
         WHERE b.session=? AND f.position>? ORDER BY f.position",
    )?;
    let rows = q.query_map((session, after), |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
    })?;
    let mut found = Vec::new();
    for row in rows {
        let (id, by) = row?;
        if !notice(&id)
            && serde_json::from_slice::<Principal>(&by)?.signed_in()
        {
            found.push(id);
        }
    }
    Ok(found)
}

/// A reminder or the end of a call, which the service wrote by itself.
fn notice(id: &str) -> bool {
    id.strip_prefix("command:notice").is_some_and(|rest| rest.starts_with([':', '-']))
}

/// The last message in which the agent said something.
fn reply(tx: &Transaction<'_>, session: &str, after: u64) -> Result<String> {
    let mut q = tx.prepare(
        "SELECT e.frame FROM service_frames f JOIN transcript_events e USING(session,epoch,seq)
         WHERE f.session=? AND f.position>? ORDER BY f.position DESC LIMIT 4096",
    )?;
    let mut rows = q.query((session, after))?;
    let (mut parts, mut message, mut bytes) = (Vec::new(), None, 0);
    while let Some(row) = rows.next()? {
        let frame = row.get_ref(0)?.as_str()?;
        bytes += frame.len();
        if bytes > 1 << 20 {
            break;
        }
        let words = parts.iter().any(|t: &String| !t.trim().is_empty());
        match body::Body::said(frame) {
            Ok(body::Said::Text(text, id)) => {
                if words && id.is_some() && message.is_some() && id != message {
                    break;
                }
                message = id.or(message);
                parts.push(text);
            }
            Ok(body::Said::Work) if words => break,
            _ if words && frame.contains("\"turn_started\"") => break,
            _ => {}
        }
    }
    Ok(parts.into_iter().rev().collect())
}

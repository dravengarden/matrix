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
use facts::Facts;
use rules::{Digest, Policy};
use rusqlite::{Connection, OptionalExtension, Transaction};

mod facts;
mod rules;
mod settings;
mod view;
pub(in crate::join) use rules::MARKER;

/// Shorter rests say nothing about a cache.
const RECORDED_MS: u64 = 300_000;
/// Looking costs a few reads. Nothing becomes due within seconds.
const LOOK: std::time::Duration = std::time::Duration::from_secs(5);

/// Only a service with the switch has these tables: the release before refuses
/// every deletion while there is a table that it does not know. Whatever reads
/// them without the switch asks `installed` first.
pub(crate) fn install(tx: &Transaction<'_>) -> Result<()> {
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
    facts::install(tx)
}

/// All of them come in one write. They stay when the switch goes off again.
pub(crate) fn installed(tx: &Connection) -> Result<bool> {
    Ok(tx.table_exists(None, "service_cache_boundaries")?)
}

/// The newest fresh conversation begins after this position.
pub(crate) fn boundary(tx: &Connection, session: &str) -> Result<u64> {
    if !installed(tx)? {
        return Ok(0);
    }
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

/// The newest boundary that no clear made void, with its stored words.
fn opening(tx: &Transaction<'_>, session: &str) -> Result<Option<(u64, String)>> {
    if !installed(tx)? {
        return Ok(None);
    }
    let newest: Option<(u64, String)> = tx
        .query_row(
            "SELECT position,preamble FROM service_cache_boundaries WHERE session=? ORDER BY position DESC LIMIT 1",
            [session],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let cleared = clearing::position(tx, session)?;
    Ok(newest.filter(|(position, _)| *position > cleared))
}

/// The last finished turn of the present conversation.
struct Rest {
    /// The agent did nothing since.
    since: u64,
    used: Option<u64>,
    /// The figure is from before a compaction.
    stale: bool,
}

fn rest(tx: &Transaction<'_>, session: &str, facts: &Facts) -> Result<Option<Rest>> {
    let start = context_start(tx, session)?;
    let Some(since) = facts.rests_since(start) else {
        return Ok(None);
    };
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
            facts.compacted > at,
        ),
        None => (None, false),
    };
    Ok(Some(Rest { since, used, stale }))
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
/// conversation that began it. What ended and is only to be told does not count.
fn unfinished(tx: &Transaction<'_>, session: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM agent_calls WHERE caller=?1 AND state='open'
         UNION ALL SELECT 1 FROM agent_watches WHERE caller=?1 AND state='open'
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
/// Its name in the previous Matrix. The prompt goes to the old conversation.
const FAILED: &str = "record_failed";

fn policy(tx: &Transaction<'_>, session: &str, reg: &Registration) -> Result<Policy> {
    let owner = reg.owner.manager().unwrap_or_default();
    Ok(Policy::of(
        &settings::values(tx, owner)?,
        choice(tx, session)?,
        &reg.provider,
    ))
}

/// What holds whatever the conversation is.
fn refused(
    tx: &Transaction<'_>,
    session: &str,
    reg: &Registration,
    policy: &Policy,
) -> Result<Option<&'static str>> {
    Ok(match excluded(tx, session, reg)? {
        Some(why) => Some(why),
        None if policy.idle_minutes.is_none() => Some("no_preset"),
        None if !policy.enabled => Some("disabled"),
        None => None,
    })
}

/// A few rows, whatever the length of the conversation. It also runs within
/// the write that starts a worker.
fn decide(
    tx: &Transaction<'_>,
    session: &str,
    reg: &Registration,
    facts: &Facts,
    now: u64,
) -> Result<(Policy, Decision)> {
    let policy = policy(tx, session, reg)?;
    let rest = rest(tx, session, facts)?;
    let idle_ms = rest.as_ref().map(|r| now.saturating_sub(r.since));
    let used = rest.as_ref().and_then(|r| r.used);
    let stale = rest.as_ref().is_some_and(|r| r.stale);
    let outcome = if let Some(why) = refused(tx, session, reg, &policy)? {
        why
    } else if facts::behind(tx, session, facts)? {
        "not_read"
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

/// The same once more, within the write.
struct Look {
    from: u64,
    next: facts::Step,
    found: Decision,
    view: Option<machine_link::View>,
    outcome: &'static str,
}

fn look_again(
    tx: &Transaction<'_>,
    session: &str,
    reg: &Registration,
    plan: &Plan,
    now: u64,
) -> Result<Look> {
    // Only what came since the look before this write.
    let facts = facts::load(tx, session)?;
    let from = facts.through;
    let next = facts::step(tx, session, facts, facts::WITHIN)?;
    let (_, found) = decide(tx, session, reg, &next.facts, now)?;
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
    Ok(Look {
        from,
        next,
        found,
        view,
        outcome,
    })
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
        if self.db.read_with(|tx| {
            let policy = policy(tx, session, &reg)?;
            Ok(refused(tx, session, &reg, &policy)?.is_some())
        })? {
            return Ok(false);
        }
        let (facts, _) = self.cache_facts(session, true)?;
        let now = (self.now)();
        self.db.read_with(|tx| {
            // One that a person just resumed keeps its worker for a while.
            let (policy, found) = decide(tx, session, &reg, &facts, now)?;
            let began: u64 = tx.query_row(
                "SELECT coalesce((SELECT f.changed FROM service_runs r JOIN service_frames f
                 ON f.session=r.session AND f.epoch=r.worker WHERE r.session=? ORDER BY f.seq LIMIT 1),0)",
                [session],
                |r| r.get(0),
            )?;
            Ok(found.outcome == RENEWED && policy.expired(now.saturating_sub(began)))
        })
    }

    /// Until the agent answered in the fresh conversation every prompt to it
    /// carries the same stored words, also one that follows a failed delivery.
    /// A conversation that began fresh keeps them when the switch is off.
    pub(super) fn open_renewed(&self, session: &str, text: &mut String) -> Result<()> {
        if linked::command(text) {
            return Ok(());
        }
        let Some((position, preamble)) = self.db.read_with(|tx| {
            Ok(opening(tx, session)?.filter(|(position, _)| {
                facts::load(tx, session).map_or(true, |facts| facts.spoke <= *position)
            }))
        })?
        else {
            return Ok(());
        };
        // Said twice it only costs a little. Missing, the agent knows nothing.
        if self
            .cache_facts(session, true)
            .map_or(true, |(facts, _)| facts.spoke <= position)
        {
            text.insert_str(0, &preamble);
        }
        Ok(())
    }

    /// The prompt of a person, also one that a person wrote for later, and the
    /// report that work of this session ended, as in the previous Matrix.
    /// Commands, reminders and agents go on where they were. A fault never
    /// fails the prompt, it goes to the old conversation.
    pub(super) fn plan_renewal(
        &self,
        session: &str,
        i: &Intake,
        start: Option<u64>,
    ) -> Option<Plan> {
        self.planned(session, i, start).unwrap_or_else(|error| {
            // Only the kind of the fault. Its words may quote a row.
            let kind = if error.is::<rusqlite::Error>() {
                "storage"
            } else if error.is::<serde_json::Error>() {
                "unreadable"
            } else {
                "refused"
            };
            eprintln!("Could not prepare a fresh conversation for {session}: {kind}");
            Some(Plan {
                digest: None,
                why: FAILED,
            })
        })
    }

    fn planned(&self, session: &str, i: &Intake, start: Option<u64>) -> Result<Option<Plan>> {
        if !self.offers.renewal || start.is_none() || i.create {
            return Ok(None);
        }
        let a::Input::Message(m) = &i.input else {
            return Ok(None);
        };
        let body: Value = serde_json::from_str(&m.payload)?;
        let waiting = if i.restart.is_some() {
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
            // One that is sent again keeps the name of the prompt.
            Some("submit") => (
                body["prompt"]["id"]
                    .as_str()
                    .map_or_else(|| i.id.clone(), command),
                i.more
                    .as_ref()
                    .map(|m| m.text.clone())
                    .or_else(|| body["prompt"]["text"].as_str().map(str::to_owned)),
            ),
            _ => return Ok(None),
        };
        let asked = text.is_some_and(|t| !linked::command(&t))
            && (reports(&id)
                || (i.notice.is_none()
                    && !notice(&id)
                    && self.command_sender(session, &id, Some(i))?.signed_in()));
        // Also when this prompt keeps the conversation: the write looks again.
        let (facts, _) = self.cache_facts(session, true)?;
        if !asked {
            return Ok(Some(Plan {
                digest: None,
                why: "not_eligible",
            }));
        }
        // A start that a person asks for also follows a crash, or a turn that
        // its worker did not end. There the old conversation is the only record.
        if i.restart.is_some() && (facts.interrupted() || !self.ended_well(session)?) {
            return Ok(Some(Plan {
                digest: None,
                why: "interrupted",
            }));
        }
        let now = (self.now)();
        let (found, start) = self.db.read_with(|tx| {
            Ok((
                decide(tx, session, &i.registration, &facts, now)?.1,
                context_start(tx, session)?,
            ))
        })?;
        if found.outcome != RENEWED {
            return Ok(Some(Plan {
                digest: None,
                why: found.outcome,
            }));
        }
        let reply = self.last_reply(session, start, facts.spoke)?;
        let mut texts = Vec::new();
        for asked in facts.asked(start) {
            if asked.prompt
                && let Some(more) =
                    self.prompt_body(session, &asked.id, &self.message(session, &asked.id)?)?
            {
                texts.push(more.text);
            }
            texts.extend(self.db.read_with(|tx| steered(tx, session, &asked.id))?);
        }
        Ok(Some(Plan {
            digest: Some(Digest::of(&texts, &reply)),
            why: RENEWED,
        }))
    }

    /// The last worker ended, and not because it was dead already.
    fn ended_well(&self, session: &str) -> Result<bool> {
        let Some(view) = self.db.read_with(|tx| machine::view(tx, session))? else {
            return Ok(false);
        };
        let dead = again::end_of_dead(view.binding.epoch);
        Ok(view.exited
            && !view.crashed
            && !view.worker_fault
            && !view.uncertain_effect
            && self
                .db
                .read(&format!("end:{session}"), None)?
                .is_none_or(|end| end.input_id != dead))
    }

    /// Part of the write that starts the worker. Whatever can be wrong with the
    /// conversation shows in the look, before anything of the renewal is
    /// written. Then the start goes on with the old one.
    pub(super) fn renew(
        &self,
        tx: &Transaction<'_>,
        session: &str,
        reg: &Registration,
        epoch: u64,
        plan: &Plan,
    ) -> Result<()> {
        let now = (self.now)();
        let record = |outcome: &str, idle: u64, used: Option<u64>| {
            tx.execute(
                "INSERT OR REPLACE INTO service_cache_decisions VALUES(?,?,?,?,?,?)",
                (session, epoch, now, outcome, idle, used),
            )
        };
        let Ok(Look {
            from,
            next,
            found,
            view,
            outcome,
        }) = look_again(tx, session, reg, plan, now)
        else {
            record(FAILED, 0, None)?;
            return Ok(());
        };
        if next.facts.through > from {
            facts::save(tx, session, from, &next)?;
        }
        let idle = found.idle_ms.unwrap_or_default();
        if idle >= RECORDED_MS || outcome == FAILED {
            record(outcome, idle, found.used)?;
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
        self.note_cleared(tx, session, &view)?;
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

/// A reminder or the end of a call, which the service wrote by itself.
fn notice(id: &str) -> bool {
    id.strip_prefix("command:notice")
        .is_some_and(|rest| rest.starts_with([':', '-']))
}

/// The end of work that this session began. A reminder that others still work
/// is none.
fn reports(id: &str) -> bool {
    id.strip_prefix("command:notice:")
        .is_some_and(|call| !call.ends_with("-idle"))
}

/// The name of a prompt without that of its command.
fn prompt_of(id: &str) -> &str {
    id.strip_prefix("command:").unwrap_or(id)
}

/// Additions to one turn that are looked at.
const STEERS: usize = 16;

/// What a person added while the turn of this prompt ran, oldest first.
fn steered(tx: &Transaction<'_>, session: &str, id: &str) -> Result<Vec<String>> {
    let mut q = tx.prepare(
        "SELECT text,person FROM service_steers INDEXED BY steer_history WHERE session=? AND prompt=?
         AND operation NOT GLOB 'wrap/*' AND state IN ('taken','unclear') ORDER BY rowid DESC LIMIT ?",
    )?;
    let rows = q
        .query_map((session, prompt_of(id), STEERS), |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
        .collect::<rusqlite::Result<Vec<(String, Vec<u8>)>>>()?;
    let mut texts = Vec::new();
    for (text, by) in rows.into_iter().rev() {
        if serde_json::from_slice::<Principal>(&by)?.signed_in() {
            texts.push(text);
        }
    }
    Ok(texts)
}

/// Frames of one read and of all, when the last answer is put together.
const PAGE: usize = 256;
const PAGES: usize = 16;

impl Joined {
    /// The last message in which the agent said something, from its last
    /// words back. Each page is a read of its own and is looked at after it.
    fn last_reply(&self, session: &str, after: u64, spoke: u64) -> Result<String> {
        let (mut parts, mut message, mut bytes) = (Vec::new(), None, 0);
        let mut before = spoke + 1;
        'all: for _ in 0..PAGES {
            let page = self.db.read_with(|tx| {
                let mut q = tx.prepare(
                    "SELECT f.position,e.frame FROM service_frames f JOIN transcript_events e USING(session,epoch,seq)
                     WHERE f.session=? AND f.position>? AND f.position<? ORDER BY f.position DESC LIMIT ?",
                )?;
                let mut rows = q.query((session, after, before, PAGE))?;
                let (mut page, mut size) = (Vec::<(u64, String)>::new(), 0);
                while size < 1 << 18
                    && let Some(row) = rows.next()?
                {
                    let frame: String = row.get(1)?;
                    size += frame.len();
                    page.push((row.get(0)?, frame));
                }
                Ok(page)
            })?;
            let Some((first, _)) = page.last() else {
                break;
            };
            before = *first;
            for (_, frame) in &page {
                bytes += frame.len();
                if bytes > 1 << 20 {
                    break 'all;
                }
                let words = parts.iter().any(|t: &String| !t.trim().is_empty());
                match body::Body::said(frame) {
                    Ok(body::Said::Text(text, id)) => {
                        if words && id.is_some() && message.is_some() && id != message {
                            break 'all;
                        }
                        message = id.or(message);
                        parts.push(text);
                    }
                    Ok(body::Said::Work) if words => break 'all,
                    _ if words && frame.contains("\"turn_started\"") => break 'all,
                    _ => {}
                }
            }
        }
        Ok(parts.into_iter().rev().collect())
    }
}

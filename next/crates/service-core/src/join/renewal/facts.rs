//! What the rule and the pages need of a conversation, kept as small facts.
//! They follow the transcript in steps of a bounded number of frames, each in
//! a read of its own. Nothing else here reads frames by their number.
use super::*;
use rusqlite::{OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};

/// Frames and bytes of one step.
const ROWS: usize = 256;
const BYTES: usize = 1 << 19;
/// Turns that one look stores.
const TURNS: usize = 256;
/// Steps of one look before a decision, and of one for a page. A longer rest
/// is for the next look.
const STEPS: usize = 64;
const SHOWN: usize = 4;
/// What may be new since the look just before a write.
pub(super) const WITHIN: usize = 64;
/// A page alone does not store less than this.
const WORTH: u64 = 256;
/// Turns that the totals cover.
pub(super) const KEPT: usize = 1000;
/// Prompts that a digest quotes besides the first.
const LAST: usize = 3;
/// The quotes of these names are escaped inside any text an agent wrote.
const OUTPUT: [&str; 3] = [
    "\"agent_message_chunk\"",
    "\"agent_thought_chunk\"",
    "\"tool_call\"",
];

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_cache_facts(
           session TEXT PRIMARY KEY,through INTEGER NOT NULL,body TEXT NOT NULL) STRICT;
         CREATE TABLE IF NOT EXISTS service_cache_turns(
           session TEXT NOT NULL,ended INTEGER NOT NULL,began INTEGER NOT NULL,ended_ms INTEGER NOT NULL,
           gap_ms INTEGER,person INTEGER NOT NULL,new_worker INTEGER NOT NULL,renewed INTEGER NOT NULL,
           compacted INTEGER NOT NULL,reason TEXT NOT NULL,input INTEGER,cached INTEGER,output INTEGER,
           thought INTEGER,PRIMARY KEY(session,ended)) STRICT;",
    )?;
    Ok(())
}

/// A turn in which a person asked for something.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Asked {
    at: u64,
    pub id: String,
    /// Its prompt is theirs too, not only what they added while it ran.
    pub prompt: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Open {
    attempt: String,
    began: u64,
    begun_ms: u64,
    epoch: String,
    person: bool,
    id: Option<String>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Facts {
    /// Every frame up to here is in them.
    #[serde(skip)]
    pub through: u64,
    /// The last words, thoughts or tools of the agent.
    pub spoke: u64,
    pub spoke_ms: u64,
    pub compacted: u64,
    /// The last time a worker said that it crashed.
    crashed: u64,
    /// The turn that has no end yet.
    open: Option<Open>,
    /// The last one that has.
    began: u64,
    ended: u64,
    ended_ms: u64,
    epoch: String,
    /// The agent ended it, not the end of its worker.
    whole: bool,
    first: Option<Asked>,
    last: Vec<Asked>,
}

impl Facts {
    /// The last finished turn of the conversation that began after `start`,
    /// and since when the agent did nothing. One without an end is unfinished
    /// work, whatever became of it. Old releases stored no time.
    pub fn rests_since(&self, start: u64) -> Option<u64> {
        if self.open.is_some() || self.began <= start || self.ended_ms == 0 {
            return None;
        }
        let later = (self.spoke > self.ended).then_some(self.spoke_ms);
        Some(later.unwrap_or(0).max(self.ended_ms))
    }

    pub fn interrupted(&self) -> bool {
        self.open.is_some() || (self.ended > 0 && !self.whole) || self.crashed > self.ended
    }

    /// The first turn with words of a person and the last ones, oldest first.
    pub fn asked(&self, start: u64) -> Vec<Asked> {
        let first = self.first.iter().filter(|a| a.at > start);
        let last = self
            .last
            .iter()
            .filter(|a| a.at > start && self.first.as_ref().is_none_or(|f| f.at != a.at));
        first.chain(last).cloned().collect()
    }

    fn remember(&mut self, asked: Asked, start: u64) {
        if asked.at <= start {
            return;
        }
        if self.first.as_ref().is_none_or(|f| f.at <= start) {
            self.first = Some(asked.clone());
        }
        if self.last.len() == LAST {
            self.last.remove(0);
        }
        self.last.push(asked);
    }
}

/// One finished turn, as the page shows it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Turn {
    pub ended: u64,
    began: u64,
    pub ended_ms: u64,
    pub gap_ms: Option<u64>,
    pub person: bool,
    pub new_worker: bool,
    pub renewed: bool,
    pub compacted: bool,
    pub reason: String,
    pub input: Option<u64>,
    pub cached: Option<u64>,
    pub output: Option<u64>,
    pub thought: Option<u64>,
    /// What the provider wrote to its cache, a part of what it did not read
    /// from there. Only its own frame has it.
    pub written: Option<u64>,
}

pub(super) struct Step {
    pub facts: Facts,
    turns: Vec<Turn>,
    /// The last frame was among them.
    pub all: bool,
}

pub(super) fn load(tx: &Transaction<'_>, session: &str) -> Result<Facts> {
    let kept: Option<(u64, String)> = tx
        .query_row(
            "SELECT through,body FROM service_cache_facts WHERE session=?",
            [session],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(match kept {
        Some((through, body)) => Facts {
            through,
            ..serde_json::from_str(&body)?
        },
        None => Facts::default(),
    })
}

/// Whether frames came after these facts.
pub(super) fn behind(tx: &Transaction<'_>, session: &str, facts: &Facts) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM service_frames WHERE session=? AND position>?)",
        (session, facts.through),
        |r| r.get(0),
    )?)
}

/// Takes in the next frames, at most `rows`.
pub(super) fn step(
    tx: &Transaction<'_>,
    session: &str,
    mut facts: Facts,
    rows: usize,
) -> Result<Step> {
    let from = facts.through;
    let (mut seen, mut bytes) = (0, 0);
    {
        let mut q = tx.prepare(
            "SELECT f.position,f.changed,e.frame FROM service_frames f
             LEFT JOIN transcript_events e USING(session,epoch,seq)
             WHERE f.session=? AND f.position>? ORDER BY f.position LIMIT ?",
        )?;
        let mut found = q.query((session, from, rows))?;
        while bytes < BYTES
            && let Some(row) = found.next()?
        {
            seen += 1;
            facts.through = row.get(0)?;
            let Some(frame) = row.get_ref(2)?.as_str_or_null()? else {
                continue;
            };
            bytes += frame.len();
            if OUTPUT.iter().any(|name| frame.contains(name)) {
                (facts.spoke, facts.spoke_ms) = (facts.through, row.get(1)?);
            }
            if frame.contains("\"compaction_update\"") {
                facts.compacted = facts.through;
            }
            if frame.contains("\"state\":\"crashed\"")
                && serde_json::from_str::<Value>(frame)
                    .is_ok_and(|f| f["frame"]["event"]["event"] == "status")
            {
                facts.crashed = facts.through;
            }
        }
    }
    let mut turns = Vec::new();
    let all = seen < rows && bytes < BYTES;
    if seen == 0 {
        return Ok(Step { facts, turns, all });
    }
    let start = context_start(tx, session)?;
    let begun = tx
        .prepare(
            "SELECT f.position,f.changed,f.epoch,b.attempt,o.id,o.principal FROM service_frames f
             CROSS JOIN service_begin b ON b.session=f.session AND b.worker=f.epoch AND b.position=f.seq
             LEFT JOIN service_ops o ON o.attempt=b.attempt AND o.session=b.session
             WHERE f.session=? AND f.position>? AND f.position<=? ORDER BY f.position",
        )?
        .query_map((session, from, facts.through), |r| {
            let open = Open {
                began: r.get(0)?,
                begun_ms: r.get(1)?,
                epoch: r.get(2)?,
                attempt: r.get(3)?,
                person: false,
                id: r.get(4)?,
            };
            Ok((open, r.get(5)?))
        })?
        .collect::<rusqlite::Result<Vec<(Open, Option<Vec<u8>>)>>>()?;
    for (mut open, by) in begun {
        turns.extend(finish(tx, session, &mut facts, start)?);
        if let (Some(id), Some(by)) = (&open.id, by)
            && !notice(id)
            && serde_json::from_slice::<Principal>(&by)?.signed_in()
        {
            let asked = Asked {
                at: open.began,
                id: id.clone(),
                prompt: true,
            };
            open.person = true;
            facts.remember(asked, start);
        }
        facts.open = Some(open);
    }
    turns.extend(finish(tx, session, &mut facts, start)?);
    Ok(Step { facts, turns, all })
}

/// The open turn, when its end is among the frames that were taken in.
fn finish(
    tx: &Transaction<'_>,
    session: &str,
    facts: &mut Facts,
    start: u64,
) -> Result<Option<Turn>> {
    let Some(open) = facts.open.take() else {
        return Ok(None);
    };
    let end: Option<(u64, u64, String)> = tx
        .query_row(
            "SELECT f.position,f.changed,e.frame FROM service_end n
             CROSS JOIN service_frames f ON f.session=n.session AND f.epoch=n.worker AND f.seq=n.position
             JOIN transcript_events e ON e.session=f.session AND e.epoch=f.epoch AND e.seq=f.seq
             WHERE n.attempt=? AND n.session=? AND f.position<=?",
            (&open.attempt, session, facts.through),
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((ended, ended_ms, frame)) = end else {
        facts.open = Some(open);
        return Ok(None);
    };
    let event = serde_json::from_str::<Value>(&frame)
        .map(|mut v| v["frame"]["event"].take())
        .unwrap_or_default();
    let count = |name: &str| event["usage"][name].as_u64();
    let input = count("input_tokens");
    let (since, cleared) = (facts.ended, clearing::position(tx, session)?);
    let before = since > cleared;
    let within = |sql: &str, to: u64| -> Result<bool> {
        Ok(tx.query_row(sql, (session, since, to), |r| r.get(0))?)
    };
    let turn = Turn {
        ended,
        began: open.began,
        ended_ms,
        gap_ms: (before && facts.ended_ms > 0)
            .then(|| open.begun_ms.saturating_sub(facts.ended_ms)),
        person: open.person,
        new_worker: before && facts.epoch != open.epoch,
        renewed: within(
            "SELECT EXISTS(SELECT 1 FROM service_cache_boundaries WHERE session=? AND position>? AND position<?)",
            open.began,
        )?,
        compacted: (facts.compacted > since && facts.compacted < ended)
            || within(
                "SELECT EXISTS(SELECT 1 FROM service_frames INDEXED BY service_frame_kind
                 WHERE session=? AND kind='compaction' AND position>? AND position<?)",
                ended,
            )?,
        reason: event["stop_reason"].as_str().unwrap_or_default().into(),
        input,
        cached: count("cached_input_tokens").filter(|n| input.is_some_and(|all| *n <= all)),
        output: count("output_tokens"),
        thought: count("reasoning_tokens"),
        written: None,
    };
    if let Some(id) = open.id.filter(|_| !open.person)
        && added(tx, session, &id)?
    {
        let asked = Asked {
            at: open.began,
            id,
            prompt: false,
        };
        facts.remember(asked, start);
    }
    facts.whole = event["event"] == "turn_ended";
    (facts.began, facts.ended, facts.ended_ms) = (open.began, ended, ended_ms);
    facts.epoch = open.epoch;
    Ok(Some(turn))
}

/// Whether a person added words to this turn. Their way may still be open.
fn added(tx: &Transaction<'_>, session: &str, id: &str) -> Result<bool> {
    let by = tx
        .prepare(
            "SELECT person FROM service_steers INDEXED BY steer_history WHERE session=? AND prompt=?
             AND operation NOT GLOB 'wrap/*' AND state<>'not_delivered' ORDER BY rowid DESC LIMIT ?",
        )?
        .query_map((session, prompt_of(id), STEERS), |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<Vec<u8>>>>()?;
    for by in by {
        if serde_json::from_slice::<Principal>(&by)?.signed_in() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Another look may have stored the same meanwhile. Then its words stand.
/// A session deleted meanwhile gets no rows again.
pub(super) fn save(tx: &Transaction<'_>, session: &str, from: u64, step: &Step) -> Result<()> {
    let body = serde_json::to_string(&step.facts)?;
    let stored = tx.execute(
        "INSERT INTO service_cache_facts SELECT ?1,?2,?3
           WHERE EXISTS(SELECT 1 FROM service_sessions WHERE session=?1)
           AND (?4=0 OR EXISTS(SELECT 1 FROM service_cache_facts WHERE session=?1))
         ON CONFLICT(session) DO UPDATE SET through=excluded.through,body=excluded.body WHERE through=?4",
        (session, step.facts.through, body, from),
    )?;
    if stored == 0 {
        return Ok(());
    }
    let mut q = tx.prepare(
        "INSERT OR REPLACE INTO service_cache_turns VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
    )?;
    for t in &step.turns {
        q.execute(rusqlite::params![
            session,
            t.ended,
            t.began,
            t.ended_ms,
            t.gap_ms,
            t.person,
            t.new_worker,
            t.renewed,
            t.compacted,
            t.reason,
            t.input,
            t.cached,
            t.output,
            t.thought
        ])?;
    }
    Ok(())
}

/// The last turns since the person cleared the conversation, newest first.
pub(super) fn recent(tx: &Transaction<'_>, session: &str, limit: usize) -> Result<Vec<Turn>> {
    let mut q = tx.prepare(
        "SELECT ended,began,ended_ms,gap_ms,person,new_worker,renewed,compacted,reason,input,cached,output,thought,
         (SELECT json_extract(CASE WHEN json_valid(e.frame) THEN e.frame ELSE '{}' END,'$.frame.event.usage.cache_write_tokens')
          FROM service_frames f CROSS JOIN transcript_events e ON e.session=f.session AND e.epoch=f.epoch AND e.seq=f.seq
          WHERE f.session=t.session AND f.position=t.ended)
         FROM service_cache_turns t WHERE session=? AND ended>? ORDER BY ended DESC LIMIT ?",
    )?;
    Ok(
        q.query_map((session, clearing::position(tx, session)?, limit), |r| {
            let (input, cached): (Option<u64>, Option<u64>) = (r.get(9)?, r.get(10)?);
            let missed = input.map(|all| all.saturating_sub(cached.unwrap_or(0)));
            Ok(Turn {
                ended: r.get(0)?,
                began: r.get(1)?,
                ended_ms: r.get(2)?,
                gap_ms: r.get(3)?,
                person: r.get(4)?,
                new_worker: r.get(5)?,
                renewed: r.get(6)?,
                compacted: r.get(7)?,
                reason: r.get(8)?,
                input,
                cached,
                output: r.get(11)?,
                thought: r.get(12)?,
                written: r
                    .get::<_, Option<u64>>(13)?
                    .filter(|n| missed.is_some_and(|all| *n <= all)),
            })
        })?
        .collect::<rusqlite::Result<_>>()?,
    )
}

/// Sums over the last turns.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Totals {
    pub turns: u64,
    pub measured: u64,
    pub hits: u64,
    pub renewed: u64,
    pub compacted: u64,
    pub input: u64,
    pub output: u64,
    pub thought: u64,
    /// Input of the turns that also said what came from the cache.
    pub covered: u64,
    pub cached: u64,
    /// Turns that said what was written to the cache, and how much.
    pub writes: u64,
    pub written: u64,
    pub oldest_ms: Option<u64>,
}

/// Unmeasured turns count as turns only.
pub(super) fn totals<'a>(turns: impl IntoIterator<Item = &'a Turn>) -> Totals {
    let mut all = Totals::default();
    for t in turns {
        all.turns += 1;
        all.renewed += u64::from(t.renewed);
        all.compacted += u64::from(t.compacted);
        if let Some(input) = t.input {
            all.measured += 1;
            all.input = all.input.saturating_add(input);
            all.output = all.output.saturating_add(t.output.unwrap_or(0));
            all.thought = all.thought.saturating_add(t.thought.unwrap_or(0));
            if let Some(written) = t.written {
                all.writes += 1;
                all.written = all.written.saturating_add(written);
            }
            if let Some(cached) = t.cached {
                all.hits += 1;
                all.covered = all.covered.saturating_add(input);
                all.cached = all.cached.saturating_add(cached);
            }
        }
        all.oldest_ms = Some(all.oldest_ms.map_or(t.ended_ms, |at| at.min(t.ended_ms)));
    }
    all
}

/// Reports of the options that are looked at for the model of a turn.
const REPORTS: usize = 256;

/// The models that the worker reported and since which position, newest first.
pub(super) fn models(tx: &Transaction<'_>, session: &str) -> Result<Vec<(u64, String)>> {
    let mut q = tx.prepare(
        "SELECT f.position,(SELECT json_extract(o.value,'$.currentValue')
             FROM json_each(CASE WHEN json_valid(e.frame) THEN e.frame ELSE '{}' END,'$.frame.event.options') o
             WHERE json_extract(o.value,'$.id')='model' LIMIT 1)
         FROM (SELECT session,epoch,seq,position FROM service_frames INDEXED BY service_frame_kind
           WHERE session=?1 AND kind='config_options' ORDER BY position DESC LIMIT ?2) f
         CROSS JOIN transcript_events e ON e.session=f.session AND e.epoch=f.epoch AND e.seq=f.seq
         ORDER BY f.position DESC",
    )?;
    let rows = q
        .query_map((session, REPORTS), |r| {
            Ok((r.get(0)?, r.get::<_, Option<String>>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|(at, model)| Some((at, model?)))
        .collect())
}

/// The model that was reported last before the end of this turn.
pub(super) fn model_of<'a>(models: &'a [(u64, String)], turn: &Turn) -> Option<&'a str> {
    models
        .iter()
        .find(|(at, _)| *at < turn.ended)
        .map(|(_, model)| model.as_str())
}

impl Joined {
    /// The facts up to now, and whether nothing was left over. Each step is a
    /// short read, and all of them together are one small write.
    pub(super) fn cache_facts(&self, session: &str, keep: bool) -> Result<(Facts, bool)> {
        self.take_in(session, keep, if keep { STEPS } else { SHOWN })
    }
    fn take_in(&self, session: &str, keep: bool, steps: usize) -> Result<(Facts, bool)> {
        let facts = self.db.read_with(|tx| load(tx, session))?;
        let from = facts.through;
        let mut done = Step {
            facts,
            turns: Vec::new(),
            all: false,
        };
        for _ in 0..steps {
            let facts = done.facts;
            let next = self
                .db
                .read_with(|tx| step(tx, session, facts.clone(), ROWS))?;
            done.turns.extend(next.turns);
            (done.facts, done.all) = (next.facts, next.all);
            if done.all || done.turns.len() >= TURNS {
                break;
            }
        }
        let new = done.facts.through - from;
        if new > 0 && (keep || new >= WORTH || !done.turns.is_empty()) {
            self.db.write_with(|tx| save(tx, session, from, &done))?;
        }
        Ok((done.facts, done.all))
    }

    /// After a start every conversation is read in once, with pauses. Until a
    /// long one is read, it goes on as it was.
    pub(crate) async fn read_conversations(self, mut stop: tokio::sync::watch::Receiver<bool>) {
        let pause = std::time::Duration::from_millis(20);
        let mut after = String::new();
        while !*stop.borrow() {
            let (service, last) = (self.clone(), after.clone());
            let next = tasks::blocking(move || -> Result<Option<(String, bool)>> {
                let next: Option<String> = service.db.read_with(|tx| {
                    Ok(tx
                        .query_row(
                            "SELECT session FROM service_sessions WHERE session>? ORDER BY session LIMIT 1",
                            [&last],
                            |r| r.get(0),
                        )
                        .optional()?)
                })?;
                Ok(match next {
                    Some(s) => {
                        // One that cannot be read holds up no other.
                        let all = service.take_in(&s, true, 1).map_or(true, |(_, all)| all);
                        Some((s, all))
                    }
                    None => None,
                })
            })
            .await;
            match next {
                Ok(Ok(Some((session, true)))) => after = session,
                Ok(Ok(Some((_, false)))) => {}
                _ => return,
            }
            tokio::select! {
                () = clock::sleep(pause) => {}
                _ = stop.changed() => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::{Connection, params};

    fn db() -> Result<Connection> {
        let mut c = Connection::open_in_memory()?;
        let tx = c.transaction()?;
        tx.execute_batch(
            "CREATE TABLE service_sessions(session TEXT PRIMARY KEY);
             CREATE TABLE service_cleared(session TEXT PRIMARY KEY,position INTEGER);
             CREATE TABLE service_cache_boundaries(session TEXT,position INTEGER);
             CREATE TABLE transcript_events(session TEXT,epoch TEXT,seq INTEGER,frame TEXT,PRIMARY KEY(session,epoch,seq));
             CREATE TABLE service_frames(session TEXT,position INTEGER,epoch TEXT,seq INTEGER,changed INTEGER,kind TEXT,
               PRIMARY KEY(session,position),UNIQUE(session,epoch,seq)) WITHOUT ROWID;
             CREATE INDEX service_frame_kind ON service_frames(session,kind,position) WHERE kind IS NOT NULL;
             CREATE TABLE service_begin(attempt TEXT PRIMARY KEY,session TEXT,worker TEXT,position INTEGER);
             CREATE INDEX service_prompt_range ON service_begin(session,worker,position);
             CREATE TABLE service_end(attempt TEXT PRIMARY KEY,session TEXT,worker TEXT,position INTEGER);
             CREATE TABLE service_ops(session TEXT,id TEXT,principal BLOB,attempt TEXT UNIQUE,PRIMARY KEY(session,id));
             CREATE TABLE service_steers(session TEXT,operation TEXT,person BLOB,prompt TEXT,state TEXT);
             CREATE INDEX steer_history ON service_steers(session,prompt);
             INSERT INTO service_sessions VALUES('s');",
        )?;
        install(&tx)?;
        tx.commit()?;
        Ok(c)
    }
    fn frame(c: &Connection, at: u64, event: &Value, kind: Option<&str>) -> Result<()> {
        let text = json!({"frame":{"event":event}}).to_string();
        c.execute(
            "INSERT INTO transcript_events VALUES('s','w',?,?)",
            (at, text),
        )?;
        c.execute(
            "INSERT INTO service_frames VALUES('s',?1,'w',?1,?2,?3)",
            (at, at * 1000, kind),
        )?;
        Ok(())
    }
    /// Turns of ten frames. Every third begins with a notice, the fifth is
    /// compacted, and the last has no end.
    fn conversation(c: &Connection, turns: u64) -> Result<()> {
        let person = serde_json::to_vec(&Principal::Person("p".into()))?;
        for n in 0..turns {
            let (base, attempt) = (n * 10, format!("a{n}"));
            let id = if n % 3 == 2 {
                format!("command:notice:{n}")
            } else {
                format!("command:{n}")
            };
            c.execute(
                "INSERT INTO service_ops VALUES('s',?,?,?)",
                params![id, person, attempt],
            )?;
            frame(c, base + 1, &json!({"event":"turn_started"}), None)?;
            c.execute(
                "INSERT INTO service_begin VALUES(?,'s','w',?)",
                (&attempt, base + 1),
            )?;
            for k in 2..10 {
                let (kind, update) = if n == 4 && k == 5 {
                    (
                        Some("compaction"),
                        json!({"sessionUpdate":"compaction_update"}),
                    )
                } else {
                    // What an agent quotes is no event.
                    (
                        None,
                        json!({"sessionUpdate":"agent_message_chunk","content":"\"compaction_update\""}),
                    )
                };
                frame(
                    c,
                    base + k,
                    &json!({"event":"update","update":update}),
                    kind,
                )?;
            }
            if n + 1 == turns {
                break;
            }
            let mut usage = json!({"input_tokens":100,"cached_input_tokens":n,"output_tokens":1});
            // One provider counts its writes. More than was missed is no count.
            usage["cache_write_tokens"] = match n {
                0..10 => json!(40),
                10 => json!(91),
                _ => Value::Null,
            };
            frame(
                c,
                base + 10,
                &json!({"event":"turn_ended","stop_reason":"EndTurn","usage":usage}),
                None,
            )?;
            c.execute(
                "INSERT INTO service_end VALUES(?,'s','w',?)",
                (&attempt, base + 10),
            )?;
        }
        Ok(())
    }
    fn read(c: &mut Connection, rows: usize) -> Result<(Facts, Vec<Turn>, Totals)> {
        c.execute_batch("DELETE FROM service_cache_facts; DELETE FROM service_cache_turns;")?;
        loop {
            let tx = c.transaction()?;
            let facts = load(&tx, "s")?;
            let from = facts.through;
            let next = step(&tx, "s", facts, rows)?;
            assert!(next.facts.through - from <= rows as u64);
            if next.facts.through > from {
                save(&tx, "s", from, &next)?;
            }
            let turns = recent(&tx, "s", 100)?;
            let sums = totals(&turns);
            let found = (load(&tx, "s")?, turns, sums);
            tx.commit()?;
            if next.all {
                return Ok(found);
            }
        }
    }

    #[test]
    fn the_facts_do_not_depend_on_the_steps() -> Result<()> {
        let mut c = db()?;
        conversation(&c, 30)?;
        let whole = read(&mut c, 10_000)?;
        for rows in [1, 7, 10, 64] {
            assert_eq!(read(&mut c, rows)?, whole, "{rows}");
        }
        let (facts, turns, sums) = whole;
        assert_eq!(
            (facts.through, facts.spoke, facts.compacted),
            (299, 299, 45)
        );
        assert!(facts.interrupted() && facts.rests_since(0).is_none());
        let asked: Vec<_> = facts.asked(0).into_iter().map(|a| a.id).collect();
        assert_eq!(
            asked,
            ["command:0", "command:25", "command:27", "command:28"]
        );
        assert_eq!(facts.asked(280).len(), 1);
        assert_eq!((turns.len(), sums.turns, sums.compacted), (29, 29, 1));
        assert_eq!((sums.covered, sums.cached), (2900, (0..29).sum()));
        assert_eq!((sums.writes, sums.written), (10, 400));
        assert_eq!((turns[0].cached, turns[0].gap_ms), (Some(28), Some(1000)));
        assert!(!turns[0].person || turns[0].ended == 290);
        Ok(())
    }

    #[test]
    fn a_turn_has_the_model_that_was_reported_before_its_end() -> Result<()> {
        let mut c = db()?;
        conversation(&c, 3)?;
        // As the index of the frames names it.
        for (at, model) in [(3, "small"), (15, "large")] {
            let options =
                json!([{"id":"mode","currentValue":"x"},{"id":"model","currentValue":model}]);
            c.execute(
                "UPDATE service_frames SET kind='config_options' WHERE session='s' AND position=?",
                [at],
            )?;
            c.execute(
                "UPDATE transcript_events SET frame=? WHERE session='s' AND seq=(SELECT seq FROM service_frames WHERE session='s' AND position=?)",
                (json!({"frame":{"event":{"event":"config_options","options":options}}}).to_string(), at),
            )?;
        }
        let (_, turns, _) = read(&mut c, 64)?;
        let models = models(&c.transaction()?, "s")?;
        let of: Vec<_> = turns.iter().map(|t| model_of(&models, t)).collect();
        assert_eq!(of, [Some("large"), Some("small")]);
        Ok(())
    }

    /// The deletion of a session reads every table by its row numbers.
    #[test]
    fn every_table_has_row_numbers() -> Result<()> {
        let mut c = Connection::open_in_memory()?;
        let tx = c.transaction()?;
        super::super::install(&tx)?;
        let names = tx
            .prepare("SELECT name FROM sqlite_schema WHERE type='table'")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        assert_eq!(names.len(), 6);
        for name in names {
            tx.prepare(&format!("SELECT rowid FROM {name}"))
                .with_context(|| name)?;
        }
        Ok(())
    }

    #[test]
    fn a_crash_counts_until_a_later_turn_ends() -> Result<()> {
        let mut c = db()?;
        conversation(&c, 2)?;
        // Only a status says so, not what a tool was given.
        frame(
            &c,
            20,
            &json!({"event":"turn_ended","stop_reason":"EndTurn"}),
            None,
        )?;
        c.execute_batch("INSERT INTO service_end VALUES('a1','s','w',20)")?;
        frame(
            &c,
            21,
            &json!({"event":"update","update":{"state":"crashed"}}),
            None,
        )?;
        assert!(!read(&mut c, 8)?.0.interrupted());
        frame(&c, 22, &json!({"event":"status","state":"crashed"}), None)?;
        assert!(read(&mut c, 8)?.0.interrupted());
        Ok(())
    }

    #[test]
    fn a_late_look_changes_nothing() -> Result<()> {
        let mut c = db()?;
        conversation(&c, 3)?;
        let tx = c.transaction()?;
        let old = step(&tx, "s", Facts::default(), 5)?;
        let new = step(&tx, "s", Facts::default(), 100)?;
        save(&tx, "s", 0, &new)?;
        save(&tx, "s", 0, &old)?;
        assert_eq!(load(&tx, "s")?, new.facts);
        assert!(!behind(&tx, "s", &new.facts)? && behind(&tx, "s", &old.facts)?);
        // Nor does one that began before the session was deleted.
        tx.execute_batch("DELETE FROM service_sessions; DELETE FROM service_cache_facts; DELETE FROM service_cache_turns;")?;
        save(&tx, "s", 0, &new)?;
        assert_eq!(load(&tx, "s")?, Facts::default());
        assert!(recent(&tx, "s", 9)?.is_empty());
        Ok(())
    }

    #[test]
    fn only_the_end_of_work_counts_as_a_report() {
        assert!(reports("command:notice:c1") && reports("command:notice:wave-1"));
        for id in [
            "command:notice:c1-idle",
            "command:notice-retry/4",
            "command:hello",
        ] {
            assert!(!reports(id), "{id}");
        }
    }
}

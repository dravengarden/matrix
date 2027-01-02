//! An inventory can establish that a question is still open. It cannot
//! establish who answered it, or justify sending a previous decision again.
use super::*;
use machine_link::{Action, View, question_key};
use rusqlite::Transaction;

fn uncertain(
    tx: &Transaction<'_>,
    v: &View,
    include_reasked: bool,
) -> Result<Vec<(String, String)>> {
    if v.permissions.is_empty() || v.exited || v.turn.is_none() {
        return Ok(vec![]);
    }
    let mut stmt = tx.prepare(
        "SELECT id,action FROM link_targets JOIN attempts ON id=attempt_id
        WHERE scope=? AND destination=? AND epoch=? AND worker=? AND reviewed=0
        AND (outcome IS NULL OR outcome=?)
        AND (? OR NOT EXISTS(SELECT 1 FROM service_reasked WHERE answer=id))",
    )?;
    let mut rows = stmt.query((
        &v.binding.account,
        &v.binding.launch.session_id,
        v.binding.epoch,
        &v.binding.worker,
        serde_json::to_vec(&a::Outcome::Unknown(a::Unknown {
            tag: a::UnknownTag::Unknown,
        }))?,
        include_reasked,
    ))?;
    let mut answers = Vec::new();
    while let Some(row) = rows.next()? {
        if let Action::Permission { request, .. } =
            serde_json::from_slice(&row.get::<_, Vec<u8>>(1)?)?
            && let Some(raw) = v
                .permissions
                .iter()
                .find(|raw| question_key(raw) == request)
        {
            answers.push((row.get(0)?, raw.clone()));
        }
    }
    Ok(answers)
}

pub(super) fn waiting(tx: &Transaction<'_>, v: &View) -> Result<bool> {
    Ok(!uncertain(tx, v, false)?.is_empty())
}

pub(super) fn all_waiting(tx: &Transaction<'_>, v: &View) -> Result<bool> {
    let answers = uncertain(tx, v, false)?;
    Ok(!answers.is_empty()
        && v.permissions
            .iter()
            .all(|raw| answers.iter().any(|(_, id)| id == raw)))
}

pub(super) fn inventory(
    tx: &Transaction<'_>,
    scope: &str,
    w: &machine_wire::WorkerSnapshot,
) -> Result<()> {
    let Some(v) = machine::seen(tx, &w.session_id)? else {
        return Ok(());
    };
    if v.binding.account != scope || !v.accepts(w) || w.last_runtime_seq < v.cursor() || v.exited {
        return Ok(());
    }
    let mut next = v.clone();
    for (id, raw) in uncertain(tx, &v, true)? {
        if w.pending_permissions.contains(&raw) {
            tx.execute("INSERT OR IGNORE INTO service_reasked VALUES(?)", [id])?;
        } else {
            next.permissions.remove(&raw);
        }
    }
    if next != v {
        machine::save(tx, Some(&v), &next)?;
    }
    Ok(())
}

pub(super) fn reasked(tx: &Transaction<'_>, id: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM service_reasked WHERE answer=?)",
        [id],
        |r| r.get(0),
    )?)
}

impl Joined {
    pub(super) fn reopen_answer(&self, session: &str, d: &Value) -> Result<bool> {
        let Some(id) = d["answer_id"].as_str() else {
            return Ok(false);
        };
        self.db.read_with(|tx| {
            if !reasked(tx, id)? {
                return Ok(false);
            }
            let Some(v) = machine::view(tx, session)? else {
                return Ok(false);
            };
            let q = &d["question"];
            Ok(!v.exited
                && !v.unreachable
                && !v.worker_fault
                && v.binding.account == self.scope
                && Some(v.binding.epoch) == q["source"]["epoch"].as_u64()
                && v.turn() == q["source"]["attempt_id"].as_str()
                && v.permissions
                    .iter()
                    .any(|raw| question_key(raw) == q["request"]))
        })
    }

    // Only a newly admitted person command may use the Pack's existing
    // retry_after path. The old attempt and its receipt stay untouched.
    pub(super) fn prepare_answer(
        &self,
        session: &str,
        state: &mut String,
        input: &a::Input,
    ) -> Result<()> {
        let a::Input::Message(m) = input else {
            return Ok(());
        };
        let c: Value = serde_json::from_str(&m.payload)?;
        if c["tag"] != "approve" || c["by"] != "person" {
            return Ok(());
        }
        let mut body: Value = serde_json::from_str(state)?;
        for d in body["decisions"].as_array_mut().into_iter().flatten() {
            let q = &d["question"];
            if q["request"] == c["request"]
                && q["source"]["epoch"] == c["epoch"]
                && q["source"]["sequence"] == c["sequence"]
                && self.reopen_answer(session, d)?
            {
                *d = json!({"question":q,"retry_after":d["answer_id"]});
                *state = serde_json::to_string(&body)?;
                break;
            }
        }
        Ok(())
    }
}

/// The most events, and about the most bytes, that one read of old questions
/// takes. A single larger frame is read alone.
const PAGE: usize = 2048;
const PAGE_BYTES: usize = 1 << 20;

/// Where one worker asked its questions. An accepted event never changes, so
/// each is read once in the life of this process, the newest ones first. Only
/// memory: a restart reads them again when a worker lists an old question.
pub(super) struct Asked {
    worker: String,
    /// Every event from here ...
    from: u64,
    /// ... to here was read.
    through: u64,
    questions: std::collections::HashMap<String, Vec<u64>>,
}

impl Asked {
    fn new(worker: &str, cursor: u64) -> Self {
        Self {
            worker: worker.into(),
            from: cursor + 1,
            through: cursor,
            questions: Default::default(),
        }
    }

    /// Reads one page: the events that came since, else older ones.
    fn page(&mut self, tx: &Transaction<'_>, session: &str, cursor: u64) -> Result<()> {
        let newer = self.through < cursor;
        let (range, after, before) = if newer {
            ("seq", self.through, cursor + 1)
        } else {
            ("seq DESC", 0, self.from)
        };
        let mut stmt = tx.prepare_cached(&format!(
            "SELECT seq,octet_length(frame),
               CASE WHEN json_valid(frame)
                 AND json_extract(frame,'$.frame.event.event')='permission_request'
               THEN json_extract(frame,'$.frame.event.request_id') END
             FROM transcript_events WHERE session=? AND epoch=? AND seq>? AND seq<?
             ORDER BY {range} LIMIT {PAGE}"
        ))?;
        let mut rows = stmt.query((session, &self.worker, after, before))?;
        let (mut count, mut bytes) = (0, 0);
        while let Some(row) = rows.next()? {
            let seq = row.get(0)?;
            count += 1;
            bytes += row.get::<_, usize>(1)?;
            // A frame that was kept only as evidence can name anything here.
            if let Ok(request) = row.get::<_, String>(2) {
                self.questions.entry(request).or_default().push(seq);
            }
            if newer {
                self.through = seq;
            } else {
                self.from = seq;
            }
            if bytes >= PAGE_BYTES {
                return Ok(());
            }
        }
        if count < PAGE {
            if newer {
                self.through = cursor;
            } else {
                self.from = 1;
            }
        }
        Ok(())
    }

    /// Only numbered events were accepted by the session. A dismissal or exit
    /// can also write service_end, so require the matching TurnEnded frame.
    /// Turns of one worker never overlap: the last one begun before a question
    /// is the one that asked it.
    fn ended(
        &self,
        tx: &Transaction<'_>,
        session: &str,
        cursor: u64,
        request: &str,
    ) -> Result<bool> {
        // In this order, each join finds one row. SQLite alone walks the events.
        let mut stmt = tx.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM service_begin b
               CROSS JOIN service_end e ON e.attempt=b.attempt AND e.session=b.session AND e.worker=b.worker
               CROSS JOIN transcript_events t ON t.session=b.session AND t.epoch=b.worker AND t.seq=e.position
             WHERE b.session=?1 AND b.worker=?2 AND b.position=
                 (SELECT max(position) FROM service_begin WHERE session=?1 AND worker=?2 AND position<?3)
               AND e.position>?3 AND e.position<=?4
               AND json_extract(t.frame,'$.frame.event.event')='turn_ended'
               AND json_extract(t.frame,'$.frame.event.turn_id')=b.attempt
               AND EXISTS(SELECT 1 FROM transcript_numbers WHERE session=?1 AND epoch=?2 AND seq=?3))",
        )?;
        for seq in self.questions.get(request).into_iter().flatten() {
            if stmt.query_row((session, &self.worker, seq, cursor), |r| r.get(0))? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// One short read. None: older events may still hold the answer.
    fn step(
        &mut self,
        tx: &Transaction<'_>,
        session: &str,
        cursor: u64,
        requests: &[String],
    ) -> Result<Option<bool>> {
        if self.through < cursor {
            self.page(tx, session, cursor)?;
            if self.through < cursor {
                return Ok(None);
            }
        }
        for request in requests {
            if !self.ended(tx, session, cursor, request)? {
                if self.from <= 1 {
                    return Ok(Some(false));
                }
                self.page(tx, session, cursor)?;
                return Ok(None);
            }
        }
        Ok(Some(true))
    }
}

impl Joined {
    /// Use the same evidence on an uninterrupted line and after an upgrade.
    /// Each read takes at most one page and gives the ledger back. All reads
    /// together take every event of this worker once, then only new ones.
    pub(super) fn questions_ended(&self, v: &View, requests: &[String]) -> Result<bool> {
        let session = &v.binding.launch.session_id;
        let (Some(worker), cursor) = (&v.binding.worker, v.cursor()) else {
            return Ok(false);
        };
        // Never hold this lock during a read of the ledger.
        let kept = self.runtime.lock().unwrap().questions.remove(session);
        let mut asked = kept
            .filter(|a| &a.worker == worker && a.through <= cursor)
            .unwrap_or_else(|| Asked::new(worker, cursor));
        let answer = loop {
            let step = self.db.read_with(|tx| {
                if machine::view(tx, session)?.as_ref() != Some(v) {
                    return Ok(Some(false));
                }
                asked.step(tx, session, cursor, requests)
            })?;
            if let Some(answer) = step {
                break answer;
            }
            // The ledger's lock is not fair: without a pause this thread has
            // it again before a waiting one wakes.
            clock::block(std::time::Duration::from_micros(100));
        };
        let mut rt = self.runtime.lock().unwrap();
        rt.questions.insert(session.clone(), asked);
        Ok(answer)
    }
}

#[cfg(test)]
mod tests;
